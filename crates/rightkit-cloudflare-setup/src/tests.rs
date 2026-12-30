//! Local HTTP mock-server tests for `rightkit-cloudflare-setup`.
//!
//! Covers fresh multi-Worker provisioning, idempotent re-runs ("second run changes nothing"),
//! resume from EVERY stop point (including connection drops AFTER Cloudflare applied create D1,
//! create R2, and Worker upload), untagged Worker / foreign D1 / foreign R2 refusals, pinned
//! SHA-256 hash verification, var updates without reinstall (and preservation across `apply`),
//! unknown DO migration tag refusal, single-request D1 migrations + SHA-256 tamper refusal,
//! TURN key verify-before-write + never promoting PENDING on secret names + failed-delete safety,
//! HTTP 401 vs 403 fallback separation, documented Cloudflare pagination (`total_count`, valid
//! `per_page` ranges, unpaged TURN list), explicit `account_id` validation, paid-plan guards,
//! and browserless OAuth token refresh.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime};

use rightkit_http::{AddressPolicy, Client, ClientConfig, Secret};
use rightkit_oauth::TokenSet;
use serde_json::{json, Value};

use crate::api::CloudflareApiClient;
use crate::auth::{CloudflareAuthConfig, CloudflareSession};
use crate::error::SetupError;
use crate::setup::{CloudflareSetupClient, SecretSink};
use crate::spec::{
    sha256_hex, D1BindingSpec, DurableObjectBinding, DurableObjectMigration, R2BindingSpec,
    SecretPolicy, SecretSource, SecretSpec, SetupPlan, SqlMigration, TurnKeySpec, WorkerBundle,
    WorkerModulePart, WorkerSpec, MANAGED_TURN_KEY_UID_BINDING, PENDING_TURN_KEY_UID_BINDING,
};

const TEST_ACCOUNT_ID: &str = "acct-test-0001";
const TEST_OWNER_TAG: &str = "rk-managed:test-suite";
const TEST_TOKEN: &str = "cf-test-oauth-access-token";
const FALLBACK_TOKEN: &str = "cf-test-fallback-token";

#[derive(Default)]
struct MockWorker {
    tags: Vec<String>,
    bindings: Vec<Value>,
    migration_tag: Option<String>,
    secrets: BTreeMap<String, String>,
    crons: Vec<String>,
    subdomain_enabled: bool,
    upload_count: u32,
    settings_patch_count: u32,
}

#[derive(Default)]
struct MockD1 {
    uuid: String,
    name: String,
    applied_migrations: BTreeMap<String, String>,
    queries: Vec<String>,
}

#[derive(Default)]
struct MockTurnKey {
    uid: String,
    name: String,
    api_token: String,
}

#[derive(Default)]
struct MockState {
    accounts: Vec<(String, String)>,
    subdomain: Option<String>,
    workers: BTreeMap<String, MockWorker>,
    d1: BTreeMap<String, MockD1>,
    r2: BTreeSet<String>,
    turn_keys: BTreeMap<String, MockTurnKey>,
    next_id: u32,
    /// Inject a one-shot HTTP error BEFORE applying: `(method, path_contains, status, body)`.
    fail_once: Option<(String, String, u16, Value)>,
    /// Inject a one-shot TCP drop AFTER applying the mutation (simulates lost reply / crash):
    /// `(method, path_contains, skip_count)`.
    drop_after_apply: Option<(String, String, u32)>,
    /// Persistent failure rule for TURN verification endpoint.
    fail_turn_verify: bool,
    /// Require FALLBACK_TOKEN on `/realtime/turn_keys` with HTTP 403.
    turn_requires_fallback: bool,
    /// Return HTTP 401 on `/realtime/turn_keys` for non-fallback token.
    turn_returns_401: bool,
    /// Return legacy `"apiToken"` field instead of Cloudflare's live `"secret"` field.
    turn_use_legacy_api_token: bool,
    /// Optional page size for testing pagination across list endpoints.
    page_size: Option<usize>,
    /// Recorded requests `(method, path)`.
    requests: Vec<(String, String)>,
    /// Refresh counter for OAuth token endpoint.
    refresh_count: u32,
}

struct MockServer {
    base_url: String,
    state: Arc<Mutex<MockState>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockServer {
    fn start(mut initial: MockState) -> Result<Self, String> {
        if initial.accounts.is_empty() {
            initial
                .accounts
                .push((TEST_ACCOUNT_ID.to_owned(), "Test Account".to_owned()));
        }
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let state = Arc::new(Mutex::new(initial));
        let stop = Arc::new(AtomicBool::new(false));
        let state_bg = Arc::clone(&state);
        let stop_bg = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        if let Some((method, path, headers, body)) = read_http_request(&mut stream)
                        {
                            let (status, resp_body, drop_conn) =
                                handle_mock_request(&state_bg, &method, &path, &headers, &body);
                            if drop_conn {
                                drop(stream);
                            } else {
                                let _ = write_http_response(&mut stream, status, &resp_body);
                            }
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            base_url: format!("http://127.0.0.1:{}", addr.port()),
            state,
            stop,
            handle: Some(handle),
        })
    }

    fn client(&self) -> CloudflareSetupClient<'static> {
        let cfg = ClientConfig {
            address_policy: AddressPolicy::default().allow_loopback(),
            https_only: false,
            retry: rightkit_http::RetryPolicy::none(),
            ..ClientConfig::default()
        };
        let http = Client::new(cfg);
        let api = CloudflareApiClient::with_http_and_urls(
            http,
            format!("{}/client/v4", self.base_url),
            format!("{}/turn/keys", self.base_url),
        );
        CloudflareSetupClient::with_api(api)
    }

    fn loopback_http(&self) -> Client {
        let cfg = ClientConfig {
            address_policy: AddressPolicy::default().allow_loopback(),
            https_only: false,
            retry: rightkit_http::RetryPolicy::none(),
            ..ClientConfig::default()
        };
        Client::new(cfg)
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Method, path, headers and body.
type ParsedRequest = (String, String, BTreeMap<String, String>, Vec<u8>);

fn read_http_request(stream: &mut std::net::TcpStream) -> Option<ParsedRequest> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(chunk.get(..n)?);
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            header_end = pos;
            break;
        }
    }
    let head_str = String::from_utf8_lossy(buf.get(..header_end)?).to_string();
    let mut lines = head_str.split("\r\n");
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    let body_start = header_end.saturating_add(4);
    while buf.len() < body_start.saturating_add(content_len) {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(chunk.get(..n)?);
    }
    let body = buf
        .get(body_start..body_start.saturating_add(content_len).min(buf.len()))
        .unwrap_or(&[])
        .to_vec();
    Some((method, path, headers, body))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn write_http_response(
    stream: &mut std::net::TcpStream,
    status: u16,
    body: &Value,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let head = format!(
        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&bytes)?;
    stream.flush()
}

fn extract_multipart_json_part(body: &[u8], field_name: &str) -> Option<Value> {
    let text = String::from_utf8_lossy(body);
    let marker = format!("name=\"{field_name}\"");
    let idx = text.find(&marker)?;
    let after = text.get(idx..)?;
    let body_start = after.find("\r\n\r\n")?.saturating_add(4);
    let rest = after.get(body_start..)?;
    let end = rest.find("\r\n--").unwrap_or(rest.len());
    let json_slice = rest.get(..end)?;
    serde_json::from_str(json_slice).ok()
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k == key {
            Some(v)
        } else {
            None
        }
    })
}

fn cf_ok(result: Value) -> (u16, Value) {
    (
        200,
        json!({ "success": true, "result": result, "errors": [] }),
    )
}

