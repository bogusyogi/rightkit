//! Direct Cloudflare REST API client (`api.cloudflare.com/client/v4`) over `rightkit-http`.
//!
//! No setup relay, no wrangler, and no Node. Secret values are scrubbed from all HTTP errors.

use std::collections::BTreeSet;

use rightkit_http::{Client, ClientConfig, Method, Multipart, Request, Response, Secret};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::SetupError;
use crate::spec::{DurableObjectMigration, WorkerBundle};

pub const DEFAULT_API_BASE_URL: &str = "https://api.cloudflare.com/client/v4";
pub const DEFAULT_TURN_BASE_URL: &str = "https://rtc.live.cloudflare.com/v1/turn/keys";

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
    errors: Option<Vec<CfErrorItem>>,
}

#[derive(Deserialize)]
struct CfErrorItem {
    #[serde(default)]
    code: Option<i64>,
    #[serde(default)]
    message: Option<String>,
}

/// Low-level direct Cloudflare API client.
#[derive(Clone)]
pub struct CloudflareApiClient {
    http: Client,
    api_base_url: String,
    turn_base_url: String,
}

impl CloudflareApiClient {
    /// Construct a production API client pinned to Cloudflare's public HTTPS endpoints.
    pub fn new() -> Self {
        let mut cfg = ClientConfig::default();
        cfg.https_only = true;
        cfg.max_redirects = 0;
        Self {
            http: Client::new(cfg),
            api_base_url: DEFAULT_API_BASE_URL.to_owned(),
            turn_base_url: DEFAULT_TURN_BASE_URL.to_owned(),
        }
    }

    /// Construct an API client with custom base URLs and HTTP client (for mock HTTP tests).
    pub fn with_http_and_urls(
        http: Client,
        api_base_url: impl Into<String>,
        turn_base_url: impl Into<String>,
    ) -> Self {
        Self {
            http,
            api_base_url: api_base_url.into().trim_end_matches('/').to_owned(),
            turn_base_url: turn_base_url.into().trim_end_matches('/').to_owned(),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.api_base_url)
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
        let mut req = Request::new(method, self.url(path))
            .bearer(token.expose())
            .header("Accept", "application/json");
        for secret in extra_redactions {
            if !secret.is_empty() {
                req = req.redact_value(*secret);
            }
        }
        if let Some(payload) = body {
            req = req.json(payload)?;
        }
        let resp = self.http.send_any(&req)?;
        parse_cf_envelope(resp, operation)
    }

