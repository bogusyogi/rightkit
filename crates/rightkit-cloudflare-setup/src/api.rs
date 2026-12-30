//! Direct Cloudflare REST API client (`api.cloudflare.com/client/v4`) over `rightkit-http`.
//!
//! No setup relay, no wrangler, and no Node. Secret values are scrubbed from all HTTP errors.

use std::collections::BTreeSet;

use crate::http::{Method, Multipart, Request, Response, Secret, Transport};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::SetupError;
use crate::spec::{DurableObjectMigration, WorkerBundle, PENDING_D1_BINDING, PENDING_R2_BINDING};

pub const DEFAULT_API_BASE_URL: &str = "https://api.cloudflare.com/client/v4";
pub const DEFAULT_TURN_BASE_URL: &str = "https://rtc.live.cloudflare.com/v1/turn/keys";

const MAX_LIST_PAGES: u32 = 100;
/// Cloudflare GET /accounts allows per_page in 5..=50.
const ACCOUNTS_PER_PAGE: u32 = 50;
/// Cloudflare GET /d1/database allows per_page in 10..=10000; 100 keeps each reply small.
const D1_PER_PAGE: u32 = 100;
const R2_PER_PAGE: u32 = 100;

/// Cloudflare account returned by `GET /accounts`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudflareAccount {
    pub id: String,
    pub name: String,
}

/// Summary of one deployed Worker script returned by `GET /accounts/{id}/workers/scripts`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerScriptSummary {
    pub id: String,
    pub migration_tag: Option<String>,
}

/// Existing Worker settings returned by `GET /accounts/{id}/workers/scripts/{name}/settings`.
#[derive(Clone, Debug, Default)]
pub struct WorkerSettings {
    pub tags: Vec<String>,
    pub bindings: Vec<Value>,
    pub compatibility_date: Option<String>,
    pub compatibility_flags: Vec<String>,
}

impl WorkerSettings {
    /// Returns true if the Worker script carries `tag` in its `tags` array.
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t == tag)
    }

    /// Look up a `plain_text` binding value by binding name.
    pub fn plain_text_var(&self, name: &str) -> Option<&str> {
        self.bindings.iter().find_map(|b| {
            let is_plain = b.get("type").and_then(Value::as_str) == Some("plain_text");
            let matches_name = b.get("name").and_then(Value::as_str) == Some(name);
            if is_plain && matches_name {
                b.get("text").and_then(Value::as_str)
            } else {
                None
            }
        })
    }

    /// Returns true if this Worker binds the given D1 database UUID.
    pub fn binds_d1(&self, database_uuid: &str) -> bool {
        self.bindings.iter().any(|b| {
            b.get("type").and_then(Value::as_str) == Some("d1")
                && b.get("id").and_then(Value::as_str) == Some(database_uuid)
        })
    }

    /// Returns true if this Worker binds the given R2 bucket name.
    pub fn binds_r2(&self, bucket_name: &str) -> bool {
        self.bindings.iter().any(|b| {
            b.get("type").and_then(Value::as_str) == Some("r2_bucket")
                && b.get("bucket_name").and_then(Value::as_str) == Some(bucket_name)
        })
    }

    /// Returns true if this tagged Worker recorded pending creation intent for `database_name`.
    pub fn has_pending_d1(&self, database_name: &str) -> bool {
        self.plain_text_var(PENDING_D1_BINDING)
            .is_some_and(|raw| raw.split(',').any(|n| n == database_name))
    }

    /// Returns true if this tagged Worker recorded pending creation intent for `bucket_name`.
    pub fn has_pending_r2(&self, bucket_name: &str) -> bool {
        self.plain_text_var(PENDING_R2_BINDING)
            .is_some_and(|raw| raw.split(',').any(|n| n == bucket_name))
    }
}

/// D1 database summary returned by Cloudflare.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct D1DatabaseInfo {
    pub uuid: String,
    pub name: String,
}

/// Realtime TURN key metadata returned by `GET /realtime/turn_keys`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnKeyInfo {
    pub uid: String,
    pub name: String,
}