/// Documented Cloudflare `result_info` shape for `/accounts` and `/d1/database` (NO `total_pages`).
fn cf_ok_documented_page(
    result: Value,
    count: usize,
    page: usize,
    per_page: usize,
    total_count: usize,
) -> (u16, Value) {
    (
        200,
        json!({
            "success": true,
            "result": result,
            "result_info": {
                "count": count,
                "page": page,
                "per_page": per_page,
                "total_count": total_count
            },
            "errors": []
        }),
    )
}

fn cf_err(status: u16, code: i64, message: &str) -> (u16, Value) {
    (
        status,
        json!({
            "success": false,
            "result": null,
            "errors": [{ "code": code, "message": message }]
        }),
    )
}

fn parse_migration_insert(sql: &str) -> Option<(String, String)> {
    let marker = "INSERT INTO _rightkit_migrations (name, sha256, applied_at) VALUES ('";
    let start = sql.find(marker)?.saturating_add(marker.len());
    let rest = sql.get(start..)?;
    let (name, after_name) = rest.split_once("', '")?;
    let (sha, _) = after_name.split_once("', ")?;
    Some((name.to_owned(), sha.to_owned()))
}

fn should_drop_after(st: &mut MockState, method: &str, path: &str) -> bool {
    let matched = st
        .drop_after_apply
        .as_ref()
        .is_some_and(|(m, p, _)| m == method && path.contains(p.as_str()));
    if !matched {
        return false;
    }
    if let Some((_, _, ref mut skip)) = st.drop_after_apply {
        if *skip > 0 {
            *skip = skip.saturating_sub(1);
            return false;
        }
    }
    st.drop_after_apply = None;
    true
}

fn handle_mock_request(
    state_arc: &Arc<Mutex<MockState>>,
    method: &str,
    full_path: &str,
    headers: &BTreeMap<String, String>,
    body: &[u8],
) -> (u16, Value, bool) {
    let Ok(mut st) = state_arc.lock() else {
        let (s, v) = cf_err(500, 1000, "lock poisoned");
        return (s, v, false);
    };
    st.requests.push((method.to_owned(), full_path.to_owned()));

    let (path, query) = full_path.split_once('?').unwrap_or((full_path, ""));

    if let Some((fm, fp, fstatus, fbody)) = st.fail_once.clone() {
        if method == fm && path.contains(&fp) {
            st.fail_once = None;
            return (fstatus, fbody, false);
        }
    }

    let (status, value) = dispatch_mock(&mut st, method, path, query, headers, body);
    let drop_conn = should_drop_after(&mut st, method, path);
    (status, value, drop_conn)
}