    pub fn list_accounts(&self, token: &Secret) -> Result<Vec<CloudflareAccount>, SetupError> {
        let items: Option<Vec<CloudflareAccount>> =
            self.send_json_req(token, Method::Get, "/accounts", None, "list accounts", &[])?;
        Ok(items.unwrap_or_default())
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
        let sub: SubResult = parse_cf_envelope(resp, "get workers.dev subdomain")?;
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
        let raw: RawSettings = parse_cf_envelope(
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
    #[allow(clippy::too_many_arguments)]
    pub fn upload_worker(
        &self,
        token: &Secret,
        account_id: &str,
        worker_name: &str,
        bundle: &WorkerBundle,
        bindings: &[Value],
        tags: &[String],
        migration: Option<&Value>,
        preserve_secrets: bool,
    ) -> Result<(), SetupError> {
        let mut metadata = json!({
            "main_module": bundle.main_module,
            "compatibility_date": bundle.compatibility_date,
            "bindings": bindings,
            "tags": tags,
        });
        if !bundle.compatibility_flags.is_empty() {
            if let Some(obj) = metadata.as_object_mut() {
                obj.insert(
                    "compatibility_flags".to_owned(),
                    json!(bundle.compatibility_flags),
                );
            }
        }
        if preserve_secrets {
            if let Some(obj) = metadata.as_object_mut() {
                obj.insert("keep_bindings".to_owned(), json!(["secret_text"]));
            }
        }
        if let Some(mig) = migration {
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
        for part in &bundle.parts {
            form = form.file_bytes(
                &part.name,
                &part.name,
                &part.content_type,
                part.content.clone(),
            );
        }

        let req = Request::put(self.url(&format!(
            "/accounts/{account_id}/workers/scripts/{worker_name}"
        )))
        .bearer(token.expose())
        .header("Accept", "application/json")
        .multipart(form)?;
        let resp = self.http.send_any(&req)?;
        let _: Value = parse_cf_envelope(resp, &format!("upload Worker \"{worker_name}\""))?;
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
        let _: Value =
            parse_cf_envelope(resp, &format!("patch Worker settings for \"{worker_name}\""))?;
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
        let body: Value = Value::Array(
            crons
                .iter()
                .map(|expr| json!({ "cron": expr }))
                .collect(),
        );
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
        let items: Option<Vec<RawDb>> = self.send_json_req(
            token,
            Method::Get,
            &format!("/accounts/{account_id}/d1/database"),
            None,
            "list D1 databases",
            &[],
        )?;
        Ok(items
            .unwrap_or_default()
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

    pub fn list_r2_buckets(
        &self,
        token: &Secret,
        account_id: &str,
    ) -> Result<Vec<String>, SetupError> {
        let result: Value = self.send_json_req(
            token,
            Method::Get,
            &format!("/accounts/{account_id}/r2/buckets"),
            None,
            "list R2 buckets",
            &[],
        )?;
        let list = if let Some(arr) = result.as_array() {
            arr
        } else if let Some(arr) = result.get("buckets").and_then(Value::as_array) {
            arr
        } else {
            return Ok(Vec::new());
        };
        Ok(list
            .iter()
            .filter_map(|item| item.get("name").and_then(Value::as_str).map(str::to_owned))
            .collect())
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
            #[serde(rename = "apiToken")]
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
        let parsed: Value = serde_json::from_slice(&resp.body).map_err(|_| {
            SetupError::TurnVerificationFailed {
                message: "Cloudflare TURN credential endpoint returned invalid JSON".into(),
            }
        })?;
        let has_servers = parsed
            .get("iceServers")
            .and_then(|v| {
                if let Some(arr) = v.as_array() {
                    Some(!arr.is_empty())
                } else {
                    Some(v.is_object())
                }
            })
            .unwrap_or(false);
        if !has_servers {
            return Err(SetupError::TurnVerificationFailed {
                message: "Cloudflare TURN credential response contained no iceServers".into(),
            });
        }
        Ok(())
    }
}

impl Default for CloudflareApiClient {
    fn default() -> Self {
        Self::new()
    }
}

/// Build the Cloudflare Workers `migrations` metadata JSON for pending Durable Object migrations.
pub(crate) fn encode_pending_do_migrations(
    current_tag: Option<&str>,
    migrations: &[DurableObjectMigration],
) -> Option<Value> {
    if migrations.is_empty() {
        return None;
    }
    let start_idx = match current_tag {
        None => 0,
        Some(tag) => match migrations.iter().position(|m| m.tag == tag) {
            Some(pos) => pos.saturating_add(1),
            None => 0,
        },
    };
    let pending = migrations.get(start_idx..)?;
    let first = pending.first()?;
    let last = pending.last()?;
    if pending.len() == 1 {
        let mut obj = serde_json::Map::new();
        if let Some(old) = current_tag {
            obj.insert("old_tag".to_owned(), json!(old));
        }
        obj.insert("new_tag".to_owned(), json!(first.tag));
        insert_migration_step_fields(&mut obj, first);
        Some(Value::Object(obj))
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
        Some(Value::Object(obj))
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

fn parse_cf_envelope<T: for<'de> Deserialize<'de>>(
    resp: Response,
    operation: &str,
) -> Result<T, SetupError> {
    let status = resp.status;
    let envelope: Option<CfEnvelope<T>> = serde_json::from_slice(&resp.body).ok();
    let ok_http = (200..300).contains(&status);

    if let Some(env) = envelope {
        let cf_success = env.success.unwrap_or(ok_http);
        if ok_http && cf_success {
            if let Some(result) = env.result {
                return Ok(result);
            }
            // Some endpoints return `{"success": true, "result": null}` for DELETE/PUT.
            if let Ok(null_val) = serde_json::from_value(Value::Null) {
                return Ok(null_val);
            }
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
    let paid_signal = status == 402
        || matches!(code, Some(10042 | 10074 | 10085 | 10097))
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

    if status == 401 || status == 403 || matches!(code, Some(9109 | 10000)) {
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