/// Newly created Realtime TURN key (one-time secret wrapped in [`Secret`]).
pub struct CreatedTurnKey {
    pub uid: String,
    pub api_token: Secret,
}

#[derive(Deserialize)]
struct CfEnvelope<T> {
    #[serde(default)]
    success: Option<bool>,
    result: Option<T>,
    #[serde(default)]
    result_info: Option<CfResultInfo>,
    #[serde(default)]
    errors: Option<Vec<CfErrorItem>>,
}

#[derive(Deserialize, Default)]
struct CfResultInfo {
    #[serde(default)]
    count: Option<usize>,
    #[serde(default)]
    total_count: Option<usize>,
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Deserialize)]
struct CfErrorItem {
    #[serde(default)]
    code: Option<i64>,
    #[serde(default)]
    message: Option<String>,
}

/// Parameters for [`CloudflareApiClient::upload_worker`].
pub struct UploadWorkerRequest<'a> {
    pub account_id: &'a str,
    pub worker_name: &'a str,
    pub bundle: &'a WorkerBundle,
    pub bindings: &'a [Value],
    pub tags: &'a [String],
    pub migration: Option<&'a Value>,
    pub preserve_secrets: bool,
}

/// Low-level direct Cloudflare API client.
#[derive(Clone)]
pub struct CloudflareApiClient {
    http: Transport,
    api_base_url: String,
    turn_base_url: String,
}