fn dispatch_mock(
    st: &mut MockState,
    method: &str,
    path: &str,
    query: &str,
    headers: &BTreeMap<String, String>,
    body: &[u8],
) -> (u16, Value) {
    // OAuth token endpoint mock (browserless refresh test).
    if method == "POST" && path == "/oauth2/token" {
        let form_str = String::from_utf8_lossy(body);
        if form_str.contains("grant_type=refresh_token") {
            st.refresh_count = st.refresh_count.saturating_add(1);
            let n = st.refresh_count;
            return (
                200,
                json!({
                    "access_token": format!("refreshed-access-{n}"),
                    "token_type": "bearer",
                    "expires_in": 3600,
                    "refresh_token": format!("rotated-refresh-{n}"),
                }),
            );
        }
        return (400, json!({ "error": "unsupported_grant_type" }));
    }

    // TURN credential verification endpoint mock.
    if method == "POST"
        && path.starts_with("/turn/keys/")
        && path.ends_with("/credentials/generate-ice-servers")
    {
        if st.fail_turn_verify {
            return (502, json!({ "error": "provider rejected" }));
        }
        let trimmed = path
            .strip_prefix("/turn/keys/")
            .and_then(|s| s.strip_suffix("/credentials/generate-ice-servers"))
            .unwrap_or("");
        let auth = headers.get("authorization").cloned().unwrap_or_default();
        if let Some(tk) = st.turn_keys.get(trimmed) {
            if auth == format!("Bearer {}", tk.api_token) {
                return (
                    200,
                    json!({
                        "iceServers": [{ "urls": ["turns:turn.cloudflare.com:5349"], "username": "u", "credential": "c" }]
                    }),
                );
            }
        }
        return (401, json!({ "error": "bad turn token" }));
    }

    let auth_header = headers.get("authorization").cloned().unwrap_or_default();
    let api_path = path.strip_prefix("/client/v4").unwrap_or(path);

    if method == "GET" && api_path == "/accounts" {
        // Documented Cloudflare GET /accounts allows per_page in 5..=50.
        let req_per_page = query_param(query, "per_page")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(20);
        if !(5..=50).contains(&req_per_page) {
            return cf_err(400, 10001, "per_page must be between 5 and 50");
        }
        let all: Vec<Value> = st
            .accounts
            .iter()
            .map(|(id, name)| json!({ "id": id, "name": name }))
            .collect();
        let ps = st.page_size.unwrap_or(req_per_page).max(1);
        let page = query_param(query, "page")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(1)
            .max(1);
        let start = (page.saturating_sub(1)).saturating_mul(ps);
        let end = start.saturating_add(ps).min(all.len());
        let slice = all.get(start..end).unwrap_or(&[]).to_vec();
        let count = slice.len();
        return cf_ok_documented_page(Value::Array(slice), count, page, ps, all.len());
    }

    let acct_prefix = format!("/accounts/{TEST_ACCOUNT_ID}");
    let Some(rest) = api_path.strip_prefix(&acct_prefix) else {
        return cf_err(404, 10404, "unknown account");
    };

    if method == "GET" && rest == "/workers/subdomain" {
        return match &st.subdomain {
            Some(sub) => cf_ok(json!({ "subdomain": sub })),
            None => cf_err(404, 10007, "subdomain not found"),
        };
    }

    if method == "GET" && rest == "/workers/scripts" {
        let items: Vec<Value> = st
            .workers
            .iter()
            .map(|(name, w)| {
                json!({
                    "id": name,
                    "migration_tag": w.migration_tag,
                })
            })
            .collect();
        return cf_ok(Value::Array(items));
    }

    if let Some(script_rest) = rest.strip_prefix("/workers/scripts/") {
        if let Some(name) = script_rest.strip_suffix("/settings") {
            match method {
                "GET" => {
                    return match st.workers.get(name) {
                        Some(w) => cf_ok(json!({
                            "tags": w.tags,
                            "bindings": w.bindings,
                            "compatibility_date": "2026-12-01",
                            "compatibility_flags": [],
                        })),
                        None => cf_err(404, 10007, "script not found"),
                    };
                }
                "PATCH" => {
                    let Some(settings) = extract_multipart_json_part(body, "settings") else {
                        return cf_err(400, 10001, "missing settings part");
                    };
                    let Some(w) = st.workers.get_mut(name) else {
                        return cf_err(404, 10007, "script not found");
                    };
                    if let Some(tags) = settings.get("tags").and_then(Value::as_array) {
                        w.tags = tags
                            .iter()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect();
                    }
                    if let Some(bindings) = settings.get("bindings").and_then(Value::as_array) {
                        w.bindings = bindings.clone();
                    }
                    w.settings_patch_count = w.settings_patch_count.saturating_add(1);
                    return cf_ok(json!({ "tags": w.tags, "bindings": w.bindings }));
                }
                _ => {}
            }
        }
        if let Some(name) = script_rest.strip_suffix("/subdomain") {
            if method == "POST" {
                let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
                let enabled = parsed
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if let Some(w) = st.workers.get_mut(name) {
                    w.subdomain_enabled = enabled;
                    return cf_ok(json!({ "enabled": enabled }));
                }
                return cf_err(404, 10007, "script not found");
            }
        }
        if let Some(name) = script_rest.strip_suffix("/secrets") {
            match method {
                "GET" => {
                    let Some(w) = st.workers.get(name) else {
                        return cf_err(404, 10007, "script not found");
                    };
                    let list: Vec<Value> = w
                        .secrets
                        .keys()
                        .map(|k| json!({ "name": k, "type": "secret_text" }))
                        .collect();
                    return cf_ok(Value::Array(list));
                }
                "PUT" => {
                    let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
                    let sname = parsed
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let sval = parsed
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let Some(w) = st.workers.get_mut(name) else {
                        return cf_err(404, 10007, "script not found");
                    };
                    w.secrets.insert(sname.clone(), sval);
                    return cf_ok(json!({ "name": sname, "type": "secret_text" }));
                }
                _ => {}
            }
        }
        if let Some(name) = script_rest.strip_suffix("/schedules") {
            if method == "PUT" {
                let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
                let crons: Vec<String> = parsed
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| {
                                v.get("cron").and_then(Value::as_str).map(str::to_owned)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(w) = st.workers.get_mut(name) {
                    w.crons = crons.clone();
                    return cf_ok(json!({ "schedules": crons }));
                }
                return cf_err(404, 10007, "script not found");
            }
        }
        if !script_rest.contains('/') {
            match method {
                "PUT" => {
                    let Some(meta) = extract_multipart_json_part(body, "metadata") else {
                        return cf_err(400, 10001, "missing metadata part");
                    };
                    let w = st.workers.entry(script_rest.to_owned()).or_default();
                    let preserve_secrets = meta
                        .get("keep_bindings")
                        .and_then(Value::as_array)
                        .is_some_and(|a| a.iter().any(|v| v.as_str() == Some("secret_text")));
                    if !preserve_secrets {
                        w.secrets.clear();
                    }
                    if let Some(tags) = meta.get("tags").and_then(Value::as_array) {
                        w.tags = tags
                            .iter()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect();
                    }
                    if let Some(bindings) = meta.get("bindings").and_then(Value::as_array) {
                        w.bindings = bindings.clone();
                    }
                    if let Some(mig) = meta.get("migrations") {
                        if let Some(new_tag) = mig.get("new_tag").and_then(Value::as_str) {
                            if w.migration_tag.as_deref() == Some(new_tag) {
                                return cf_err(400, 10074, "migration tag already applied");
                            }
                            w.migration_tag = Some(new_tag.to_owned());
                        }
                    }
                    w.upload_count = w.upload_count.saturating_add(1);
                    return cf_ok(json!({ "id": script_rest }));
                }
                "DELETE" => {
                    st.workers.remove(script_rest);
                    return cf_ok(Value::Null);
                }
                _ => {}
            }
        }
    }

    if rest == "/d1/database" {
        match method {
            "GET" => {
                // Documented Cloudflare GET /d1/database allows per_page in 10..=10000.
                let req_per_page = query_param(query, "per_page")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(20);
                if !(10..=10000).contains(&req_per_page) {
                    return cf_err(400, 10001, "per_page must be between 10 and 10000");
                }
                let all: Vec<Value> = st
                    .d1
                    .values()
                    .map(|d| json!({ "uuid": d.uuid, "name": d.name }))
                    .collect();
                let ps = st.page_size.unwrap_or(req_per_page).max(1);
                let page = query_param(query, "page")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .max(1);
                let start = (page.saturating_sub(1)).saturating_mul(ps);
                let end = start.saturating_add(ps).min(all.len());
                let slice = all.get(start..end).unwrap_or(&[]).to_vec();
                let count = slice.len();
                return cf_ok_documented_page(Value::Array(slice), count, page, ps, all.len());
            }
            "POST" => {
                let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
                let name = parsed
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                st.next_id = st.next_id.saturating_add(1);
                let uuid = format!("d1-uuid-{}", st.next_id);
                st.d1.insert(
                    uuid.clone(),
                    MockD1 {
                        uuid: uuid.clone(),
                        name: name.clone(),
                        applied_migrations: BTreeMap::new(),
                        queries: Vec::new(),
                    },
                );
                return cf_ok(json!({ "uuid": uuid, "name": name }));
            }
            _ => {}
        }
    }

    if let Some(d1_rest) = rest.strip_prefix("/d1/database/") {
        if let Some(uuid) = d1_rest.strip_suffix("/query") {
            if method == "POST" {
                let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
                let sql = parsed
                    .get("sql")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let Some(db) = st.d1.get_mut(uuid) else {
                    return cf_err(404, 7404, "database not found");
                };
                db.queries.push(sql.clone());
                if sql.starts_with("SELECT name, sha256 FROM _rightkit_migrations") {
                    let rows: Vec<Value> = db
                        .applied_migrations
                        .iter()
                        .map(|(n, h)| json!({ "name": n, "sha256": h }))
                        .collect();
                    return cf_ok(json!([{ "success": true, "results": rows }]));
                }
                if let Some((name, sha)) = parse_migration_insert(&sql) {
                    db.applied_migrations.insert(name, sha);
                }
                return cf_ok(json!([{ "success": true, "results": [] }]));
            }
        }
    }

    if rest == "/r2/buckets" {
        match method {
            "GET" => {
                let all: Vec<String> = st.r2.iter().cloned().collect();
                if let Some(ps) = st.page_size {
                    let offset = query_param(query, "cursor")
                        .and_then(|c| c.strip_prefix("off-"))
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0);
                    let end = offset.saturating_add(ps).min(all.len());
                    let slice: Vec<Value> = all
                        .get(offset..end)
                        .unwrap_or(&[])
                        .iter()
                        .map(|n| json!({ "name": n }))
                        .collect();
                    let next_cursor = if end < all.len() {
                        Some(format!("off-{end}"))
                    } else {
                        None
                    };
                    return (
                        200,
                        json!({
                            "success": true,
                            "result": { "buckets": slice },
                            "result_info": { "cursor": next_cursor },
                            "errors": []
                        }),
                    );
                }
                let buckets: Vec<Value> = all.iter().map(|n| json!({ "name": n })).collect();
                return cf_ok(json!({ "buckets": buckets }));
            }
            "POST" => {
                let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
                let name = parsed
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                st.r2.insert(name.clone());
                return cf_ok(json!({ "name": name }));
            }
            _ => {}
        }
    }

    if rest == "/realtime/turn_keys" || rest.starts_with("/realtime/turn_keys/") {
        if st.turn_returns_401 && auth_header != format!("Bearer {FALLBACK_TOKEN}") {
            return cf_err(401, 10000, "Invalid or expired access token");
        }
        if st.turn_requires_fallback && auth_header != format!("Bearer {FALLBACK_TOKEN}") {
            return cf_err(403, 9109, "Unauthorized to access Realtime TURN keys");
        }
        if rest == "/realtime/turn_keys" {
            match method {
                "GET" => {
                    // Documented TURN key list has no paging query params.
                    if !query.is_empty() {
                        return cf_err(400, 10001, "TURN key list does not accept paging params");
                    }
                    let list: Vec<Value> = st
                        .turn_keys
                        .values()
                        .map(|k| json!({ "uid": k.uid, "name": k.name }))
                        .collect();
                    return cf_ok(Value::Array(list));
                }
                "POST" => {
                    let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
                    let name = parsed
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    st.next_id = st.next_id.saturating_add(1);
                    let uid = format!("turn-uid-{}", st.next_id);
                    let api_token = format!("turn-secret-token-{}", st.next_id);
                    st.turn_keys.insert(
                        uid.clone(),
                        MockTurnKey {
                            uid: uid.clone(),
                            name: name.clone(),
                            api_token: api_token.clone(),
                        },
                    );
                    let token_field = if st.turn_use_legacy_api_token {
                        "apiToken"
                    } else {
                        "secret"
                    };
                    return (
                        201,
                        json!({
                            "success": true,
                            "result": {
                                "uid": uid,
                                "name": name,
                                token_field: api_token,
                            },
                            "errors": [],
                        }),
                    );
                }
                _ => {}
            }
        } else if let Some(uid) = rest.strip_prefix("/realtime/turn_keys/") {
            if method == "DELETE" {
                st.turn_keys.remove(uid);
                return cf_ok(Value::Null);
            }
        }
    }

    cf_err(404, 10404, "unhandled mock route")
}

