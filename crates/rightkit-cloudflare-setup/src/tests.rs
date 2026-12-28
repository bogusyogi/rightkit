//! Local HTTP mock-server tests for `rightkit-cloudflare-setup`.
//!
//! Covers fresh multi-Worker provisioning, idempotent re-runs ("second run changes nothing"),
//! resume from EVERY stop point (including pre-upload D1/R2 rollback), untagged Worker / foreign
//! D1 / foreign R2 refusals, pinned SHA-256 hash verification, var updates without reinstall (and
//! preservation across subsequent `apply`), unknown DO migration tag refusal, single-request D1
//! migrations + SHA-256 tamper refusal, TURN key verify-before-write & crash recovery, HTTP 401
//! vs 403 fallback separation, pagination on list endpoints, explicit `account_id` validation,
//! paid-plan guards, and browserless OAuth token refresh.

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
    WorkerModulePart, WorkerSpec, MANAGED_TURN_KEY_UID_BINDING,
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
    /// Maps migration name -> recorded sha256.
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
    subdomain: Option<String>,
    workers: BTreeMap<String, MockWorker>,
    d1: BTreeMap<String, MockD1>,
    r2: BTreeSet<String>,
    turn_keys: BTreeMap<String, MockTurnKey>,
    next_id: u32,
    /// Inject a one-shot failure on the next matching request: `(method, path_contains, status, body)`.
    fail_once: Option<(String, String, u16, Value)>,
    /// Persistent failure rule for TURN verification endpoint.
    fail_turn_verify: bool,
    /// Require FALLBACK_TOKEN on `/realtime/turn_keys` with HTTP 403.
    turn_requires_fallback: bool,
    /// Return HTTP 401 on `/realtime/turn_keys` for non-fallback token.
    turn_returns_401: bool,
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
    fn start(initial: MockState) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        listener
            .set_nonblocking(true)
            .map_err(|e| e.to_string())?;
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
                        if let Some((method, path, headers, body)) = read_http_request(&mut stream) {
                            let (status, resp_body) =
                                handle_mock_request(&state_bg, &method, &path, &headers, &body);
                            let _ = write_http_response(&mut stream, status, &resp_body);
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
        let mut cfg = ClientConfig::default();
        cfg.address_policy = AddressPolicy::default().allow_loopback();
        cfg.https_only = false;
        let http = Client::new(cfg);
        let api = CloudflareApiClient::with_http_and_urls(
            http,
            format!("{}/client/v4", self.base_url),
            format!("{}/turn/keys", self.base_url),
        );
        CloudflareSetupClient::with_api(api)
    }

    fn loopback_http(&self) -> Client {
        let mut cfg = ClientConfig::default();
        cfg.address_policy = AddressPolicy::default().allow_loopback();
        cfg.https_only = false;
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

fn read_http_request(
    stream: &mut std::net::TcpStream,
) -> Option<(String, String, BTreeMap<String, String>, Vec<u8>)> {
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
    (200, json!({ "success": true, "result": result, "errors": [] }))
}

fn cf_ok_paged(result: Value, page: u32, total_pages: u32) -> (u16, Value) {
    (
        200,
        json!({
            "success": true,
            "result": result,
            "result_info": { "page": page, "total_pages": total_pages },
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

fn handle_mock_request(
    state_arc: &Arc<Mutex<MockState>>,
    method: &str,
    full_path: &str,
    headers: &BTreeMap<String, String>,
    body: &[u8],
) -> (u16, Value) {
    let Ok(mut st) = state_arc.lock() else {
        return cf_err(500, 1000, "lock poisoned");
    };
    st.requests.push((method.to_owned(), full_path.to_owned()));

    let (path, query) = full_path.split_once('?').unwrap_or((full_path, ""));

    if let Some((fm, fp, fstatus, fbody)) = st.fail_once.clone() {
        if method == fm && path.contains(&fp) {
            st.fail_once = None;
            return (fstatus, fbody);
        }
    }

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
        return cf_ok_paged(
            json!([{ "id": TEST_ACCOUNT_ID, "name": "Test Account" }]),
            1,
            1,
        );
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
                            .filter_map(|v| v.get("cron").and_then(Value::as_str).map(str::to_owned))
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
                let all: Vec<Value> = st
                    .d1
                    .values()
                    .map(|d| json!({ "uuid": d.uuid, "name": d.name }))
                    .collect();
                if let Some(ps) = st.page_size {
                    let page = query_param(query, "page")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(1)
                        .max(1);
                    let total_pages = all.len().div_ceil(ps).max(1);
                    let start = (page.saturating_sub(1)).saturating_mul(ps);
                    let end = start.saturating_add(ps).min(all.len());
                    let slice = all.get(start..end).unwrap_or(&[]).to_vec();
                    return cf_ok_paged(
                        Value::Array(slice),
                        u32::try_from(page).unwrap_or(1),
                        u32::try_from(total_pages).unwrap_or(1),
                    );
                }
                return cf_ok_paged(Value::Array(all), 1, 1);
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
        } else if !d1_rest.contains('/') && method == "DELETE" {
            st.d1.remove(d1_rest);
            return cf_ok(Value::Null);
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

    if let Some(bucket_name) = rest.strip_prefix("/r2/buckets/") {
        if !bucket_name.contains('/') && method == "DELETE" {
            st.r2.remove(bucket_name);
            return cf_ok(Value::Null);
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
                    let list: Vec<Value> = st
                        .turn_keys
                        .values()
                        .map(|k| json!({ "uid": k.uid, "name": k.name }))
                        .collect();
                    return cf_ok_paged(Value::Array(list), 1, 1);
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
                    return cf_ok(json!({ "uid": uid, "name": name, "apiToken": api_token }));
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
    let mut initial = MockState::default();
    initial.subdomain = Some("example-sub".into());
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

    // Second run: nothing duplicated, secrets & TURN key preserved, migrations not re-run.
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
fn resumes_cleanly_after_every_stop_point() -> Result<(), String> {
    let stop_points = [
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

    for (method, path_part) in stop_points {
        let mut initial = MockState::default();
        initial.subdomain = Some("resume-sub".into());
        initial.fail_once = Some((
            method.to_owned(),
            path_part.to_owned(),
            500,
            json!({ "success": false, "errors": [{ "code": 5000, "message": "injected stop point" }] }),
        ));
        let server = MockServer::start(initial)?;
        let sink = MemorySink(Mutex::new(BTreeMap::new()));
        let client = server.client().with_secret_sink(&sink);
        let token = Secret::new(TEST_TOKEN);
        let plan = sample_plan();

        let first = client.apply(&token, &plan);
        assert!(
            first.is_err(),
            "expected stop point {method} {path_part} to fail"
        );

        // Every stop point (including R2, D1, and Worker upload) MUST resume cleanly with zero
        // orphaned resources and converge to the exact same final state.
        let resumed = client
            .apply(&token, &plan)
            .map_err(|e| format!("resume failed for {method} {path_part}: {e}"))?;
        assert_eq!(resumed.workers.len(), 3);
        let st = server.state.lock().map_err(|_| "lock")?;
        assert_eq!(st.workers.len(), 3, "stop point {method} {path_part}");
        assert_eq!(st.d1.len(), 1, "stop point {method} {path_part}");
        assert_eq!(st.r2.len(), 1, "stop point {method} {path_part}");
        assert_eq!(st.turn_keys.len(), 1, "stop point {method} {path_part}");
    }
    Ok(())
}

#[test]
fn refuses_untagged_worker_even_when_workers_dev_is_off() -> Result<(), String> {
    let mut initial = MockState::default();
    initial.subdomain = Some("example-sub".into());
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
    assert_eq!(st.workers.get("test-relay").map(|w| w.upload_count), Some(0));
    assert!(st.d1.is_empty());
    assert!(st.r2.is_empty());
    Ok(())
}

#[test]
fn refuses_unbound_foreign_d1_and_r2() -> Result<(), String> {
    let mut initial = MockState::default();
    initial.subdomain = Some("example-sub".into());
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
        Err(SetupError::ForeignResource { kind: "D1 database", .. })
    ));

    let mut initial2 = MockState::default();
    initial2.subdomain = Some("example-sub".into());
    initial2.r2.insert("test-sync-blobs".into());
    let server2 = MockServer::start(initial2)?;
    let client2 = server2.client();
    let err2 = client2.apply(&token, &sample_plan());
    assert!(matches!(
        err2,
        Err(SetupError::ForeignResource { kind: "R2 bucket", .. })
    ));
    Ok(())
}

#[test]
fn refuses_wrong_bundle_hash_before_any_api_call() -> Result<(), String> {
    let mut initial = MockState::default();
    initial.subdomain = Some("example-sub".into());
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
    let mut initial = MockState::default();
    initial.subdomain = Some("example-sub".into());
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

    // 1. Initial apply
    client.apply(&token, &plan).map_err(|e| e.to_string())?;

    // 2. Set OWNER_ROOT_SIGN_KEY out of band without reinstalling
    let root_key = "a".repeat(64);
    let mut updates = BTreeMap::new();
    updates.insert("OWNER_ROOT_SIGN_KEY".into(), Some(root_key.clone()));
    client
        .set_worker_vars(&token, TEST_ACCOUNT_ID, TEST_OWNER_TAG, "test-sync", &updates)
        .map_err(|e| e.to_string())?;

    {
        let st = server.state.lock().map_err(|_| "lock")?;
        let w = st.workers.get("test-sync").ok_or("missing test-sync")?;
        assert_eq!(w.upload_count, 1, "var update must NOT re-upload code");
        assert_eq!(w.settings_patch_count, 1);
    }

    // 3. Re-running `apply` MUST preserve OWNER_ROOT_SIGN_KEY set by `set_worker_vars`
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

    // 4. Untagged Worker refused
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
    let mut initial = MockState::default();
    initial.subdomain = Some("example-sub".into());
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
        Some(0),
        "unknown DO migration tag must stop before uploading"
    );
    assert!(st.d1.is_empty());
    Ok(())
}

#[test]
fn refuses_modified_d1_migration_sha256_mismatch() -> Result<(), String> {
    let mut initial = MockState::default();
    initial.subdomain = Some("example-sub".into());
    let server = MockServer::start(initial)?;
    let sink = MemorySink(Mutex::new(BTreeMap::new()));
    let client = server.client().with_secret_sink(&sink);
    let token = Secret::new(TEST_TOKEN);

    let mut plan = sample_plan();
    client.apply(&token, &plan).map_err(|e| e.to_string())?;

    // Tamper with an already-applied migration's SQL.
    if let Some(sync_w) = plan.workers.first_mut() {
        if let Some(d1) = sync_w.d1.first_mut() {
            if let Some(mig) = d1.migrations.first_mut() {
                mig.sql = "CREATE TABLE items (id TEXT PRIMARY KEY, extra INT);".into();
            }
        }
    }
    let err = client.apply(&token, &plan);
    assert!(
        matches!(err, Err(SetupError::InvalidConfig(ref m)) if m.contains("modified after being applied")),
        "expected sha256 mismatch error, got {err:?}"
    );
    Ok(())
}

#[test]
fn turn_verifies_before_writing_secrets_and_recovers_failed_verify_and_old_delete() -> Result<(), String> {
    let mut initial = MockState::default();
    initial.subdomain = Some("example-sub".into());
    initial.turn_requires_fallback = true;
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

    // 1. Fresh install with TURN verification failing -> secrets MUST NOT be written, broken new
    //    key MUST be deleted, and a second run with verify still failing MUST NOT treat pair as preserved!
    {
        let mut st = server.state.lock().map_err(|_| "lock")?;
        st.fail_turn_verify = true;
    }
    let err1 = client.apply(&token, &plan);
    assert!(matches!(err1, Err(SetupError::TurnVerificationFailed { .. })));
    {
        let st = server.state.lock().map_err(|_| "lock")?;
        let sig = st.workers.get("test-signal").ok_or("missing test-signal")?;
        assert!(sig.secrets.is_empty(), "unverified TURN key must never write secrets");
        assert_eq!(st.turn_keys.len(), 1, "broken new TURN key must be deleted");
        assert!(st.turn_keys.contains_key("unmanaged-turn-uid"));
    }
    let err2 = client.apply(&token, &plan);
    assert!(
        matches!(err2, Err(SetupError::TurnVerificationFailed { .. })),
        "retry must not accept an unverified TURN key"
    );

    // 2. Allow verification to succeed -> secrets written, key recorded, unmanaged key untouched.
    {
        let mut st = server.state.lock().map_err(|_| "lock")?;
        st.fail_turn_verify = false;
    }
    client.apply(&token, &plan).map_err(|e| e.to_string())?;
    let first_managed_uid = {
        let st = server.state.lock().map_err(|_| "lock")?;
        st.workers
            .get("test-signal")
            .and_then(|w| {
                w.bindings.iter().find_map(|b| {
                    if b.get("name").and_then(Value::as_str) == Some(MANAGED_TURN_KEY_UID_BINDING) {
                        b.get("text").and_then(Value::as_str).map(str::to_owned)
                    } else {
                        None
                    }
                })
            })
            .ok_or("missing managed turn uid")?
    };

    // 3. Rotate when a secret is missing AND inject a crash right on DELETE of the old TURN key.
    //    Next run MUST finish deleting the old managed key while preserving the new working pair!
    {
        let mut st = server.state.lock().map_err(|_| "lock")?;
        if let Some(w) = st.workers.get_mut("test-signal") {
            w.secrets.remove("TURN_KEY_API_TOKEN");
        }
        st.fail_once = Some((
            "DELETE".into(),
            format!("/realtime/turn_keys/{first_managed_uid}"),
            500,
            json!({ "success": false, "errors": [{ "code": 5000, "message": "crash before delete" }] }),
        ));
    }
    assert!(client.apply(&token, &plan).is_err());
    {
        let st = server.state.lock().map_err(|_| "lock")?;
        assert!(st.turn_keys.contains_key(&first_managed_uid));
    }
    let recovered = client.apply(&token, &plan).map_err(|e| e.to_string())?;
    let sig_out = recovered.workers.get(2).ok_or("missing signal outcome")?;
    assert!(sig_out.turn_key_preserved);
    assert!(sig_out.old_turn_key_deleted);
    let st = server.state.lock().map_err(|_| "lock")?;
    assert!(!st.turn_keys.contains_key(&first_managed_uid));
    assert!(st.turn_keys.contains_key("unmanaged-turn-uid"));
    Ok(())
}

#[test]
fn unauthorized_401_does_not_trigger_fallback_token() -> Result<(), String> {
    let mut initial = MockState::default();
    initial.subdomain = Some("example-sub".into());
    initial.turn_returns_401 = true;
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
    assert!(
        matches!(err, Err(SetupError::Unauthorized { status: 401, .. })),
        "HTTP 401 must return Unauthorized and never use fallback token, got {err:?}"
    );
    let st = server.state.lock().map_err(|_| "lock")?;
    assert!(st.turn_keys.is_empty(), "fallback token must not create TURN key on 401");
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
    assert!(matches!(plan.validate(), Err(SetupError::PaidPlanRequired { .. })));

    // 10042 (R2 not enabled) -> PaidPlanRequired
    let mut initial = MockState::default();
    initial.subdomain = Some("example-sub".into());
    initial.fail_once = Some((
        "POST".into(),
        "/r2/buckets".into(),
        402,
        json!({ "success": false, "errors": [{ "code": 10042, "message": "Please enable R2 in the Cloudflare dashboard" }] }),
    ));
    let server = MockServer::start(initial)?;
    let api_err = server.client().apply(&Secret::new(TEST_TOKEN), &sample_plan());
    assert!(matches!(api_err, Err(SetupError::PaidPlanRequired { .. })));

    // 10074 (migration error) -> SetupError::Api, NOT PaidPlanRequired
    let mut initial2 = MockState::default();
    initial2.subdomain = Some("example-sub".into());
    initial2.fail_once = Some((
        "PUT".into(),
        "/workers/scripts/test-sync".into(),
        400,
        json!({ "success": false, "errors": [{ "code": 10074, "message": "migration tag already applied" }] }),
    ));
    let server2 = MockServer::start(initial2)?;
    let mig_err = server2
        .client()
        .apply(&Secret::new(TEST_TOKEN), &sample_plan());
    assert!(
        matches!(mig_err, Err(SetupError::Api { code: Some(10074), .. })),
        "10074 must map to Api, not PaidPlanRequired; got {mig_err:?}"
    );
    Ok(())
}

#[test]
fn paginates_d1_and_r2_lists_across_multiple_pages() -> Result<(), String> {
    let mut initial = MockState::default();
    initial.subdomain = Some("example-sub".into());
    initial.page_size = Some(1);
    // Insert decoy D1 and R2 entries that sort ahead of our owned ones so ours sit on page 2+.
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
    let report = client
        .apply(&Secret::new(TEST_TOKEN), &sample_plan())
        .map_err(|e| e.to_string())?;
    let w0 = report.workers.first().ok_or("missing worker 0")?;
    assert_eq!(
        w0.d1_databases.get("DB_0").map(String::as_str),
        Some("zzz-owned-uuid"),
        "must find owned D1 database on page 2 without creating a duplicate"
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