impl CloudflareApiClient {
    /// Construct a production API client pinned to Cloudflare's public HTTPS endpoints.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new() -> Self {
        let cfg = rightkit_http::ClientConfig {
            https_only: true,
            max_redirects: 0,
            ..rightkit_http::ClientConfig::default()
        };
        Self::over(Transport::Native(Box::new(rightkit_http::Client::new(cfg))))
    }

    /// Construct an API client with custom base URLs and HTTP client (for mock HTTP tests).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_http_and_urls(
        http: rightkit_http::Client,
        api_base_url: impl Into<String>,
        turn_base_url: impl Into<String>,
    ) -> Self {
        Self {
            http: Transport::Native(Box::new(http)),
            api_base_url: api_base_url.into().trim_end_matches('/').to_owned(),
            turn_base_url: turn_base_url.into().trim_end_matches('/').to_owned(),
        }
    }

    /// The production endpoints over recorded answers (`drive.rs`).
    pub(crate) fn replaying(
        replay: std::sync::Arc<std::sync::Mutex<crate::drive::Replay>>,
    ) -> Self {
        Self::over(Transport::Replay(replay))
    }

    fn over(http: Transport) -> Self {
        Self {
            http,
            api_base_url: DEFAULT_API_BASE_URL.to_owned(),
            turn_base_url: DEFAULT_TURN_BASE_URL.to_owned(),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.api_base_url)
    }

    fn send_json_with_info<T: for<'de> Deserialize<'de>>(
        &self,
        token: &Secret,
        method: Method,
        path: &str,
        body: Option<&Value>,
        operation: &str,
        extra_redactions: &[&str],
    ) -> Result<(T, Option<CfResultInfo>), SetupError> {
        let mut req = Request::new(method, self.url(path))
            .bearer(token.expose())
            .header("Accept", "application/json");
        for secret in extra_redactions {
            if !secret.is_empty() {
                req = req.redact_value(secret);
            }
        }
        if let Some(payload) = body {
            req = req.json(payload)?;
        }
        let resp = self.http.send_any(&req)?;
        parse_cf_envelope_with_info(resp, operation)
    }

    fn send_json_req<T: for<'de> Deserialize<'de>>(
        &self,
        token: &Secret,
        method: Method,
        path: &str,
        body: Option<&Value>,
        operation: &str,
        extra_redactions: &[&str],
    ) -> Result<T, SetupError> {
        let (result, _) =
            self.send_json_with_info(token, method, path, body, operation, extra_redactions)?;
        Ok(result)
    }

    /// List every Cloudflare account accessible to `token`, following all pages (`per_page=50`).
    pub fn list_accounts(&self, token: &Secret) -> Result<Vec<CloudflareAccount>, SetupError> {
        self.collect_paged(token, "/accounts", ACCOUNTS_PER_PAGE, "list accounts")
    }

    pub fn get_workers_subdomain(
        &self,
        token: &Secret,
        account_id: &str,
    ) -> Result<Option<String>, SetupError> {
        let req = Request::get(self.url(&format!("/accounts/{account_id}/workers/subdomain")))
            .bearer(token.expose())
            .header("Accept", "application/json");
        let resp = self.http.send_any(&req)?;
        if resp.status == 404 {
            return Ok(None);
        }
        #[derive(Deserialize)]
        struct SubResult {
            subdomain: Option<String>,
        }
        let (sub, _) = parse_cf_envelope_with_info::<SubResult>(resp, "get workers.dev subdomain")?;
        Ok(sub.subdomain.filter(|s| !s.trim().is_empty()))
    }

    pub fn list_workers(
        &self,
        token: &Secret,
        account_id: &str,
    ) -> Result<Vec<WorkerScriptSummary>, SetupError> {
        #[derive(Deserialize)]
        struct RawScript {
            id: String,
            #[serde(default)]
            migration_tag: Option<String>,
        }
        let raw: Option<Vec<RawScript>> = self.send_json_req(
            token,
            Method::Get,
            &format!("/accounts/{account_id}/workers/scripts"),
            None,
            "list Workers",
            &[],
        )?;
        Ok(raw
            .unwrap_or_default()
            .into_iter()
            .map(|r| WorkerScriptSummary {
                id: r.id,
                migration_tag: r.migration_tag,
            })
            .collect())
    }

    /// Inspect Worker settings (`404` -> `Ok(None)`).
    pub fn get_worker_settings(
        &self,
        token: &Secret,
        account_id: &str,
        worker_name: &str,
    ) -> Result<Option<WorkerSettings>, SetupError> {
        let req = Request::get(self.url(&format!(
            "/accounts/{account_id}/workers/scripts/{worker_name}/settings"
        )))
        .bearer(token.expose())
        .header("Accept", "application/json");
        let resp = self.http.send_any(&req)?;
        if resp.status == 404 {
            return Ok(None);
        }
        #[derive(Deserialize)]
        struct RawSettings {
            #[serde(default)]
            tags: Option<Vec<String>>,
            #[serde(default)]
            bindings: Option<Vec<Value>>,
            #[serde(default)]
            compatibility_date: Option<String>,
            #[serde(default)]
            compatibility_flags: Option<Vec<String>>,
        }
        let (raw, _) = parse_cf_envelope_with_info::<RawSettings>(
            resp,
            &format!("get Worker settings for \"{worker_name}\""),
        )?;
        Ok(Some(WorkerSettings {
            tags: raw.tags.unwrap_or_default(),
            bindings: raw.bindings.unwrap_or_default(),
            compatibility_date: raw.compatibility_date,
            compatibility_flags: raw.compatibility_flags.unwrap_or_default(),
        }))
    }

    /// Upload a prebuilt ESM/Wasm Worker bundle with metadata, bindings, tags, and optional DO migrations.
    pub fn upload_worker(
        &self,
        token: &Secret,
        params: &UploadWorkerRequest<'_>,
    ) -> Result<(), SetupError> {
        let mut metadata = json!({
            "main_module": params.bundle.main_module,
            "compatibility_date": params.bundle.compatibility_date,
            "bindings": params.bindings,
            "tags": params.tags,
        });
        if !params.bundle.compatibility_flags.is_empty() {
            if let Some(obj) = metadata.as_object_mut() {
                obj.insert(
                    "compatibility_flags".to_owned(),
                    json!(params.bundle.compatibility_flags),
                );
            }
        }
        if params.preserve_secrets {
            if let Some(obj) = metadata.as_object_mut() {
                obj.insert("keep_bindings".to_owned(), json!(["secret_text"]));
            }
        }
        if let Some(mig) = params.migration {
            if let Some(obj) = metadata.as_object_mut() {
                obj.insert("migrations".to_owned(), mig.clone());
            }
        }
        let metadata_bytes = serde_json::to_vec(&metadata).map_err(|e| {
            SetupError::InvalidConfig(format!("failed to encode Worker metadata: {e}"))
        })?;

        let mut form = Multipart::new().file_bytes(
            "metadata",
            "metadata.json",
            "application/json",
            metadata_bytes,
        );
        for part in &params.bundle.parts {
            form = form.file_bytes(
                &part.name,
                &part.name,
                &part.content_type,
                part.content.clone(),
            );
        }

        let req = Request::put(self.url(&format!(
            "/accounts/{}/workers/scripts/{}",
            params.account_id, params.worker_name
        )))
        .bearer(token.expose())
        .header("Accept", "application/json")
        .multipart(form)?;
        let resp = self.http.send_any(&req)?;
        let (_, _) = parse_cf_envelope_with_info::<Value>(
            resp,
            &format!("upload Worker \"{}\"", params.worker_name),
        )?;
        Ok(())
    }

    /// Update Worker settings (bindings/tags) without re-uploading code modules.
    pub fn patch_worker_settings(
        &self,
        token: &Secret,
        account_id: &str,
        worker_name: &str,
        bindings: &[Value],
        tags: &[String],
    ) -> Result<(), SetupError> {
        let settings = json!({
            "bindings": bindings,
            "tags": tags,
            "keep_bindings": ["secret_text"],
        });
        let settings_bytes = serde_json::to_vec(&settings).map_err(|e| {
            SetupError::InvalidConfig(format!("failed to encode Worker settings: {e}"))
        })?;
        let form = Multipart::new().file_bytes(
            "settings",
            "settings.json",
            "application/json",
            settings_bytes,
        );
        let req = Request::new(
            Method::Patch,
            self.url(&format!(
                "/accounts/{account_id}/workers/scripts/{worker_name}/settings"
            )),
        )
        .bearer(token.expose())
        .header("Accept", "application/json")
        .multipart(form)?;
        let resp = self.http.send_any(&req)?;
        let (_, _) = parse_cf_envelope_with_info::<Value>(
            resp,
            &format!("patch Worker settings for \"{worker_name}\""),
        )?;
        Ok(())
    }

    pub fn set_worker_subdomain_enabled(
        &self,
        token: &Secret,
        account_id: &str,
        worker_name: &str,
        enabled: bool,
    ) -> Result<(), SetupError> {
        let body = json!({ "enabled": enabled });
        let _: Value = self.send_json_req(
            token,
            Method::Post,
            &format!("/accounts/{account_id}/workers/scripts/{worker_name}/subdomain"),
            Some(&body),
            &format!("enable workers.dev on \"{worker_name}\""),
            &[],
        )?;
        Ok(())
    }

    pub fn list_worker_secrets(
        &self,
        token: &Secret,
        account_id: &str,
        worker_name: &str,
    ) -> Result<BTreeSet<String>, SetupError> {
        #[derive(Deserialize)]
        struct RawSecret {
            name: String,
        }
        let items: Option<Vec<RawSecret>> = self.send_json_req(
            token,
            Method::Get,
            &format!("/accounts/{account_id}/workers/scripts/{worker_name}/secrets"),
            None,
            &format!("list secrets on \"{worker_name}\""),
            &[],
        )?;
        Ok(items
            .unwrap_or_default()
            .into_iter()
            .map(|i| i.name)
            .collect())
    }

    pub fn put_worker_secret(
        &self,
        token: &Secret,
        account_id: &str,
        worker_name: &str,
        secret_name: &str,
        secret_value: &Secret,
    ) -> Result<(), SetupError> {
        let body = json!({
            "name": secret_name,
            "text": secret_value.expose(),
            "type": "secret_text",
        });
        let _: Value = self.send_json_req(
            token,
            Method::Put,
            &format!("/accounts/{account_id}/workers/scripts/{worker_name}/secrets"),
            Some(&body),
            &format!("set secret \"{secret_name}\" on \"{worker_name}\""),
            &[secret_value.expose()],
        )?;
        Ok(())
    }

    pub fn put_worker_schedules(
        &self,
        token: &Secret,
        account_id: &str,
        worker_name: &str,
        crons: &[String],
    ) -> Result<(), SetupError> {
        let body: Value = Value::Array(crons.iter().map(|expr| json!({ "cron": expr })).collect());
        let _: Value = self.send_json_req(
            token,
            Method::Put,
            &format!("/accounts/{account_id}/workers/scripts/{worker_name}/schedules"),
            Some(&body),
            &format!("set cron schedules on \"{worker_name}\""),
            &[],
        )?;
        Ok(())
    }

    pub fn delete_worker(
        &self,
        token: &Secret,
        account_id: &str,
        worker_name: &str,
    ) -> Result<(), SetupError> {
        let _: Value = self.send_json_req(
            token,
            Method::Delete,
            &format!("/accounts/{account_id}/workers/scripts/{worker_name}"),
            None,
            &format!("delete Worker \"{worker_name}\""),
            &[],
        )?;
        Ok(())
    }

    /// List every D1 database in the account, following all pages (`per_page=100`).
    pub fn list_d1_databases(
        &self,
        token: &Secret,
        account_id: &str,
    ) -> Result<Vec<D1DatabaseInfo>, SetupError> {
        #[derive(Deserialize)]
        struct RawDb {
            uuid: String,
            name: String,
        }
        let items: Vec<RawDb> = self.collect_paged(
            token,
            &format!("/accounts/{account_id}/d1/database"),
            D1_PER_PAGE,
            "list D1 databases",
        )?;
        Ok(items
            .into_iter()
            .map(|d| D1DatabaseInfo {
                uuid: d.uuid,
                name: d.name,
            })
            .collect())
    }

    pub fn create_d1_database(
        &self,
        token: &Secret,
        account_id: &str,
        name: &str,
    ) -> Result<D1DatabaseInfo, SetupError> {
        #[derive(Deserialize)]
        struct RawDb {
            uuid: String,
            name: String,
        }
        let body = json!({ "name": name });
        let created: RawDb = self.send_json_req(
            token,
            Method::Post,
            &format!("/accounts/{account_id}/d1/database"),
            Some(&body),
            &format!("create D1 database \"{name}\""),
            &[],
        )?;
        Ok(D1DatabaseInfo {
            uuid: created.uuid,
            name: created.name,
        })
    }

    pub fn query_d1(
        &self,
        token: &Secret,
        account_id: &str,
        database_uuid: &str,
        sql: &str,
        params: &[Value],
    ) -> Result<Vec<Value>, SetupError> {
        let mut body = json!({ "sql": sql });
        if !params.is_empty() {
            if let Some(obj) = body.as_object_mut() {
                obj.insert("params".to_owned(), Value::Array(params.to_vec()));
            }
        }
        self.send_json_req(
            token,
            Method::Post,
            &format!("/accounts/{account_id}/d1/database/{database_uuid}/query"),
            Some(&body),
            "query D1 database",
            &[],
        )
    }

    /// List every R2 bucket in the account, following cursor pagination.
    pub fn list_r2_buckets(
        &self,
        token: &Secret,
        account_id: &str,
    ) -> Result<Vec<String>, SetupError> {
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_LIST_PAGES {
            let path = match &cursor {
                None => format!("/accounts/{account_id}/r2/buckets?per_page={R2_PER_PAGE}"),
                Some(c) => format!(
                    "/accounts/{account_id}/r2/buckets?per_page={R2_PER_PAGE}&cursor={}",
                    encode_component(c)
                ),
            };
            let (result, info): (Value, Option<CfResultInfo>) =
                self.send_json_with_info(token, Method::Get, &path, None, "list R2 buckets", &[])?;
            let list = if let Some(arr) = result.as_array() {
                arr
            } else if let Some(arr) = result.get("buckets").and_then(Value::as_array) {
                arr
            } else {
                break;
            };
            for item in list {
                if let Some(name) = item.get("name").and_then(Value::as_str) {
                    all.push(name.to_owned());
                }
            }
            let next_cursor = info.and_then(|i| i.cursor).filter(|c| !c.trim().is_empty());
            match next_cursor {
                Some(next) if cursor.as_deref() != Some(next.as_str()) => cursor = Some(next),
                _ => break,
            }
        }
        Ok(all)
    }

    pub fn create_r2_bucket(
        &self,
        token: &Secret,
        account_id: &str,
        name: &str,
    ) -> Result<(), SetupError> {
        let body = json!({ "name": name });
        let _: Value = self.send_json_req(
            token,
            Method::Post,
            &format!("/accounts/{account_id}/r2/buckets"),
            Some(&body),
            &format!("create R2 bucket \"{name}\""),
            &[],
        )?;
        Ok(())
    }

    /// List Realtime TURN keys in the account (single request; Cloudflare TURN list is unpaged).
    pub fn list_turn_keys(
        &self,
        token: &Secret,
        account_id: &str,
    ) -> Result<Vec<TurnKeyInfo>, SetupError> {
        #[derive(Deserialize)]
        struct RawTurnKey {
            uid: String,
            name: String,
        }
        let items: Option<Vec<RawTurnKey>> = self.send_json_req(
            token,
            Method::Get,
            &format!("/accounts/{account_id}/realtime/turn_keys"),
            None,
            "list Realtime TURN keys",
            &[],
        )?;
        Ok(items
            .unwrap_or_default()
            .into_iter()
            .map(|k| TurnKeyInfo {
                uid: k.uid,
                name: k.name,
            })
            .collect())
    }

    pub fn create_turn_key(
        &self,
        token: &Secret,
        account_id: &str,
        key_name: &str,
    ) -> Result<CreatedTurnKey, SetupError> {
        #[derive(Deserialize)]
        struct RawCreatedTurn {
            uid: String,
            /// Cloudflare's live `POST /realtime/turn_keys` (HTTP 201) returns `"secret"`;
            /// accept `"apiToken"` as an alias for older schemas/mocks.
            #[serde(rename = "secret", alias = "apiToken")]
            api_token: String,
        }
        let body = json!({ "name": key_name });
        let created: RawCreatedTurn = self.send_json_req(
            token,
            Method::Post,
            &format!("/accounts/{account_id}/realtime/turn_keys"),
            Some(&body),
            &format!("create Realtime TURN key \"{key_name}\""),
            &[],
        )?;
        if created.uid.trim().is_empty() || created.api_token.trim().is_empty() {
            return Err(SetupError::Api {
                operation: format!("create Realtime TURN key \"{key_name}\""),
                status: 200,
                code: None,
                message: "Cloudflare returned an empty TURN key UID or token".into(),
            });
        }
        Ok(CreatedTurnKey {
            uid: created.uid,
            api_token: Secret::new(created.api_token),
        })
    }

    pub fn delete_turn_key(
        &self,
        token: &Secret,
        account_id: &str,
        key_uid: &str,
    ) -> Result<(), SetupError> {
        let _: Value = self.send_json_req(
            token,
            Method::Delete,
            &format!("/accounts/{account_id}/realtime/turn_keys/{key_uid}"),
            None,
            "delete Realtime TURN key",
            &[],
        )?;
        Ok(())
    }

    /// Verify a newly created TURN key can mint short-lived ICE server credentials.
    pub fn verify_turn_key(&self, key_uid: &str, api_token: &Secret) -> Result<(), SetupError> {
        let url = format!(
            "{}/{key_uid}/credentials/generate-ice-servers",
            self.turn_base_url
        );
        let body = json!({ "ttl": 60 });
        let req = Request::post(url)
            .bearer(api_token.expose())
            .redact_value(api_token.expose())
            .header("Accept", "application/json")
            .json(&body)?;
        let resp = self.http.send_any(&req)?;
        if !(200..300).contains(&resp.status) {
            return Err(SetupError::TurnVerificationFailed {
                message: format!(
                    "Cloudflare TURN credential endpoint returned HTTP {}",
                    resp.status
                ),
            });
        }
        let parsed: Value =
            serde_json::from_slice(&resp.body).map_err(|_| SetupError::TurnVerificationFailed {
                message: "Cloudflare TURN credential endpoint returned invalid JSON".into(),
            })?;
        let has_servers = parsed
            .get("iceServers")
            .is_some_and(|v| match v.as_array() {
                Some(arr) => !arr.is_empty(),
                None => v.is_object(),
            });
        if !has_servers {
            return Err(SetupError::TurnVerificationFailed {
                message: "Cloudflare TURN credential response contained no iceServers".into(),
            });
        }
        Ok(())
    }

    fn collect_paged<T: for<'de> Deserialize<'de>>(
        &self,
        token: &Secret,
        base_path: &str,
        per_page: u32,
        operation: &str,
    ) -> Result<Vec<T>, SetupError> {
        let mut all = Vec::new();
        for page in 1..=MAX_LIST_PAGES {
            let sep = if base_path.contains('?') { '&' } else { '?' };
            let path = format!("{base_path}{sep}page={page}&per_page={per_page}");
            let (batch, info): (Option<Vec<T>>, Option<CfResultInfo>) =
                self.send_json_with_info(token, Method::Get, &path, None, operation, &[])?;
            let items = batch.unwrap_or_default();
            let batch_len = items.len();
            all.extend(items);
            let reported_count = info.as_ref().and_then(|i| i.count).unwrap_or(batch_len);
            if batch_len == 0 || reported_count == 0 {
                break;
            }
            if let Some(total_count) = info.as_ref().and_then(|i| i.total_count) {
                if all.len() >= total_count {
                    break;
                }
            } else if batch_len < usize::try_from(per_page).unwrap_or(usize::MAX) {
                break;
            }
        }
        Ok(all)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for CloudflareApiClient {
    fn default() -> Self {
        Self::new()
    }
}

/// Build the Cloudflare Workers `migrations` metadata JSON for pending Durable Object migrations.
///
/// Refuses with [`SetupError::InvalidConfig`] if the deployed Worker carries a `migration_tag`
/// that does not appear in `migrations` (e.g. an older client meeting a newer Worker), rather
/// than replaying migrations from step 0.
pub(crate) fn encode_pending_do_migrations(
    current_tag: Option<&str>,
    migrations: &[DurableObjectMigration],
) -> Result<Option<Value>, SetupError> {
    if migrations.is_empty() {
        return Ok(None);
    }
    let start_idx = match current_tag {
        None => 0,
        Some(tag) => match migrations.iter().position(|m| m.tag == tag) {
            Some(pos) => pos.saturating_add(1),
            None => {
                return Err(SetupError::InvalidConfig(format!(
                    "deployed Worker has unknown Durable Object migration tag \"{tag}\" not present in plan; refusing to replay migrations from step 0"
                )));
            }
        },
    };
    let Some(pending) = migrations.get(start_idx..) else {
        return Ok(None);
    };
    let (Some(first), Some(last)) = (pending.first(), pending.last()) else {
        return Ok(None);
    };
    if pending.len() == 1 {
        let mut obj = serde_json::Map::new();
        if let Some(old) = current_tag {
            obj.insert("old_tag".to_owned(), json!(old));
        }
        obj.insert("new_tag".to_owned(), json!(first.tag));
        insert_migration_step_fields(&mut obj, first);
        Ok(Some(Value::Object(obj)))
    } else {
        let mut obj = serde_json::Map::new();
        if let Some(old) = current_tag {
            obj.insert("old_tag".to_owned(), json!(old));
        }
        obj.insert("new_tag".to_owned(), json!(last.tag));
        let steps: Vec<Value> = pending
            .iter()
            .map(|step| {
                let mut m = serde_json::Map::new();
                insert_migration_step_fields(&mut m, step);
                Value::Object(m)
            })
            .collect();
        obj.insert("steps".to_owned(), Value::Array(steps));
        Ok(Some(Value::Object(obj)))
    }
}

fn insert_migration_step_fields(
    obj: &mut serde_json::Map<String, Value>,
    step: &DurableObjectMigration,
) {
    if !step.new_sqlite_classes.is_empty() {
        obj.insert(
            "new_sqlite_classes".to_owned(),
            json!(step.new_sqlite_classes),
        );
    }
    if !step.new_classes.is_empty() {
        obj.insert("new_classes".to_owned(), json!(step.new_classes));
    }
    if !step.renamed_classes.is_empty() {
        obj.insert("renamed_classes".to_owned(), json!(step.renamed_classes));
    }
    if !step.deleted_classes.is_empty() {
        obj.insert("deleted_classes".to_owned(), json!(step.deleted_classes));
    }
}

fn parse_cf_envelope_with_info<T: for<'de> Deserialize<'de>>(
    resp: Response,
    operation: &str,
) -> Result<(T, Option<CfResultInfo>), SetupError> {
    let status = resp.status;
    let envelope: Option<CfEnvelope<Value>> = serde_json::from_slice(&resp.body).ok();
    let ok_http = (200..300).contains(&status);

    if let Some(env) = envelope {
        let cf_success = env.success.unwrap_or(ok_http);
        if ok_http && cf_success {
            let raw_result = env.result.unwrap_or(Value::Null);
            let typed: T = serde_json::from_value(raw_result).map_err(|_| {
                classify_cf_error(
                    operation,
                    status,
                    None,
                    format!("unexpected Cloudflare result shape (HTTP {status})"),
                )
            })?;
            return Ok((typed, env.result_info));
        }
        let first_err = env.errors.as_deref().and_then(|list| list.first());
        let code = first_err.and_then(|e| e.code);
        let msg = first_err
            .and_then(|e| e.message.clone())
            .unwrap_or_else(|| format!("unexpected Cloudflare API status {status}"));
        return Err(classify_cf_error(operation, status, code, msg));
    }

    Err(classify_cf_error(
        operation,
        status,
        None,
        format!("non-JSON Cloudflare response (HTTP {status})"),
    ))
}

fn classify_cf_error(
    operation: &str,
    status: u16,
    code: Option<i64>,
    message: String,
) -> SetupError {
    let lower = message.to_ascii_lowercase();
    // Paid-plan / activation signals:
    // - HTTP 402 Payment Required (RFC 9110)
    // - Cloudflare R2 API code 10042 ("Please enable R2 through the Cloudflare Dashboard";
    //   requires onboarding/payment method on Cloudflare before bucket creation)
    // - Explicit paid-plan / billing / free-plan-limit text returned by Workers/D1/R2 APIs
    let paid_signal = status == 402
        || code == Some(10042)
        || lower.contains("paid plan")
        || lower.contains("workers paid")
        || lower.contains("upgrade your plan")
        || lower.contains("requires a paid")
        || lower.contains("free plan limit")
        || lower.contains("please enable r2")
        || lower.contains("payment method")
        || lower.contains("billing");
    if paid_signal {
        return SetupError::PaidPlanRequired {
            operation: operation.to_owned(),
            message,
        };
    }

    // Separate expired/invalid sign-in (401) from valid sign-in lacking a scope/permission (403).
    if status == 401 {
        return SetupError::Unauthorized {
            operation: operation.to_owned(),
            status,
            code,
            message,
        };
    }
    if status == 403 || code == Some(9109) {
        return SetupError::MissingPermission {
            operation: operation.to_owned(),
            status,
            code,
            message,
        };
    }

    SetupError::Api {
        operation: operation.to_owned(),
        status,
        code,
        message,
    }
}

/// RFC 3986 unreserved characters stay; everything else is percent-encoded.
fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