struct MemorySink(Mutex<BTreeMap<String, String>>);

impl SecretSink for MemorySink {
    fn store_secret(&self, entry_name: &str, value: &Secret) -> Result<(), SetupError> {
        let mut guard = self
            .0
            .lock()
            .map_err(|_| SetupError::CredentialStore("lock poisoned".into()))?;
        guard.insert(entry_name.to_owned(), value.expose().to_owned());
        Ok(())
    }
}

fn sample_bundle() -> WorkerBundle {
    let main_bytes = b"export default { fetch() { return new Response('ok'); } };".to_vec();
    let wasm_bytes = b"\x00asm\x01\x00\x00\x00".to_vec();
    WorkerBundle {
        main_module: "index.js".into(),
        compatibility_date: "2026-12-01".into(),
        compatibility_flags: Vec::new(),
        parts: vec![
            WorkerModulePart {
                name: "index.js".into(),
                content_type: "application/javascript+module".into(),
                sha256: sha256_hex(&main_bytes),
                content: main_bytes,
            },
            WorkerModulePart {
                name: "index_bg.wasm".into(),
                content_type: "application/wasm".into(),
                sha256: sha256_hex(&wasm_bytes),
                content: wasm_bytes,
            },
        ],
    }
}

fn sample_plan() -> SetupPlan {
    let mut sync_vars = BTreeMap::new();
    sync_vars.insert("DEPLOYMENT_MODE".into(), "single-owner".into());
    sync_vars.insert("WEB_ORIGINS".into(), "http://127.0.0.1".into());

    let mut relay_vars = BTreeMap::new();
    relay_vars.insert("MONTHLY_GB".into(), "50".into());

    let mut signal_vars = BTreeMap::new();
    signal_vars.insert("MONTHLY_GB".into(), "50".into());

    SetupPlan {
        owner_tag: TEST_OWNER_TAG.into(),
        account_id: None,
        allow_paid_plan: false,
        workers: vec![
            WorkerSpec {
                name: "test-sync".into(),
                bundle: sample_bundle(),
                d1: vec![D1BindingSpec {
                    binding: "DB_0".into(),
                    database_name: "test-sync-db".into(),
                    migrations: vec![SqlMigration {
                        name: "0001_init.sql".into(),
                        sql: "CREATE TABLE items (id TEXT PRIMARY KEY);".into(),
                    }],
                }],
                r2: vec![R2BindingSpec {
                    binding: "BLOBS".into(),
                    bucket_name: "test-sync-blobs".into(),
                }],
                durable_objects: Vec::new(),
                durable_object_migrations: Vec::new(),
                vars: sync_vars,
                secrets: vec![SecretSpec {
                    name: "APP_SECRET".into(),
                    source: SecretSource::GenerateRandomHex {
                        bytes: 32,
                        store_entry: Some("test-sync/app-secret".into()),
                    },
                    policy: SecretPolicy::CreateIfMissing,
                }],
                turn_key: None,
                crons: vec!["17 3 * * *".into()],
                enable_workers_dev: true,
            },
            WorkerSpec {
                name: "test-relay".into(),
                bundle: sample_bundle(),
                d1: Vec::new(),
                r2: Vec::new(),
                durable_objects: vec![DurableObjectBinding {
                    binding: "RELAY".into(),
                    class_name: "Relay".into(),
                }],
                durable_object_migrations: vec![DurableObjectMigration {
                    tag: "v1".into(),
                    new_sqlite_classes: vec!["Relay".into()],
                    ..Default::default()
                }],
                vars: relay_vars,
                secrets: Vec::new(),
                turn_key: None,
                crons: Vec::new(),
                enable_workers_dev: true,
            },
            WorkerSpec {
                name: "test-signal".into(),
                bundle: sample_bundle(),
                d1: Vec::new(),
                r2: Vec::new(),
                durable_objects: vec![
                    DurableObjectBinding {
                        binding: "ROOM".into(),
                        class_name: "Room".into(),
                    },
                    DurableObjectBinding {
                        binding: "LEDGER".into(),
                        class_name: "Ledger".into(),
                    },
                ],
                durable_object_migrations: vec![DurableObjectMigration {
                    tag: "v1".into(),
                    new_sqlite_classes: vec!["Room".into(), "Ledger".into()],
                    ..Default::default()
                }],
                vars: signal_vars,
                secrets: Vec::new(),
                turn_key: Some(TurnKeySpec {
                    key_name: "test-turn".into(),
                    id_secret_name: "TURN_KEY_ID".into(),
                    token_secret_name: "TURN_KEY_API_TOKEN".into(),
                    fallback_api_token: None,
                }),
                crons: Vec::new(),
                enable_workers_dev: true,
            },
        ],
    }
}

#[test]
fn fresh_apply_and_idempotent_second_run_change_nothing() -> Result<(), String> {
    let initial = MockState {
        subdomain: Some("example-sub".into()),
        ..MockState::default()
    };
    let server = MockServer::start(initial)?;
    let sink = MemorySink(Mutex::new(BTreeMap::new()));
    let client = server.client().with_secret_sink(&sink);
    let token = Secret::new(TEST_TOKEN);
    let plan = sample_plan();

    let first = client.apply(&token, &plan).map_err(|e| e.to_string())?;
    assert_eq!(first.account_id, TEST_ACCOUNT_ID);
    assert_eq!(first.workers.len(), 3);
    let w0 = first.workers.first().ok_or("missing worker 0")?;
    let w2 = first.workers.get(2).ok_or("missing worker 2")?;
    assert!(w0.created);
    assert_eq!(w0.migrations_applied, vec!["0001_init.sql"]);
    assert_eq!(w0.secrets_written, vec!["APP_SECRET"]);
    assert!(w2.turn_key_created);
    assert!(!w2.turn_key_preserved);

    let (d1_count_1, r2_count_1, turn_count_1, secret_1, turn_tok_1) = {
        let st = server.state.lock().map_err(|_| "lock")?;
        let s1 = st
            .workers
            .get("test-sync")
            .and_then(|w| w.secrets.get("APP_SECRET"))
            .cloned()
            .ok_or("missing APP_SECRET")?;
        let t1 = st
            .workers
            .get("test-signal")
            .and_then(|w| w.secrets.get("TURN_KEY_API_TOKEN"))
            .cloned()
            .ok_or("missing TURN_KEY_API_TOKEN")?;
        (st.d1.len(), st.r2.len(), st.turn_keys.len(), s1, t1)
    };
    assert_eq!(d1_count_1, 1);
    assert_eq!(r2_count_1, 1);
    assert_eq!(turn_count_1, 1);

    let second = client.apply(&token, &plan).map_err(|e| e.to_string())?;
    let sw0 = second.workers.first().ok_or("missing worker 0")?;
    let sw2 = second.workers.get(2).ok_or("missing worker 2")?;
    assert!(!sw0.created);
    assert!(sw0.migrations_applied.is_empty());
    assert!(sw0.secrets_written.is_empty());
    assert_eq!(sw0.secrets_preserved, vec!["APP_SECRET"]);
    assert!(!sw2.turn_key_created);
    assert!(sw2.turn_key_preserved);

    let st = server.state.lock().map_err(|_| "lock")?;
    assert_eq!(st.d1.len(), 1);
    assert_eq!(st.r2.len(), 1);
    assert_eq!(st.turn_keys.len(), 1);
    assert_eq!(
        st.workers
            .get("test-sync")
            .and_then(|w| w.secrets.get("APP_SECRET"))
            .map(String::as_str),
        Some(secret_1.as_str())
    );
    assert_eq!(
        st.workers
            .get("test-signal")
            .and_then(|w| w.secrets.get("TURN_KEY_API_TOKEN"))
            .map(String::as_str),
        Some(turn_tok_1.as_str())
    );
    Ok(())
}

#[test]
fn resumes_after_error_and_after_connection_drop_post_apply() -> Result<(), String> {
    // 1. Pre-apply HTTP 500 at every stop point.
    let fail_points = [
        ("POST", "/r2/buckets"),
        ("POST", "/d1/database"),
        ("PUT", "/workers/scripts/test-sync"),
        ("POST", "/query"),
        ("PUT", "/workers/scripts/test-sync/secrets"),
        ("PUT", "/workers/scripts/test-sync/schedules"),
        ("POST", "/workers/scripts/test-sync/subdomain"),
        ("POST", "/realtime/turn_keys"),
        ("PUT", "/workers/scripts/test-signal/secrets"),
    ];
    for (method, path_part) in fail_points {
        let initial = MockState {
            subdomain: Some("resume-sub".into()),
            fail_once: Some((
                method.to_owned(),
                path_part.to_owned(),
                500,
                json!({ "success": false, "errors": [{ "code": 5000, "message": "injected stop point" }] }),
            )),
            ..MockState::default()
        };
        let server = MockServer::start(initial)?;
        let sink = MemorySink(Mutex::new(BTreeMap::new()));
        let client = server.client().with_secret_sink(&sink);
        let token = Secret::new(TEST_TOKEN);
        let plan = sample_plan();

        assert!(client.apply(&token, &plan).is_err());
        let resumed = client
            .apply(&token, &plan)
            .map_err(|e| format!("resume failed for error at {method} {path_part}: {e}"))?;
        assert_eq!(resumed.workers.len(), 3);
        let st = server.state.lock().map_err(|_| "lock")?;
        assert_eq!(st.workers.len(), 3);
        assert_eq!(st.d1.len(), 1);
        assert_eq!(st.r2.len(), 1);
        assert_eq!(st.turn_keys.len(), 1);
    }

    // 2. Connection dropped AFTER Cloudflare already applied the mutation (create R2, create D1,
    //    intent upload, and final bound Worker upload). Must finish cleanly with 1 D1, 1 R2, 3 Workers!
    let drop_points = [
        ("POST", "/r2/buckets", 0u32),
        ("POST", "/d1/database", 0u32),
        // skip=0 drops after intent upload; skip=1 drops after final bound Worker upload.
        ("PUT", "/workers/scripts/test-sync", 0u32),
        ("PUT", "/workers/scripts/test-sync", 1u32),
    ];
    for (method, path_part, skip) in drop_points {
        let initial = MockState {
            subdomain: Some("drop-sub".into()),
            drop_after_apply: Some((method.to_owned(), path_part.to_owned(), skip)),
            ..MockState::default()
        };
        let server = MockServer::start(initial)?;
        let sink = MemorySink(Mutex::new(BTreeMap::new()));
        let client = server.client().with_secret_sink(&sink);
        let token = Secret::new(TEST_TOKEN);
        let plan = sample_plan();

        assert!(
            client.apply(&token, &plan).is_err(),
            "expected TCP drop after {method} {path_part} (skip={skip}) to fail"
        );
        let resumed = client.apply(&token, &plan).map_err(|e| {
            format!("resume failed after drop on {method} {path_part} (skip={skip}): {e}")
        })?;
        assert_eq!(resumed.workers.len(), 3);
        let st = server.state.lock().map_err(|_| "lock")?;
        assert_eq!(
            st.workers.len(),
            3,
            "drop on {method} {path_part} skip={skip}"
        );
        assert_eq!(
            st.d1.len(),
            1,
            "must reuse single D1 after drop on {method} {path_part}"
        );
        assert_eq!(
            st.r2.len(),
            1,
            "must reuse single R2 after drop on {method} {path_part}"
        );
        assert_eq!(st.turn_keys.len(), 1);
    }
    Ok(())
}

#[test]
fn refuses_untagged_worker_even_when_workers_dev_is_off() -> Result<(), String> {
    let mut initial = MockState {
        subdomain: Some("example-sub".into()),
        ..MockState::default()
    };
    initial.workers.insert(
        "test-relay".into(),
        MockWorker {
            tags: Vec::new(),
            subdomain_enabled: false,
            ..Default::default()
        },
    );
    let server = MockServer::start(initial)?;
    let client = server.client();
    let token = Secret::new(TEST_TOKEN);

    let err = client.apply(&token, &sample_plan());
    assert!(matches!(
        err,
        Err(SetupError::ForeignWorker { ref worker_name, .. }) if worker_name == "test-relay"
    ));

    let st = server.state.lock().map_err(|_| "lock")?;
    assert_eq!(
        st.workers.get("test-relay").map(|w| w.upload_count),
        Some(0)
    );
    assert!(st.d1.is_empty());
    assert!(st.r2.is_empty());
    Ok(())
}

#[test]
fn refuses_unbound_foreign_d1_and_r2() -> Result<(), String> {
    let mut initial = MockState {
        subdomain: Some("example-sub".into()),
        ..MockState::default()
    };
    initial.d1.insert(
        "foreign-d1-uuid".into(),
        MockD1 {
            uuid: "foreign-d1-uuid".into(),
            name: "test-sync-db".into(),
            ..Default::default()
        },
    );
    let server = MockServer::start(initial)?;
    let client = server.client();
    let token = Secret::new(TEST_TOKEN);
    let err = client.apply(&token, &sample_plan());
    assert!(matches!(
        err,
        Err(SetupError::ForeignResource {
            kind: "D1 database",
            ..
        })
    ));

    let mut initial2 = MockState {
        subdomain: Some("example-sub".into()),
        ..MockState::default()
    };
    initial2.r2.insert("test-sync-blobs".into());
    let server2 = MockServer::start(initial2)?;
    let client2 = server2.client();
    let err2 = client2.apply(&token, &sample_plan());
    assert!(matches!(
        err2,
        Err(SetupError::ForeignResource {
            kind: "R2 bucket",
            ..
        })
    ));
    Ok(())
}

#[test]
fn refuses_wrong_bundle_hash_before_any_api_call() -> Result<(), String> {
    let initial = MockState {
        subdomain: Some("example-sub".into()),
        ..MockState::default()
    };
    let server = MockServer::start(initial)?;
    let client = server.client();
    let token = Secret::new(TEST_TOKEN);

    let mut plan = sample_plan();
    if let Some(w) = plan.workers.first_mut() {
        if let Some(p) = w.bundle.parts.first_mut() {
            p.sha256 = "0".repeat(64);
        }
    }
    let err = client.apply(&token, &plan);
    assert!(matches!(err, Err(SetupError::BundleIntegrity(_))));
    let st = server.state.lock().map_err(|_| "lock")?;
    assert!(st.requests.is_empty());
    Ok(())
}

#[test]
fn set_worker_vars_updates_without_reinstall_and_survives_subsequent_apply() -> Result<(), String> {
    let mut initial = MockState {
        subdomain: Some("example-sub".into()),
        ..MockState::default()
    };
    initial.workers.insert(
        "foreign-worker".into(),
        MockWorker {
            tags: Vec::new(),
            ..Default::default()
        },
    );
    let server = MockServer::start(initial)?;
    let sink = MemorySink(Mutex::new(BTreeMap::new()));
    let client = server.client().with_secret_sink(&sink);
    let token = Secret::new(TEST_TOKEN);
    let plan = sample_plan();

    client.apply(&token, &plan).map_err(|e| e.to_string())?;
    let uploads_after_first = {
        let st = server.state.lock().map_err(|_| "lock")?;
        st.workers
            .get("test-sync")
            .map(|w| w.upload_count)
            .unwrap_or(0)
    };

    let root_key = "a".repeat(64);
    let mut updates = BTreeMap::new();
    updates.insert("OWNER_ROOT_SIGN_KEY".into(), Some(root_key.clone()));
    client
        .set_worker_vars(
            &token,
            TEST_ACCOUNT_ID,
            TEST_OWNER_TAG,
            "test-sync",
            &updates,
        )
        .map_err(|e| e.to_string())?;

    {
        let st = server.state.lock().map_err(|_| "lock")?;
        let w = st.workers.get("test-sync").ok_or("missing test-sync")?;
        assert_eq!(
            w.upload_count, uploads_after_first,
            "var update must NOT re-upload code"
        );
        assert_eq!(w.settings_patch_count, 1);
    }

    client.apply(&token, &plan).map_err(|e| e.to_string())?;
    {
        let st = server.state.lock().map_err(|_| "lock")?;
        let w = st.workers.get("test-sync").ok_or("missing test-sync")?;
        assert!(
            w.bindings.iter().any(|b| {
                b.get("name").and_then(Value::as_str) == Some("OWNER_ROOT_SIGN_KEY")
                    && b.get("text").and_then(Value::as_str) == Some(root_key.as_str())
            }),
            "OWNER_ROOT_SIGN_KEY must survive a subsequent apply"
        );
    }

    let err = client.set_worker_vars(
        &token,
        TEST_ACCOUNT_ID,
        TEST_OWNER_TAG,
        "foreign-worker",
        &updates,
    );
    assert!(matches!(err, Err(SetupError::ForeignWorker { .. })));
    Ok(())
}

#[test]
fn refuses_unknown_do_migration_tag_before_upload() -> Result<(), String> {
    let mut initial = MockState {
        subdomain: Some("example-sub".into()),
        ..MockState::default()
    };
    initial.workers.insert(
        "test-relay".into(),
        MockWorker {
            tags: vec![TEST_OWNER_TAG.into()],
            migration_tag: Some("v99-future".into()),
            ..Default::default()
        },
    );
    let server = MockServer::start(initial)?;
    let client = server.client();
    let err = client.apply(&Secret::new(TEST_TOKEN), &sample_plan());
    assert!(matches!(err, Err(SetupError::InvalidConfig(_))));
    let st = server.state.lock().map_err(|_| "lock")?;
    assert_eq!(
        st.workers.get("test-relay").map(|w| w.upload_count),
        Some(0)
    );
    assert!(st.d1.is_empty());
    Ok(())
}

#[test]
fn refuses_modified_d1_migration_sha256_mismatch() -> Result<(), String> {
    let initial = MockState {
        subdomain: Some("example-sub".into()),
        ..MockState::default()
    };
    let server = MockServer::start(initial)?;
    let sink = MemorySink(Mutex::new(BTreeMap::new()));
    let client = server.client().with_secret_sink(&sink);
    let token = Secret::new(TEST_TOKEN);

    let mut plan = sample_plan();
    client.apply(&token, &plan).map_err(|e| e.to_string())?;

    if let Some(sync_w) = plan.workers.first_mut() {
        if let Some(d1) = sync_w.d1.first_mut() {
            if let Some(mig) = d1.migrations.first_mut() {
                mig.sql = "CREATE TABLE items (id TEXT PRIMARY KEY, extra INT);".into();
            }
        }
    }
    let err = client.apply(&token, &plan);
    assert!(matches!(
        err,
        Err(SetupError::InvalidConfig(ref m)) if m.contains("modified after being applied")
    ));
    Ok(())
}

#[test]
fn turn_never_promotes_pending_pair_and_preserves_pending_on_failed_delete() -> Result<(), String> {
    let mut initial = MockState {
        subdomain: Some("example-sub".into()),
        turn_requires_fallback: true,
        ..MockState::default()
    };
    initial.turn_keys.insert(
        "unmanaged-turn-uid".into(),
        MockTurnKey {
            uid: "unmanaged-turn-uid".into(),
            name: "foreign-test".into(),
            api_token: "unmanaged-tok".into(),
        },
    );
    let server = MockServer::start(initial)?;
    let sink = MemorySink(Mutex::new(BTreeMap::new()));
    let client = server.client().with_secret_sink(&sink);
    let token = Secret::new(TEST_TOKEN);

    let mut plan = sample_plan();
    if let Some(sig) = plan.workers.get_mut(2) {
        if let Some(tk) = sig.turn_key.as_mut() {
            tk.fallback_api_token = Some(Secret::new(FALLBACK_TOKEN));
        }
    }

    // 1. Fresh install with TURN verification failing -> no secrets written, broken key deleted.
    {
        let mut st = server.state.lock().map_err(|_| "lock")?;
        st.fail_turn_verify = true;
    }
    assert!(matches!(
        client.apply(&token, &plan),
        Err(SetupError::TurnVerificationFailed { .. })
    ));
    {
        let st = server.state.lock().map_err(|_| "lock")?;
        let sig = st.workers.get("test-signal").ok_or("missing test-signal")?;
        assert!(sig.secrets.is_empty());
        assert_eq!(st.turn_keys.len(), 1);
    }

    // 2. Allow verify to pass -> succeeds and creates first managed key.
    {
        let mut st = server.state.lock().map_err(|_| "lock")?;
        st.fail_turn_verify = false;
    }
    client.apply(&token, &plan).map_err(|e| e.to_string())?;
    let first_uid = {
        let st = server.state.lock().map_err(|_| "lock")?;
        st.workers
            .get("test-signal")
            .and_then(|w| w.secrets.get("TURN_KEY_ID"))
            .cloned()
            .ok_or("missing first TURN_KEY_ID")?
    };

    // 3. Mismatched secret stop: remove TURN_KEY_ID while old TURN_KEY_API_TOKEN stays present,
    //    and drop the TCP connection AFTER the first PUT .../secrets (writing new TURN_KEY_ID)
    //    so Worker now has BOTH secret names (new ID + OLD token!) PLUS a PENDING binding!
    //    Next run MUST NOT promote that mismatched pair; it MUST delete the pending key and
    //    install a fresh matching (TURN_KEY_ID, TURN_KEY_API_TOKEN) pair!
    {
        let mut st = server.state.lock().map_err(|_| "lock")?;
        if let Some(w) = st.workers.get_mut("test-signal") {
            w.secrets.remove("TURN_KEY_ID");
        }
        st.drop_after_apply = Some((
            "PUT".into(),
            "/workers/scripts/test-signal/secrets".into(),
            0,
        ));
    }
    assert!(client.apply(&token, &plan).is_err());

    let pending_uid_after_drop = {
        let st = server.state.lock().map_err(|_| "lock")?;
        let w = st.workers.get("test-signal").ok_or("missing test-signal")?;
        assert!(w.secrets.contains_key("TURN_KEY_ID"));
        assert!(w.secrets.contains_key("TURN_KEY_API_TOKEN"));
        w.bindings
            .iter()
            .find_map(|b| {
                if b.get("name").and_then(Value::as_str) == Some(PENDING_TURN_KEY_UID_BINDING) {
                    b.get("text").and_then(Value::as_str).map(str::to_owned)
                } else {
                    None
                }
            })
            .ok_or("PENDING binding must remain set after failed secret write")?
    };

    // 4. Fail DELETE of the stale pending key once -> PENDING MUST NOT be cleared!
    {
        let mut st = server.state.lock().map_err(|_| "lock")?;
        st.fail_once = Some((
            "DELETE".into(),
            format!("/realtime/turn_keys/{pending_uid_after_drop}"),
            500,
            json!({ "success": false, "errors": [{ "code": 5000, "message": "delete failed" }] }),
        ));
    }
    assert!(client.apply(&token, &plan).is_err());
    {
        let st = server.state.lock().map_err(|_| "lock")?;
        let w = st.workers.get("test-signal").ok_or("missing test-signal")?;
        assert!(
            w.bindings.iter().any(
                |b| b.get("name").and_then(Value::as_str) == Some(PENDING_TURN_KEY_UID_BINDING)
            ),
            "PENDING must stay recorded when deleting the stale pending key fails"
        );
    }

    // 5. Retry succeeds: deletes pending key, creates brand-new consistent pair, deletes old first_uid,
    //    and leaves unmanaged-turn-uid untouched!
    let recovered = client.apply(&token, &plan).map_err(|e| e.to_string())?;
    let sig_out = recovered.workers.get(2).ok_or("missing signal outcome")?;
    assert!(sig_out.turn_key_created);
    assert!(!sig_out.turn_key_preserved);
    assert!(sig_out.old_turn_key_deleted);

    let st = server.state.lock().map_err(|_| "lock")?;
    assert!(!st.turn_keys.contains_key(&first_uid));
    assert!(!st.turn_keys.contains_key(&pending_uid_after_drop));
    assert!(st.turn_keys.contains_key("unmanaged-turn-uid"));
    let w = st.workers.get("test-signal").ok_or("missing test-signal")?;
    let final_id = w
        .secrets
        .get("TURN_KEY_ID")
        .ok_or("missing final TURN_KEY_ID")?;
    let final_tok = w
        .secrets
        .get("TURN_KEY_API_TOKEN")
        .ok_or("missing final TURN_KEY_API_TOKEN")?;
    let active_tk = st.turn_keys.get(final_id).ok_or("final TURN key missing")?;
    assert_eq!(
        active_tk.api_token, *final_tok,
        "final TURN_KEY_ID and TURN_KEY_API_TOKEN MUST belong to the same live key"
    );
    assert!(w.bindings.iter().any(|b| {
        b.get("name").and_then(Value::as_str) == Some(MANAGED_TURN_KEY_UID_BINDING)
            && b.get("text").and_then(Value::as_str) == Some(final_id.as_str())
    }));
    Ok(())
}

#[test]
fn unauthorized_401_does_not_trigger_fallback_token() -> Result<(), String> {
    let initial = MockState {
        subdomain: Some("example-sub".into()),
        turn_returns_401: true,
        ..MockState::default()
    };
    let server = MockServer::start(initial)?;
    let sink = MemorySink(Mutex::new(BTreeMap::new()));
    let client = server.client().with_secret_sink(&sink);

    let mut plan = sample_plan();
    if let Some(sig) = plan.workers.get_mut(2) {
        if let Some(tk) = sig.turn_key.as_mut() {
            tk.fallback_api_token = Some(Secret::new(FALLBACK_TOKEN));
        }
    }
    let err = client.apply(&Secret::new(TEST_TOKEN), &plan);
    assert!(matches!(
        err,
        Err(SetupError::Unauthorized { status: 401, .. })
    ));
    let st = server.state.lock().map_err(|_| "lock")?;
    assert!(st.turn_keys.is_empty());
    Ok(())
}

#[test]
fn stops_instead_of_moving_to_paid_plan_and_does_not_misclassify_10074() -> Result<(), String> {
    let mut plan = sample_plan();
    if let Some(relay) = plan.workers.get_mut(1) {
        relay.durable_object_migrations = vec![DurableObjectMigration {
            tag: "v1".into(),
            new_classes: vec!["Relay".into()],
            ..Default::default()
        }];
    }
    assert!(matches!(
        plan.validate(),
        Err(SetupError::PaidPlanRequired { .. })
    ));

    let initial = MockState {
        subdomain: Some("example-sub".into()),
        fail_once: Some((
            "POST".into(),
            "/r2/buckets".into(),
            402,
            json!({ "success": false, "errors": [{ "code": 10042, "message": "Please enable R2 in the Cloudflare dashboard" }] }),
        )),
        ..MockState::default()
    };
    let server = MockServer::start(initial)?;
    let api_err = server
        .client()
        .apply(&Secret::new(TEST_TOKEN), &sample_plan());
    assert!(matches!(api_err, Err(SetupError::PaidPlanRequired { .. })));

    let initial2 = MockState {
        subdomain: Some("example-sub".into()),
        fail_once: Some((
            "PUT".into(),
            "/workers/scripts/test-sync".into(),
            400,
            json!({ "success": false, "errors": [{ "code": 10074, "message": "migration tag already applied" }] }),
        )),
        ..MockState::default()
    };
    let server2 = MockServer::start(initial2)?;
    let mig_err = server2
        .client()
        .apply(&Secret::new(TEST_TOKEN), &sample_plan());
    assert!(matches!(
        mig_err,
        Err(SetupError::Api {
            code: Some(10074),
            ..
        })
    ));
    Ok(())
}

#[test]
fn paginates_accounts_d1_and_r2_using_documented_result_info() -> Result<(), String> {
    let mut initial = MockState {
        accounts: vec![
            ("acct-page-1".into(), "First Account".into()),
            (TEST_ACCOUNT_ID.into(), "Second Account".into()),
        ],
        subdomain: Some("example-sub".into()),
        page_size: Some(1),
        ..MockState::default()
    };
    initial.d1.insert(
        "aaa-decoy-uuid".into(),
        MockD1 {
            uuid: "aaa-decoy-uuid".into(),
            name: "aaa-decoy-db".into(),
            ..Default::default()
        },
    );
    initial.d1.insert(
        "zzz-owned-uuid".into(),
        MockD1 {
            uuid: "zzz-owned-uuid".into(),
            name: "test-sync-db".into(),
            ..Default::default()
        },
    );
    initial.r2.insert("aaa-decoy-bucket".into());
    initial.r2.insert("test-sync-blobs".into());
    initial.workers.insert(
        "test-sync".into(),
        MockWorker {
            tags: vec![TEST_OWNER_TAG.into()],
            bindings: vec![
                json!({ "type": "d1", "name": "DB_0", "id": "zzz-owned-uuid" }),
                json!({ "type": "r2_bucket", "name": "BLOBS", "bucket_name": "test-sync-blobs" }),
            ],
            ..Default::default()
        },
    );

    let server = MockServer::start(initial)?;
    let sink = MemorySink(Mutex::new(BTreeMap::new()));
    let client = server.client().with_secret_sink(&sink);
    let token = Secret::new(TEST_TOKEN);

    // Verify list_accounts follows total_count across pages with valid per_page <= 50.
    let accounts = client.list_accounts(&token).map_err(|e| e.to_string())?;
    assert_eq!(accounts.len(), 2);

    // Select TEST_ACCOUNT_ID explicitly and verify D1 & R2 on page 2 are found and reused.
    let mut plan = sample_plan();
    plan.account_id = Some(TEST_ACCOUNT_ID.into());
    let report = client.apply(&token, &plan).map_err(|e| e.to_string())?;
    let w0 = report.workers.first().ok_or("missing worker 0")?;
    assert_eq!(
        w0.d1_databases.get("DB_0").map(String::as_str),
        Some("zzz-owned-uuid"),
        "must find owned D1 database on page 2 via total_count"
    );
    let st = server.state.lock().map_err(|_| "lock")?;
    assert_eq!(st.d1.len(), 2);
    assert_eq!(st.r2.len(), 2);
    Ok(())
}

#[test]
fn rejects_invalid_explicit_account_id() -> Result<(), String> {
    let mut plan = sample_plan();
    plan.account_id = Some("../evil/path".into());
    assert!(matches!(plan.validate(), Err(SetupError::InvalidConfig(_))));
    Ok(())
}

#[test]
fn oauth_refreshes_without_browser_and_redacts_debug() -> Result<(), String> {
    let server = MockServer::start(MockState::default())?;
    let cfg = CloudflareAuthConfig::new("test-client-id").with_endpoint_overrides(
        format!("{}/oauth2/auth", server.base_url),
        format!("{}/oauth2/token", server.base_url),
    );
    let session = CloudflareSession::with_memory_store(cfg, server.loopback_http())
        .map_err(|e| e.to_string())?;
    session
        .save_tokens(&TokenSet {
            access_token: Secret::new("initial-secret-token"),
            token_type: "bearer".into(),
            expires_in: Some(Duration::from_secs(1)),
            refresh_token: Some(Secret::new("initial-refresh-secret")),
            scope: Some("offline_access".into()),
            id_token: None,
            obtained_at: SystemTime::now(),
        })
        .map_err(|e| e.to_string())?;

    let refreshed = session
        .refresh_without_browser()
        .map_err(|e| e.to_string())?;
    assert_eq!(refreshed.expose(), "refreshed-access-1");

    let dbg = format!("{session:?}");
    assert!(!dbg.contains("refreshed-access-1"));
    assert!(!dbg.contains("rotated-refresh-1"));
    Ok(())
}

#[test]
fn create_turn_key_accepts_legacy_api_token_alias() -> Result<(), String> {
    let initial = MockState {
        turn_use_legacy_api_token: true,
        ..MockState::default()
    };
    let server = MockServer::start(initial)?;
    let api = CloudflareApiClient::with_http_and_urls(
        server.loopback_http(),
        format!("{}/client/v4", server.base_url),
        format!("{}/turn/keys", server.base_url),
    );
    let token = Secret::new(TEST_TOKEN);

    let created = api
        .create_turn_key(&token, TEST_ACCOUNT_ID, "legacy-turn")
        .map_err(|e| e.to_string())?;
    assert_eq!(created.uid, "turn-uid-1");
    assert_eq!(created.api_token.expose(), "turn-secret-token-1");
    Ok(())
}

/// Make one `apply_over` call against the mock server.
fn send_to_mock(http: &Client, base: &str, call: crate::Call) -> Result<crate::Reply, String> {
    let url = call
        .url
        .replace(
            crate::api::DEFAULT_API_BASE_URL,
            &format!("{base}/client/v4"),
        )
        .replace(
            crate::api::DEFAULT_TURN_BASE_URL,
            &format!("{base}/turn/keys"),
        );
    let method = match call.method {
        "GET" => rightkit_http::Method::Get,
        "POST" => rightkit_http::Method::Post,
        "PUT" => rightkit_http::Method::Put,
        "PATCH" => rightkit_http::Method::Patch,
        _ => rightkit_http::Method::Delete,
    };
    let mut request = rightkit_http::Request::new(method, url);
    for (name, value) in call.headers {
        request = request.header(name, value);
    }
    if let Some(body) = call.body {
        request = request.body(body);
    }
    let response = http.send_any(&request).map_err(|e| e.to_string())?;
    Ok(crate::Reply {
        status: response.status,
        body: response.body,
    })
}

/// The futures here are ready at once, so one poll finishes them.
fn finish<T>(future: impl std::future::Future<Output = T>) -> Option<T> {
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match std::pin::pin!(future).poll(&mut context) {
        std::task::Poll::Ready(value) => Some(value),
        std::task::Poll::Pending => None,
    }
}

#[test]
fn apply_over_makes_each_call_once_and_ends_where_apply_does() -> Result<(), String> {
    let server = MockServer::start(MockState {
        subdomain: Some("example-sub".into()),
        ..MockState::default()
    })?;
    let http = server.loopback_http();
    let token = Secret::new(TEST_TOKEN);
    let mut plan = sample_plan();
    // A host of `apply_over` has no credential store, so nothing in its plan may ask for one.
    for secret in plan.workers.iter_mut().flat_map(|w| w.secrets.iter_mut()) {
        if let SecretSource::GenerateRandomHex { store_entry, .. } = &mut secret.source {
            *store_entry = None;
        }
    }
    let made = std::cell::RefCell::new(Vec::<String>::new());
    let run = || {
        finish(crate::apply_over(
            &plan,
            &token,
            1_800_000_000_000,
            |call| {
                made.borrow_mut()
                    .push(format!("{} {}", call.method, call.url));
                std::future::ready(send_to_mock(&http, &server.base_url, call))
            },
        ))
        .ok_or_else(|| "pending".to_owned())?
        .map_err(|e| e.to_string())
    };

    let report = run()?;
    assert_eq!(report.workers.len(), 3);
    let sync = report.workers.first().ok_or("no worker")?;
    assert!(sync.created);
    assert_eq!(sync.migrations_applied, vec!["0001_init.sql"]);
    assert_eq!(sync.secrets_written, vec!["APP_SECRET"]);
    {
        let st = server.state.lock().map_err(|_| "lock")?;
        assert_eq!((st.d1.len(), st.r2.len(), st.turn_keys.len()), (1, 1, 1));
    }
    // The same requests, in the same order, as the blocking `apply` makes against a fresh account.
    let reference = MockServer::start(MockState {
        subdomain: Some("example-sub".into()),
        ..MockState::default()
    })?;
    reference
        .client()
        .apply(&token, &plan)
        .map_err(|e| e.to_string())?;
    let requests = |s: &MockServer| -> Result<Vec<(String, String)>, String> {
        Ok(s.state.lock().map_err(|_| "lock")?.requests.clone())
    };
    assert_eq!(requests(&server)?, requests(&reference)?);
    assert_eq!(made.borrow().len(), requests(&reference)?.len());

    made.borrow_mut().clear();
    let again = run()?;
    assert!(again.workers.iter().all(|w| w.secrets_written.is_empty()));
    let sync = again.workers.first().ok_or("no worker")?;
    assert!(!sync.created && sync.migrations_applied.is_empty());

    // A host that cannot make a call ends the set-up with its reason.
    let failed = finish(crate::apply_over(&plan, &token, 0, |_| {
        std::future::ready(Err("offline".to_owned()))
    }))
    .ok_or("pending")?;
    assert!(matches!(failed, Err(SetupError::Transport(m)) if m == "offline"));
    Ok(())
}
