//! Protocol handlers and HTTP router for the Step 1 `rightkit-sync-v2/1` vertical slice:
//! `GET /v2/sync/health`, `POST /v2/sync/log/push`, and `GET /v2/sync/log`.

use std::collections::{BTreeSet, HashMap};

use rightkit_vault_sync::{
    chain_link, DeviceId, Hash, OpKind, OpPage, PushItem, ServerOp, MAX_CIPHERTEXT, ZERO_HASH,
};
use serde::{Deserialize, Serialize};

use crate::auth::{authenticate, Principal, Scope};
use crate::crypto::{DalekVerifier, Ed25519Verifier};
use crate::error::{Result, ServerError, WireErrorBody, WireErrorInner};
use crate::store::{
    encode_stored_op_meta, AppendRowResult, CallerDeviceState, LogHead, LogSnapshot, NewLogRow,
    SyncStore,
};

pub const PROTOCOL_V2: &str = "rightkit-sync-v2/1";
pub const MAX_SEQUENCE: u64 = 9_007_199_254_740_991;
pub const MAX_BATCH: usize = 100;
pub const DEFAULT_MAX_PUSH_OPS: usize = 40;
pub const MAX_LOG_PAGE: usize = 200;
pub const MAX_OP_CIPHERTEXT_BYTES: usize = MAX_CIPHERTEXT;
pub const MAX_PUSH_CIPHERTEXT_BYTES: usize = 2 * 1024 * 1024;
pub const PAGE_BYTE_BUDGET: usize = 4 * 1024 * 1024;
pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
pub const DEFAULT_STORAGE_CAP_BYTES: u64 = 52_428_800;

mod hex_32 {
    use data_encoding::HEXLOWER;
    use serde::Serializer;

    pub fn serialize<S: Serializer>(v: &[u8; 32], s: S) -> core::result::Result<S::Ok, S::Error> {
        s.serialize_str(&HEXLOWER.encode(v))
    }
}

/// Configuration for [`SyncService`].
#[derive(Clone, Debug)]
pub struct ServiceConfig {
    pub jwt_secret: String,
    pub jwt_secret_previous: Option<String>,
    pub allowed_apps: BTreeSet<String>,
    pub max_push_ops: usize,
    pub storage_cap_bytes: u64,
    pub single_owner: bool,
    pub owner_account_id: Option<String>,
}

impl ServiceConfig {
    pub fn new(jwt_secret: impl Into<String>, allowed_apps: BTreeSet<String>) -> Self {
        Self {
            jwt_secret: jwt_secret.into(),
            jwt_secret_previous: None,
            allowed_apps,
            max_push_ops: DEFAULT_MAX_PUSH_OPS,
            storage_cap_bytes: DEFAULT_STORAGE_CAP_BYTES,
            single_owner: false,
            owner_account_id: None,
        }
    }

    /// Build configuration from a key-value lookup (environment secrets and vars).
    /// Fails closed on any unrecognized `DEPLOYMENT_MODE`.
    pub fn from_env_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let jwt_secret = get("SYNC_JWT_SECRET").unwrap_or_default();
        let jwt_secret_previous = get("SYNC_JWT_SECRET_PREVIOUS").filter(|s| !s.is_empty());
        let allowed_apps: BTreeSet<String> = get("ALLOWED_APPS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        let max_push_ops = get("MAX_SAVE_RECORDS")
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(DEFAULT_MAX_PUSH_OPS);
        let storage_cap_bytes = get("ACCOUNT_STORAGE_CAP_BYTES")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_STORAGE_CAP_BYTES);
        let single_owner = match get("DEPLOYMENT_MODE").as_deref().map(str::trim) {
            None | Some("") | Some("multi-tenant") => false,
            Some("single-owner") => true,
            Some(_) => {
                return Err(ServerError::Encoding(
                    "unknown DEPLOYMENT_MODE value".to_owned(),
                ))
            }
        };
        let owner_account_id = get("OWNER_ACCOUNT_ID")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());

        Ok(Self {
            jwt_secret,
            jwt_secret_previous,
            allowed_apps,
            max_push_ops,
            storage_cap_bytes,
            single_owner,
            owner_account_id,
        })
    }

    pub fn effective_max_push_ops(&self) -> usize {
        self.max_push_ops.clamp(1, MAX_BATCH)
    }
}

/// Authenticated and admitted route ready for host-side body reading and execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdmittedRoute {
    Health,
    PushLog { scope: Scope },
    PullLog { scope: Scope },
}

/// Wire body of `GET /v2/sync/health` (exact parity with `packages/sync-worker/src/v2/routes.ts`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ok: bool,
    pub protocol: &'static str,
    pub max_push_ops: usize,
    pub max_op_ciphertext_bytes: usize,
    pub max_push_ciphertext_bytes: usize,
    pub signature_verify: bool,
}

/// One per-op outcome inside `POST /v2/sync/log/push` (exact parity with `v2/log.ts` & `native_authority.rs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LogOutcome {
    Accepted {
        server_seq: u64,
        #[serde(with = "hex_32")]
        link: Hash,
    },
    Duplicate {
        server_seq: u64,
        #[serde(with = "hex_32")]
        link: Hash,
    },
    Rejected {
        permanent: bool,
        code: &'static str,
        message: &'static str,
    },
}

/// Wire body of `POST /v2/sync/log/push`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LogWrite {
    pub outcomes: Vec<LogOutcome>,
    pub head_seq: u64,
    #[serde(with = "hex_32")]
    pub head_link: Hash,
}

enum ParsedPushItem {
    Valid(Box<PushItem>),
    Invalid(&'static str, &'static str),
}

/// Host-agnostic HTTP request passed into [`SyncService::handle_request`].
#[derive(Clone, Debug)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub query: Option<String>,
    pub authorization: Option<String>,
    pub body: Vec<u8>,
    pub now_ms: i64,
}

/// Host-agnostic HTTP response returned by [`SyncService::handle_request`].
#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    fn json<T: Serialize>(status: u16, payload: &T, extra_headers: &[(&str, &str)]) -> Self {
        let mut headers = vec![
            (
                "content-type".to_owned(),
                "application/json; charset=utf-8".to_owned(),
            ),
            ("cache-control".to_owned(), "no-store".to_owned()),
        ];
        for (k, v) in extra_headers {
            headers.push(((*k).to_owned(), (*v).to_owned()));
        }
        let body = serde_json::to_vec(payload).unwrap_or_else(|_| {
            br#"{"error":{"code":"internal","message":"internal error"}}"#.to_vec()
        });
        Self {
            status,
            headers,
            body,
        }
    }

    pub fn from_error(err: &ServerError) -> Self {
        let status = err.status();
        let payload = WireErrorBody {
            error: WireErrorInner {
                code: err.code(),
                message: err.client_message(),
            },
        };
        if status == 401 {
            Self::json(status, &payload, &[("www-authenticate", "Bearer")])
        } else {
            Self::json(status, &payload, &[])
        }
    }
}

/// Portable `rightkit-sync-v2/1` server over any [`SyncStore`] and [`Ed25519Verifier`].
pub struct SyncService<S: SyncStore, V: Ed25519Verifier = DalekVerifier> {
    store: S,
    config: ServiceConfig,
    verifier: V,
}

impl<S: SyncStore> SyncService<S, DalekVerifier> {
    pub fn new(store: S, config: ServiceConfig) -> Self {
        Self {
            store,
            config,
            verifier: DalekVerifier,
        }
    }
}

impl<S: SyncStore, V: Ed25519Verifier> SyncService<S, V> {
    pub fn with_verifier(store: S, config: ServiceConfig, verifier: V) -> Self {
        Self {
            store,
            config,
            verifier,
        }
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    /// `GET /v2/sync/health` payload.
    pub fn health(&self) -> HealthResponse {
        HealthResponse {
            ok: true,
            protocol: PROTOCOL_V2,
            max_push_ops: self.config.effective_max_push_ops(),
            max_op_ciphertext_bytes: MAX_OP_CIPHERTEXT_BYTES,
            max_push_ciphertext_bytes: MAX_PUSH_CIPHERTEXT_BYTES,
            signature_verify: true,
        }
    }

    /// Verify a bearer JWT against this service's configured secrets and allowed apps.
    pub fn authenticate_header(&self, auth_header: Option<&str>, now_ms: i64) -> Result<Principal> {
        let mut secrets: Vec<&str> = Vec::with_capacity(2);
        if !self.config.jwt_secret.is_empty() {
            secrets.push(self.config.jwt_secret.as_str());
        }
        if let Some(prev) = self.config.jwt_secret_previous.as_deref() {
            if !prev.is_empty() {
                secrets.push(prev);
            }
        }
        let now_secs = now_ms.div_euclid(1000);
        let principal = authenticate(auth_header, &secrets, &self.config.allowed_apps, now_secs)?;
        if principal.erase {
            return Err(ServerError::refused(
                403,
                "erase_only",
                "this token only deletes the account",
            ));
        }
        Ok(principal)
    }

    /// `POST /v2/sync/log/push` from already-typed [`PushItem`] entries.
    pub async fn push_log(
        &self,
        scope: &Scope,
        batch: &[PushItem],
        now_ms: i64,
    ) -> Result<LogWrite> {
        let parsed: Vec<ParsedPushItem> = batch
            .iter()
            .cloned()
            .map(Box::new)
            .map(ParsedPushItem::Valid)
            .collect();
        self.push_parsed_batch(scope, &parsed, now_ms).await
    }

    /// `POST /v2/sync/log/push` from raw JSON operation entries, rejecting individual
    /// malformed entries as permanent `invalid_op` outcomes rather than failing the batch.
    pub async fn push_raw_ops(
        &self,
        scope: &Scope,
        raw_ops: &[serde_json::Value],
        now_ms: i64,
    ) -> Result<LogWrite> {
        let max_ops = self.config.effective_max_push_ops();
        if raw_ops.is_empty() || raw_ops.len() > max_ops {
            return Err(ServerError::refused(
                400,
                "bad_batch",
                "ops must be a non-empty array within max_push_ops",
            ));
        }
        let mut parsed = Vec::with_capacity(raw_ops.len());
        for raw in raw_ops {
            match serde_json::from_value::<PushItem>(raw.clone()) {
                Ok(item) => parsed.push(ParsedPushItem::Valid(Box::new(item))),
                Err(_) => parsed.push(ParsedPushItem::Invalid(
                    "invalid_op",
                    "invalid operation envelope",
                )),
            }
        }
        self.push_parsed_batch(scope, &parsed, now_ms).await
    }

    async fn push_parsed_batch(
        &self,
        scope: &Scope,
        parsed: &[ParsedPushItem],
        now_ms: i64,
    ) -> Result<LogWrite> {
        let max_ops = self.config.effective_max_push_ops();
        if parsed.is_empty() || parsed.len() > max_ops {
            return Err(ServerError::refused(
                400,
                "bad_batch",
                "ops must be a non-empty array within max_push_ops",
            ));
        }
        let total_ciphertext = parsed.iter().fold(0usize, |acc, entry| match entry {
            ParsedPushItem::Valid(item) => acc.saturating_add(item.op.ciphertext.len()),
            ParsedPushItem::Invalid(_, _) => acc,
        });
        if total_ciphertext > MAX_PUSH_CIPHERTEXT_BYTES {
            return Err(ServerError::refused(
                413,
                "body_too_large",
                "ciphertext batch exceeds max_push_ciphertext_bytes",
            ));
        }

        let candidate_op_ids: Vec<String> = parsed
            .iter()
            .filter_map(|entry| match entry {
                ParsedPushItem::Valid(item) => Some(item.op.op_id.clone()),
                ParsedPushItem::Invalid(_, _) => None,
            })
            .collect();

        // Single batched snapshot: `v2_log` head + materialized `v2_devices` + existing `op_id`s.
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let mut snapshot = self
            .store
            .load_log_snapshot(scope, &candidate_op_ids)
            .await?;
        let account_floor = snapshot
            .devices
            .values()
            .map(|d| d.ck_seq)
            .max()
            .unwrap_or(0);
        if snapshot.head.seq < account_floor {
            return Err(ServerError::refused(
                409,
                "log_behind_checkpoint",
                "log head is below an acknowledged checkpoint",
            ));
        }

        let mut outcomes = Vec::with_capacity(parsed.len());
        let mut seen_ids: BTreeSet<String> = BTreeSet::new();

        for entry in parsed {
            let outcome = match entry {
                ParsedPushItem::Valid(item) => {
                    self.push_one(scope, &mut snapshot, &mut seen_ids, item, now_ms)
                        .await?
                }
                ParsedPushItem::Invalid(code, message) => rejected(true, code, message),
            };
            outcomes.push(outcome);
        }

        Ok(LogWrite {
            outcomes,
            head_seq: snapshot.head.seq,
            head_link: snapshot.head.link,
        })
    }

    async fn push_one(
        &self,
        scope: &Scope,
        snapshot: &mut LogSnapshot,
        seen_ids: &mut BTreeSet<String>,
        item: &PushItem,
        now_ms: i64,
    ) -> Result<LogOutcome> {
        let op = &item.op;
        if op.kind == OpKind::Put
            && (op.ciphertext.is_empty() || op.ciphertext.len() > MAX_OP_CIPHERTEXT_BYTES)
        {
            return Ok(rejected(
                true,
                "op_too_large",
                "ciphertext exceeds operation size limit",
            ));
        }
        if op.counter > MAX_SEQUENCE
            || op.roster_seq > MAX_SEQUENCE
            || op.key_epoch > MAX_SEQUENCE
            || op.check_shape().is_err()
        {
            return Ok(rejected(true, "invalid_op", "invalid operation envelope"));
        }
        if op.compute_id() != op.op_id {
            return Ok(rejected(
                true,
                "op_id_mismatch",
                "op_id is not the hash of the signed bytes",
            ));
        }
        if seen_ids.contains(&op.op_id) {
            return Ok(rejected(true, "invalid_op", "op repeated within one push"));
        }
        if let Some(&(server_seq, link)) = snapshot.existing_ops.get(&op.op_id) {
            return Ok(LogOutcome::Duplicate { server_seq, link });
        }
        seen_ids.insert(op.op_id.clone());

        if op.account != scope.account() {
            return Ok(rejected(
                true,
                "account_mismatch",
                "op is for another account",
            ));
        }
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let Some(device) = snapshot.devices.get(&op.device) else {
            return Ok(rejected(
                false,
                "device_unknown",
                "device is not in the roster",
            ));
        };
        if device.revoked {
            return Ok(rejected(true, "device_revoked", "device was revoked"));
        }
        let Ok(sig_bytes): core::result::Result<[u8; 64], _> = op.signature.as_slice().try_into()
        else {
            return Ok(rejected(true, "bad_signature", "signature does not verify"));
        };
        let verified = self
            .verifier
            .verify_strict(&device.sign_key, &op.signing_bytes(), &sig_bytes)
            .await?;
        if !verified {
            return Ok(rejected(true, "bad_signature", "signature does not verify"));
        }
        if item.seq == 0 || item.seq > MAX_SEQUENCE {
            return Ok(rejected(true, "invalid_op", "seq is out of range"));
        }
        if item.seq != snapshot.head.seq.saturating_add(1) || item.prev_link != snapshot.head.link {
            return Ok(rejected(
                false,
                "chain_mismatch",
                "pull, then push with seq and prev from the head",
            ));
        }

        let size_bytes = u64::try_from(op.ciphertext.len()).map_err(|_| ServerError::Corrupt)?;
        let used = snapshot
            .head
            .bytes_cum
            .checked_add(size_bytes)
            .ok_or(ServerError::Corrupt)?;
        if self.config.storage_cap_bytes > 0
            && size_bytes > 0
            && used > self.config.storage_cap_bytes
        {
            return Ok(rejected(
                false,
                "quota_exceeded",
                "account storage cap reached",
            ));
        }

        let link = chain_link(&snapshot.head.link, item.seq, &op.envelope_hash());
        let new_row = NewLogRow {
            seq: item.seq,
            op_id: op.op_id.clone(),
            link,
            prev_link: snapshot.head.link,
            device: op.device.clone(),
            size_bytes,
            bytes_cum: used,
            op_meta_json: encode_stored_op_meta(op)?,
            ciphertext: op.ciphertext.clone(),
            created_at: now_ms,
        };

        match self.store.append_log_row(scope, &new_row).await? {
            AppendRowResult::Accepted => {
                snapshot.head = LogHead {
                    seq: item.seq,
                    link,
                    bytes_cum: used,
                };
                snapshot
                    .existing_ops
                    .insert(op.op_id.clone(), (item.seq, link));
                Ok(LogOutcome::Accepted {
                    server_seq: item.seq,
                    link,
                })
            }
            AppendRowResult::Duplicate { server_seq, link } => {
                snapshot.head = self.store.load_log_head(scope).await?;
                snapshot
                    .existing_ops
                    .insert(op.op_id.clone(), (server_seq, link));
                Ok(LogOutcome::Duplicate { server_seq, link })
            }
            AppendRowResult::DeviceRevoked => {
                Ok(rejected(true, "device_revoked", "device was revoked"))
            }
            AppendRowResult::ChainMismatch { head: fresh } => {
                snapshot.head = fresh;
                Ok(rejected(
                    false,
                    "chain_mismatch",
                    "pull, then push with seq and prev from the head",
                ))
            }
        }
    }

    /// `GET /v2/sync/log?after=&limit=&device=`.
    pub async fn pull_log(
        &self,
        scope: &Scope,
        after: u64,
        limit: usize,
        device: Option<&DeviceId>,
    ) -> Result<OpPage> {
        if after > MAX_SEQUENCE {
            return Err(ServerError::refused(
                400,
                "bad_cursor",
                "after must be a non-negative integer",
            ));
        }
        if limit == 0 {
            return Err(ServerError::refused(
                400,
                "bad_limit",
                "limit must be a positive integer",
            ));
        }
        let capped_limit = limit.min(MAX_LOG_PAGE);

        // Single batched snapshot: `v2_log` head + materialized `v2_devices` keys/floors.
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let snapshot = self.store.load_log_snapshot(scope, &[]).await?;
        let head = snapshot.head;
        let account_floor = snapshot
            .devices
            .values()
            .map(|d| d.ck_seq)
            .max()
            .unwrap_or(0);
        if head.seq < account_floor {
            return Err(ServerError::refused(
                409,
                "log_behind_checkpoint",
                "log head is below an acknowledged checkpoint",
            ));
        }

        if let Some(dev) = device {
            if snapshot.devices.get(dev).is_some_and(|rec| rec.revoked) {
                return Err(ServerError::refused(
                    409,
                    "device_revoked",
                    "device was revoked",
                ));
            }
        }

        if after > head.seq {
            return Err(ServerError::refused(
                409,
                "cursor_ahead",
                "cursor is beyond the log head",
            ));
        }

        let prev_link = if after == 0 {
            ZERO_HASH
        } else {
            self.store
                .load_link_at(scope, after)
                .await?
                .ok_or(ServerError::Corrupt)?
        };

        let rows = self
            .store
            .read_log_page(scope, after, capped_limit.saturating_add(1))
            .await?;

        let mut more = rows.len() > capped_limit;
        let mut ops: Vec<ServerOp> = Vec::with_capacity(rows.len().min(capped_limit));
        let mut wire_bytes = 0usize;

        for row in rows.into_iter().take(capped_limit) {
            let expected_seq = ops.last().map_or(after.saturating_add(1), |last| {
                last.server_seq.saturating_add(1)
            });
            if row.seq != expected_seq || row.op.account != scope.account() {
                return Err(ServerError::Corrupt);
            }
            let hex_len = row.op.ciphertext.len().saturating_mul(2);
            if !ops.is_empty() && wire_bytes.saturating_add(hex_len) > PAGE_BYTE_BUDGET {
                more = true;
                break;
            }
            wire_bytes = wire_bytes.saturating_add(hex_len);
            ops.push(ServerOp {
                server_seq: row.seq,
                op: row.op,
            });
        }

        let last_seq = ops.last().map_or(after, |o| o.server_seq);
        if ops.is_empty() && last_seq < head.seq {
            return Err(ServerError::Corrupt);
        }

        let floor = device
            .and_then(|d| snapshot.devices.get(d).map(|rec| rec.ck_seq))
            .unwrap_or(0);

        Ok(OpPage {
            ops,
            head_seq: head.seq,
            head_link: head.link,
            prev_link,
            more,
            floor,
            account_floor,
        })
    }

    async fn admit_principal(&self, principal: &Principal, scope: &Scope) -> Result<()> {
        if self.config.single_owner {
            if let Some(expected_owner) = self.config.owner_account_id.as_deref() {
                if scope.account() != expected_owner {
                    return Err(ServerError::refused(
                        403,
                        "owner_mismatch",
                        "account is not the owner of this deployment",
                    ));
                }
            }
        }

        // Single batched admission read (`erased_accounts`, `v2_devices`, optional `v2_deployment_owner`).
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let snap = self
            .store
            .load_admission_snapshot(scope, principal.device.as_ref(), self.config.single_owner)
            .await?;

        if self.config.single_owner {
            let Some((owner_app, owner_account)) = snap.owner else {
                return Err(ServerError::refused(
                    403,
                    "deployment_unclaimed",
                    "this single-owner deployment must be claimed before use",
                ));
            };
            if owner_app != scope.app() || owner_account != scope.account() {
                return Err(ServerError::refused(
                    403,
                    "owner_mismatch",
                    "account is not the owner of this deployment",
                ));
            }
        }

        if let Some(erased_at) = snap.erased_at {
            if erased_at >= principal.iat.saturating_mul(1000) {
                return Err(ServerError::refused(
                    401,
                    "token_revoked",
                    "account was erased; sign in again",
                ));
            }
        }

        match snap.caller_device_state {
            Some(CallerDeviceState::Active) => Ok(()),
            Some(CallerDeviceState::RevokedOrUnknown) => Err(ServerError::refused(
                401,
                "device_revoked",
                "this device is not on the account",
            )),
            None => {
                if snap.has_any_device {
                    return Err(ServerError::refused(
                        401,
                        "device_token_needed",
                        "sign in with the device key",
                    ));
                }
                Ok(())
            }
        }
    }

    /// Match route + method and run authentication and admission BEFORE reading any request body.
    pub async fn admit_route(
        &self,
        method: &str,
        path: &str,
        authorization: Option<&str>,
        now_ms: i64,
    ) -> Result<AdmittedRoute> {
        let trimmed = path.trim_end_matches('/');
        match trimmed {
            "/v2/sync/health" => {
                if method != "GET" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use GET"));
                }
                Ok(AdmittedRoute::Health)
            }
            "/v2/sync/log/push" => {
                if method != "POST" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                }
                let principal = self.authenticate_header(authorization, now_ms)?;
                let scope = principal.scope()?;
                self.admit_principal(&principal, &scope).await?;
                Ok(AdmittedRoute::PushLog { scope })
            }
            "/v2/sync/log" => {
                if method != "GET" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use GET"));
                }
                let principal = self.authenticate_header(authorization, now_ms)?;
                let scope = principal.scope()?;
                self.admit_principal(&principal, &scope).await?;
                Ok(AdmittedRoute::PullLog { scope })
            }
            _ => Err(ServerError::refused(404, "not_found", "unknown route")),
        }
    }

    /// Execute an already-admitted route against the bounded request body and query string.
    pub async fn execute_route(
        &self,
        admitted: AdmittedRoute,
        query: Option<&str>,
        body: &[u8],
        now_ms: i64,
    ) -> Result<HttpResponse> {
        match admitted {
            AdmittedRoute::Health => Ok(HttpResponse::json(200, &self.health(), &[])),
            AdmittedRoute::PushLog { scope } => {
                if body.len() > MAX_BODY_BYTES {
                    return Err(ServerError::refused(
                        413,
                        "body_too_large",
                        "request body too large",
                    ));
                }
                let raw_body: serde_json::Value = serde_json::from_slice(body).map_err(|_| {
                    ServerError::refused(400, "bad_json", "request body is not valid JSON")
                })?;
                let Some(ops) = raw_body
                    .as_object()
                    .and_then(|obj| obj.get("ops"))
                    .and_then(serde_json::Value::as_array)
                else {
                    return Err(ServerError::refused(
                        400,
                        "bad_batch",
                        "body must be {\"ops\": [...]}",
                    ));
                };
                let write = self.push_raw_ops(&scope, ops, now_ms).await?;
                Ok(HttpResponse::json(200, &write, &[]))
            }
            AdmittedRoute::PullLog { scope } => {
                let params = parse_query(query)?;
                let after = parse_after(params.get("after").map(String::as_str))?;
                let limit = parse_limit(params.get("limit").map(String::as_str))?;
                let device = parse_device(params.get("device").map(String::as_str))?;
                let page = self.pull_log(&scope, after, limit, device.as_ref()).await?;
                Ok(HttpResponse::json(200, &page, &[]))
            }
        }
    }

    /// Pure HTTP router for Step 1 (`GET /v2/sync/health`, `POST /v2/sync/log/push`, `GET /v2/sync/log`).
    pub async fn handle_request(&self, req: HttpRequest) -> HttpResponse {
        match self.route(req).await {
            Ok(resp) => resp,
            Err(err) => HttpResponse::from_error(&err),
        }
    }

    async fn route(&self, req: HttpRequest) -> Result<HttpResponse> {
        let admitted = self
            .admit_route(
                &req.method,
                &req.path,
                req.authorization.as_deref(),
                req.now_ms,
            )
            .await?;
        self.execute_route(admitted, req.query.as_deref(), &req.body, req.now_ms)
            .await
    }
}

const fn rejected(permanent: bool, code: &'static str, message: &'static str) -> LogOutcome {
    LogOutcome::Rejected {
        permanent,
        code,
        message,
    }
}

fn decode_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(raw: &str) -> Result<String> {
    let mut out = Vec::with_capacity(raw.len());
    let mut iter = raw.bytes();
    while let Some(b) = iter.next() {
        match b {
            b'+' => out.push(b' '),
            b'%' => {
                let Some(hi_b) = iter.next() else {
                    return Err(ServerError::refused(
                        400,
                        "bad_query",
                        "invalid percent-encoding in query string",
                    ));
                };
                let Some(lo_b) = iter.next() else {
                    return Err(ServerError::refused(
                        400,
                        "bad_query",
                        "invalid percent-encoding in query string",
                    ));
                };
                let (Some(hi), Some(lo)) = (decode_hex_nibble(hi_b), decode_hex_nibble(lo_b))
                else {
                    return Err(ServerError::refused(
                        400,
                        "bad_query",
                        "invalid percent-encoding in query string",
                    ));
                };
                out.push((hi << 4) | lo);
            }
            other => out.push(other),
        }
    }
    String::from_utf8(out)
        .map_err(|_| ServerError::refused(400, "bad_query", "invalid UTF-8 in query string"))
}

fn parse_query(raw: Option<&str>) -> Result<HashMap<String, String>> {
    let mut map = HashMap::new();
    let Some(q) = raw else {
        return Ok(map);
    };
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        map.insert(percent_decode(k)?, percent_decode(v)?);
    }
    Ok(map)
}

fn parse_after(raw: Option<&str>) -> Result<u64> {
    let Some(val) = raw else {
        return Ok(0);
    };
    if val.is_empty() {
        return Ok(0);
    }
    if val.len() > 15 || !val.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ServerError::refused(
            400,
            "bad_cursor",
            "after must be a non-negative integer",
        ));
    }
    let n = val.parse::<u64>().map_err(|_| {
        ServerError::refused(400, "bad_cursor", "after must be a non-negative integer")
    })?;
    if n > MAX_SEQUENCE {
        return Err(ServerError::refused(
            400,
            "bad_cursor",
            "after must be a non-negative integer",
        ));
    }
    Ok(n)
}

fn parse_limit(raw: Option<&str>) -> Result<usize> {
    let Some(val) = raw else {
        return Ok(MAX_LOG_PAGE);
    };
    let n = val
        .parse::<usize>()
        .map_err(|_| ServerError::refused(400, "bad_limit", "limit must be a positive integer"))?;
    if n == 0 {
        return Err(ServerError::refused(
            400,
            "bad_limit",
            "limit must be a positive integer",
        ));
    }
    Ok(n.min(MAX_LOG_PAGE))
}

fn parse_device(raw: Option<&str>) -> Result<Option<DeviceId>> {
    let Some(val) = raw else {
        return Ok(None);
    };
    let id = DeviceId::parse(val).map_err(|_| {
        ServerError::refused(
            400,
            "bad_device",
            "device must be 32 lower-case hex characters",
        )
    })?;
    Ok(Some(id))
}

#[cfg(test)]
pub(crate) fn block_on<F: core::future::Future>(fut: F) -> F::Output {
    use std::task::{Context, Poll, Waker};

    let mut cx = Context::from_waker(Waker::noop());
    let mut fut = core::pin::pin!(fut);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => core::hint::spin_loop(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::mint_test_jwt;
    use crate::store::{DeviceRecord, MemorySyncStore};
    use async_trait::async_trait;
    use rightkit_vault_sync::{DeviceKeys, OpDraft, PairingProof, RosterEntry, SignedOp};

    const SECRET: &str = "test-sync-jwt-secret-0123456789abcdef";
    const NOW_MS: i64 = 1_700_000_000_000;
    const NOW_S: i64 = 1_700_000_000;

    fn test_service(store: MemorySyncStore, cap_bytes: u64) -> SyncService<MemorySyncStore> {
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.max_push_ops = 35;
        cfg.storage_cap_bytes = cap_bytes;
        SyncService::new(store, cfg)
    }

    fn bearer(account: &str, app: &str, dev: Option<&DeviceId>) -> Result<String> {
        let mut claims = serde_json::json!({
            "sub": account,
            "app": app,
            "aud": "rightkit-sync",
            "scp": "sync",
            "iat": NOW_S,
            "exp": NOW_S + 3600,
        });
        if let Some(d) = dev {
            if let Some(obj) = claims.as_object_mut() {
                obj.insert("dev".to_owned(), serde_json::json!(d.as_str()));
            }
        }
        Ok(format!("Bearer {}", mint_test_jwt(SECRET, &claims)?))
    }

    fn make_op(
        keys: &DeviceKeys,
        account: &str,
        counter: u64,
        item: &str,
        body: &[u8],
    ) -> core::result::Result<SignedOp, Box<dyn std::error::Error>> {
        let op = SignedOp::create(
            keys,
            OpDraft {
                account,
                counter,
                collection: "vault",
                item,
                parents: Vec::new(),
                kind: OpKind::Put,
                key_epoch: 1,
                roster_seq: 1,
                ciphertext: body.to_vec(),
            },
        )?;
        Ok(op)
    }

    #[test]
    fn health_route_matches_ts_worker_shape() -> core::result::Result<(), Box<dyn std::error::Error>>
    {
        let svc = test_service(MemorySyncStore::new(), DEFAULT_STORAGE_CAP_BYTES);
        let resp = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/health".to_owned(),
            query: None,
            authorization: None,
            body: Vec::new(),
            now_ms: NOW_MS,
        }));
        assert_eq!(resp.status, 200);
        let json: serde_json::Value = serde_json::from_slice(&resp.body)?;
        assert_eq!(
            json,
            serde_json::json!({
                "ok": true,
                "protocol": "rightkit-sync-v2/1",
                "max_push_ops": 35,
                "max_op_ciphertext_bytes": 524_288,
                "max_push_ciphertext_bytes": 2_097_152,
                "signature_verify": true,
            })
        );

        let bad_method = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/health".to_owned(),
            query: None,
            authorization: None,
            body: Vec::new(),
            now_ms: NOW_MS,
        }));
        assert_eq!(bad_method.status, 405);
        Ok(())
    }

    #[test]
    fn jwt_auth_validates_signature_expiry_audience_and_app(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let svc = test_service(MemorySyncStore::new(), DEFAULT_STORAGE_CAP_BYTES);
        let ok = svc.authenticate_header(Some(&bearer("alice", "ward", None)?), NOW_MS)?;
        assert_eq!(ok.account, "alice");
        assert_eq!(ok.app, "ward");

        // Missing token -> 401 missing_token.
        let missing = svc.authenticate_header(None, NOW_MS);
        assert!(matches!(
            missing,
            Err(ServerError::Refused {
                status: 401,
                code: "missing_token",
                ..
            })
        ));

        // Disallowed app -> 403 app_not_allowed.
        let wrong_app = svc.authenticate_header(Some(&bearer("alice", "other", None)?), NOW_MS);
        assert!(matches!(
            wrong_app,
            Err(ServerError::Refused {
                status: 403,
                code: "app_not_allowed",
                ..
            })
        ));

        // Expired token -> 401 session_expired.
        let expired =
            svc.authenticate_header(Some(&bearer("alice", "ward", None)?), NOW_MS + 4_000_000);
        assert!(matches!(
            expired,
            Err(ServerError::Refused {
                status: 401,
                code: "session_expired",
                ..
            })
        ));

        // Wrong secret -> 401 invalid_token.
        let forged = format!(
            "Bearer {}",
            mint_test_jwt(
                "wrong-secret-0123456789abcdef012345",
                &serde_json::json!({
                    "sub": "alice", "app": "ward", "aud": "rightkit-sync",
                    "scp": "sync", "iat": NOW_S, "exp": NOW_S + 3600
                }),
            )?
        );
        let bad = svc.authenticate_header(Some(&forged), NOW_MS);
        assert!(matches!(
            bad,
            Err(ServerError::Refused {
                status: 401,
                code: "invalid_token",
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn push_pull_duplicate_chain_mismatch_bad_sig_quota_and_revocation(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        store.seed_roster_entry(&scope, root.clone())?;

        // Small quota (50 bytes) to test quota_exceeded.
        let svc = test_service(store, 50);
        let auth = bearer("alice", "ward", Some(d1.id()))?;

        // 1. Push valid op1 at seq 1 -> accepted.
        let op1 = make_op(&d1, "alice", 1, "item-1", b"sealed-ciphertext-1")?;
        let push_body = serde_json::to_vec(&serde_json::json!({
            "ops": [{ "seq": 1, "prev": data_encoding::HEXLOWER.encode(&ZERO_HASH), "op": op1 }]
        }))?;
        let res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(auth.clone()),
            body: push_body,
            now_ms: NOW_MS,
        }));
        assert_eq!(res.status, 200);
        let val: serde_json::Value = serde_json::from_slice(&res.body)?;
        let link1 = chain_link(&ZERO_HASH, 1, &op1.envelope_hash());
        let link1_hex = data_encoding::HEXLOWER.encode(&link1);
        assert_eq!(val.get("head_seq"), Some(&serde_json::json!(1)));
        assert_eq!(val.get("head_link"), Some(&serde_json::json!(link1_hex)));
        assert_eq!(
            val.pointer("/outcomes/0/status"),
            Some(&serde_json::json!("accepted"))
        );
        assert_eq!(
            val.pointer("/outcomes/0/server_seq"),
            Some(&serde_json::json!(1))
        );

        // 2. Duplicate op1 at stale seq/prev -> duplicate with original seq & link.
        let dup = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 99,
                prev_link: [7u8; 32],
                op: op1.clone(),
            }],
            NOW_MS,
        ))?;
        assert_eq!(
            dup.outcomes.first(),
            Some(&LogOutcome::Duplicate {
                server_seq: 1,
                link: link1,
            })
        );

        // 3. Wrong prev / seq -> chain_mismatch.
        let op2 = make_op(&d1, "alice", 2, "item-2", b"sealed-2")?;
        let mismatch = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 2,
                prev_link: ZERO_HASH,
                op: op2.clone(),
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            mismatch.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: false,
                code: "chain_mismatch",
                ..
            })
        ));

        // 4. Forged signature -> bad_signature (permanent).
        let mut forged_op = make_op(&d1, "alice", 2, "item-2", b"forged")?;
        if let Some(first) = forged_op.signature.first_mut() {
            *first ^= 0xff;
        }
        forged_op.op_id = forged_op.compute_id();
        let bad_sig = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 2,
                prev_link: link1,
                op: forged_op,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            bad_sig.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: true,
                code: "bad_signature",
                ..
            })
        ));

        // 5. Unknown device -> device_unknown (retryable).
        let unknown_op = make_op(&d2, "alice", 1, "item-u", b"abc")?;
        let unk = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 2,
                prev_link: link1,
                op: unknown_op,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            unk.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: false,
                code: "device_unknown",
                ..
            })
        ));

        // 6. Quota exceeded -> quota_exceeded (retryable).
        let big_op = make_op(&d1, "alice", 2, "item-big", &[9u8; 40])?;
        let over = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 2,
                prev_link: link1,
                op: big_op,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            over.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: false,
                code: "quota_exceeded",
                ..
            })
        ));

        // 7. Valid op2 fits quota -> accepted; pull paged with limit=1 and check floors.
        let ok2 = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 2,
                prev_link: link1,
                op: op2.clone(),
            }],
            NOW_MS,
        ))?;
        assert_eq!(ok2.head_seq, 2);
        svc.store().seed_floor(&scope, d1.id().clone(), 1)?;

        let pull1 = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: Some(format!("after=0&limit=1&device={}", d1.id().as_str())),
            authorization: Some(auth.clone()),
            body: Vec::new(),
            now_ms: NOW_MS,
        }));
        assert_eq!(pull1.status, 200);
        let page1: OpPage = serde_json::from_slice(&pull1.body)?;
        assert_eq!(page1.ops.len(), 1);
        assert_eq!(page1.head_seq, 2);
        assert!(page1.more);
        assert_eq!(page1.floor, 1);
        assert_eq!(page1.account_floor, 1);

        let pull_ahead = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: Some("after=3".to_owned()),
            authorization: Some(auth),
            body: Vec::new(),
            now_ms: NOW_MS,
        }));
        assert_eq!(pull_ahead.status, 409);

        // 8. Enrol & revoke d2 -> d2 pull gets 409 device_revoked, d2 push gets permanent device_revoked.
        let mut enroll_d2 = RosterEntry {
            account: "alice".to_owned(),
            seq: 2,
            prev_hash: root.hash(),
            action: rightkit_vault_sync::Action::Enroll,
            device: d2.id().clone(),
            sign_key: d2.sign_public(),
            enc_key: d2.enc_public(),
            signer: d1.id().clone(),
            log_seq: 2,
            log_link: ok2.head_link,
            pairing: Some(PairingProof {
                nonce_new: [1u8; 16],
                nonce_approver: [2u8; 16],
            }),
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        enroll_d2.sign(&d1);
        enroll_d2.countersign(&d2);
        svc.store().seed_roster_entry(&scope, enroll_d2.clone())?;

        let mut revoke_d2 = RosterEntry {
            account: "alice".to_owned(),
            seq: 3,
            prev_hash: enroll_d2.hash(),
            action: rightkit_vault_sync::Action::Revoke,
            device: d2.id().clone(),
            sign_key: d2.sign_public(),
            enc_key: d2.enc_public(),
            signer: d1.id().clone(),
            log_seq: 2,
            log_link: ok2.head_link,
            pairing: None,
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        revoke_d2.sign(&d1);
        svc.store().seed_roster_entry(&scope, revoke_d2)?;

        let rev_pull = block_on(svc.pull_log(&scope, 0, 10, Some(d2.id())));
        assert!(matches!(
            rev_pull,
            Err(ServerError::Refused {
                status: 409,
                code: "device_revoked",
                ..
            })
        ));
        let rev_op = make_op(&d2, "alice", 1, "item-rev", b"r")?;
        let rev_push = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 3,
                prev_link: ok2.head_link,
                op: rev_op,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            rev_push.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: true,
                code: "device_revoked",
                ..
            })
        ));

        // 9. Rollback guard: truncate log below floor -> 409 log_behind_checkpoint.
        svc.store().truncate_log(&scope, 0)?;
        let rolled = block_on(svc.pull_log(&scope, 0, 10, None));
        assert!(matches!(
            rolled,
            Err(ServerError::Refused {
                status: 409,
                code: "log_behind_checkpoint",
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn deviceless_token_refused_once_account_has_device(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
        let deviceless = bearer("alice", "ward", None)?;

        // Fresh account with 0 devices: device-less token is admitted.
        let before = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(deviceless.clone()),
            body: Vec::new(),
            now_ms: NOW_MS,
        }));
        assert_eq!(before.status, 200);

        // Once a device is registered, device-less token is refused with 401 device_token_needed.
        let d1 = DeviceKeys::generate()?;
        svc.store()
            .seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let after = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(deviceless),
            body: Vec::new(),
            now_ms: NOW_MS,
        }));
        assert_eq!(after.status, 401);
        let err: serde_json::Value = serde_json::from_slice(&after.body)?;
        assert_eq!(
            err.pointer("/error/code"),
            Some(&serde_json::json!("device_token_needed"))
        );

        // Device-scoped token for active device succeeds.
        let with_dev = bearer("alice", "ward", Some(d1.id()))?;
        let ok = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(with_dev),
            body: Vec::new(),
            now_ms: NOW_MS,
        }));
        assert_eq!(ok.status, 200);
        Ok(())
    }

    #[test]
    fn erased_account_refuses_tokens_issued_at_or_before_erase(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        store.seed_erased_at(&scope, NOW_S * 1000)?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

        // Token with iat * 1000 == erased_at -> 401 token_revoked.
        let old_tok = bearer("alice", "ward", None)?;
        let refused = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(old_tok),
            body: Vec::new(),
            now_ms: NOW_MS,
        }));
        assert_eq!(refused.status, 401);
        let err: serde_json::Value = serde_json::from_slice(&refused.body)?;
        assert_eq!(
            err.pointer("/error/code"),
            Some(&serde_json::json!("token_revoked"))
        );

        // Token issued strictly after erased_at -> 200.
        let fresh_tok = format!(
            "Bearer {}",
            mint_test_jwt(
                SECRET,
                &serde_json::json!({
                    "sub": "alice",
                    "app": "ward",
                    "aud": "rightkit-sync",
                    "scp": "sync",
                    "iat": NOW_S + 1,
                    "exp": NOW_S + 3600,
                }),
            )?
        );
        let ok = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(fresh_tok),
            body: Vec::new(),
            now_ms: NOW_MS + 1_000,
        }));
        assert_eq!(ok.status, 200);
        Ok(())
    }

    #[test]
    fn single_owner_enforces_unclaimed_and_owner_mismatch(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        apps.insert("other".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.single_owner = true;
        let svc = SyncService::new(store, cfg);

        let alice_tok = bearer("alice", "ward", None)?;
        let bob_tok = bearer("bob", "ward", None)?;
        let wrong_app_tok = bearer("alice", "other", None)?;

        // Unclaimed single-owner deployment -> 403 deployment_unclaimed.
        let unclaimed = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(alice_tok.clone()),
            body: Vec::new(),
            now_ms: NOW_MS,
        }));
        assert_eq!(unclaimed.status, 403);
        let body: serde_json::Value = serde_json::from_slice(&unclaimed.body)?;
        assert_eq!(
            body.pointer("/error/code"),
            Some(&serde_json::json!("deployment_unclaimed"))
        );

        // Seed owner ("ward", "alice"): bob and other-app get 403 owner_mismatch, alice gets 200.
        svc.store().seed_deployment_owner("ward", "alice")?;
        for tok in [bob_tok, wrong_app_tok] {
            let mismatch = block_on(svc.handle_request(HttpRequest {
                method: "GET".to_owned(),
                path: "/v2/sync/log".to_owned(),
                query: None,
                authorization: Some(tok),
                body: Vec::new(),
                now_ms: NOW_MS,
            }));
            assert_eq!(mismatch.status, 403);
            let err: serde_json::Value = serde_json::from_slice(&mismatch.body)?;
            assert_eq!(
                err.pointer("/error/code"),
                Some(&serde_json::json!("owner_mismatch"))
            );
        }

        let owner_ok = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(alice_tok),
            body: Vec::new(),
            now_ms: NOW_MS,
        }));
        assert_eq!(owner_ok.status, 200);
        Ok(())
    }

    #[test]
    fn env_config_handles_missing_empty_rotated_secret_and_unknown_mode(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        // Missing/empty SYNC_JWT_SECRET fails closed on auth while health stays 200.
        let empty_cfg = ServiceConfig::from_env_lookup(|k| match k {
            "ALLOWED_APPS" => Some("ward".to_owned()),
            _ => None,
        })?;
        let empty_svc = SyncService::new(MemorySyncStore::new(), empty_cfg);
        let health = block_on(empty_svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/health".to_owned(),
            query: None,
            authorization: None,
            body: Vec::new(),
            now_ms: NOW_MS,
        }));
        assert_eq!(health.status, 200);
        let tok = bearer("alice", "ward", None)?;
        let refused = block_on(empty_svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(tok),
            body: Vec::new(),
            now_ms: NOW_MS,
        }));
        assert_eq!(refused.status, 401);

        // Rotated secret: both current and previous verify; a third secret is rejected.
        let prev_secret = "previous-jwt-secret-0123456789abcdef";
        let rot_cfg = ServiceConfig::from_env_lookup(|k| match k {
            "SYNC_JWT_SECRET" => Some(SECRET.to_owned()),
            "SYNC_JWT_SECRET_PREVIOUS" => Some(prev_secret.to_owned()),
            "ALLOWED_APPS" => Some("ward".to_owned()),
            "DEPLOYMENT_MODE" => Some("single-owner".to_owned()),
            _ => None,
        })?;
        assert!(rot_cfg.single_owner);
        let rot_svc = SyncService::new(MemorySyncStore::new(), rot_cfg);
        let prev_tok = format!(
            "Bearer {}",
            mint_test_jwt(
                prev_secret,
                &serde_json::json!({
                    "sub": "alice", "app": "ward", "aud": "rightkit-sync",
                    "scp": "sync", "iat": NOW_S, "exp": NOW_S + 3600
                }),
            )?
        );
        assert_eq!(
            rot_svc
                .authenticate_header(Some(&prev_tok), NOW_MS)?
                .account,
            "alice"
        );
        assert_eq!(
            rot_svc
                .authenticate_header(Some(&bearer("alice", "ward", None)?), NOW_MS)?
                .account,
            "alice"
        );

        // Unknown DEPLOYMENT_MODE fails closed.
        let bad_mode = ServiceConfig::from_env_lookup(|k| match k {
            "DEPLOYMENT_MODE" => Some("invalid-mode".to_owned()),
            _ => None,
        });
        assert!(bad_mode.is_err());
        Ok(())
    }

    #[test]
    fn push_auth_before_body_size_json_batch_and_per_op_invalid_op(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
        let auth = bearer("alice", "ward", Some(d1.id()))?;

        // 1. Auth happens BEFORE body size check: unauthenticated oversized body -> 401, not 413.
        let unauth_big = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: None,
            body: vec![b'x'; MAX_BODY_BYTES + 1],
            now_ms: NOW_MS,
        }));
        assert_eq!(unauth_big.status, 401);

        // 2. Authenticated oversized body -> 413 body_too_large.
        let auth_big = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(auth.clone()),
            body: vec![b'x'; MAX_BODY_BYTES + 1],
            now_ms: NOW_MS,
        }));
        assert_eq!(auth_big.status, 413);
        let err_big: serde_json::Value = serde_json::from_slice(&auth_big.body)?;
        assert_eq!(
            err_big.pointer("/error/code"),
            Some(&serde_json::json!("body_too_large"))
        );

        // 3. Invalid JSON -> 400 bad_json.
        let bad_json = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(auth.clone()),
            body: b"{not-json".to_vec(),
            now_ms: NOW_MS,
        }));
        assert_eq!(bad_json.status, 400);
        let err_json: serde_json::Value = serde_json::from_slice(&bad_json.body)?;
        assert_eq!(
            err_json.pointer("/error/code"),
            Some(&serde_json::json!("bad_json"))
        );

        // 4. Op-count limit exceeded -> 400 bad_batch.
        let too_many: Vec<serde_json::Value> = (0..36).map(|_| serde_json::json!({})).collect();
        let over_cap = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({ "ops": too_many }))?,
            now_ms: NOW_MS,
        }));
        assert_eq!(over_cap.status, 400);
        let err_batch: serde_json::Value = serde_json::from_slice(&over_cap.body)?;
        assert_eq!(
            err_batch.pointer("/error/code"),
            Some(&serde_json::json!("bad_batch"))
        );

        // 5. Mixed batch: one malformed op + one valid op -> HTTP 200 with invalid_op + accepted!
        let op1 = make_op(&d1, "alice", 1, "item-1", b"sealed-ok")?;
        let mixed_body = serde_json::to_vec(&serde_json::json!({
            "ops": [
                { "seq": "not-a-number", "prev": 123, "op": "broken" },
                { "seq": 1, "prev": data_encoding::HEXLOWER.encode(&ZERO_HASH), "op": op1 }
            ]
        }))?;
        let mixed = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(auth),
            body: mixed_body,
            now_ms: NOW_MS,
        }));
        assert_eq!(mixed.status, 200);
        let val: serde_json::Value = serde_json::from_slice(&mixed.body)?;
        assert_eq!(
            val.pointer("/outcomes/0/status"),
            Some(&serde_json::json!("rejected"))
        );
        assert_eq!(
            val.pointer("/outcomes/0/permanent"),
            Some(&serde_json::json!(true))
        );
        assert_eq!(
            val.pointer("/outcomes/0/code"),
            Some(&serde_json::json!("invalid_op"))
        );
        assert_eq!(
            val.pointer("/outcomes/1/status"),
            Some(&serde_json::json!("accepted"))
        );
        assert_eq!(val.get("head_seq"), Some(&serde_json::json!(1)));
        Ok(())
    }

    #[test]
    fn jwt_null_claims_app_403_and_percent_decoded_query_params(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

        // Explicit JSON null for dev / act / nbf must be rejected with 401 invalid_token.
        for field in ["dev", "act", "nbf"] {
            let mut claims = serde_json::json!({
                "sub": "alice", "app": "ward", "aud": "rightkit-sync",
                "scp": "sync", "iat": NOW_S, "exp": NOW_S + 3600
            });
            if let Some(obj) = claims.as_object_mut() {
                obj.insert(field.to_owned(), serde_json::Value::Null);
            }
            let tok = format!("Bearer {}", mint_test_jwt(SECRET, &claims)?);
            let res = svc.authenticate_header(Some(&tok), NOW_MS);
            assert!(matches!(
                res,
                Err(ServerError::Refused {
                    status: 401,
                    code: "invalid_token",
                    ..
                })
            ));
        }

        // Disallowed app over HTTP returns 403 app_not_allowed.
        let wrong_app = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(bearer("alice", "disallowed", None)?),
            body: Vec::new(),
            now_ms: NOW_MS,
        }));
        assert_eq!(wrong_app.status, 403);
        let err: serde_json::Value = serde_json::from_slice(&wrong_app.body)?;
        assert_eq!(
            err.pointer("/error/code"),
            Some(&serde_json::json!("app_not_allowed"))
        );

        // Percent-decoded query keys & values succeed; malformed percent-encoding returns 400.
        let auth = bearer("alice", "ward", Some(d1.id()))?;
        let encoded_q = format!("%61fter=%30&limit=%31&%64evice={}", d1.id().as_str());
        let ok_q = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: Some(encoded_q),
            authorization: Some(auth.clone()),
            body: Vec::new(),
            now_ms: NOW_MS,
        }));
        assert_eq!(ok_q.status, 200);

        let bad_q = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: Some("after=%ZZ".to_owned()),
            authorization: Some(auth),
            body: Vec::new(),
            now_ms: NOW_MS,
        }));
        assert_eq!(bad_q.status, 400);
        Ok(())
    }

    #[test]
    fn concurrent_same_prev_race_and_roster_cap_refusal(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

        // Two competing pushes proposing seq=1 with prev=ZERO_HASH: first wins, second gets chain_mismatch.
        let op_a = make_op(&d1, "alice", 1, "item-a", b"winner")?;
        let op_b = make_op(&d1, "alice", 2, "item-b", b"loser")?;
        let w1 = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: op_a,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            w1.outcomes.first(),
            Some(LogOutcome::Accepted { server_seq: 1, .. })
        ));
        let w2 = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: op_b,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            w2.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: false,
                code: "chain_mismatch",
                ..
            })
        ));

        // Exceeding MAX_ROSTER_ENTRIES refuses with Corrupt rather than truncating.
        let over_store = MemorySyncStore::new();
        let over_scope = Scope::for_authenticated_principal("ward", "over")?;
        let root = RosterEntry::bootstrap("over", &d1);
        for _ in 0..=crate::store::MAX_ROSTER_ENTRIES {
            over_store.seed_roster_entry(&over_scope, root.clone())?;
        }
        let roster_res = block_on(over_store.load_roster(&over_scope));
        assert!(matches!(roster_res, Err(ServerError::Corrupt)));
        Ok(())
    }

    #[test]
    fn revoked_device_in_v2_devices_refused_on_admission_push_and_pull(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d_active = DeviceKeys::generate()?;
        let d_revoked = DeviceKeys::generate()?;

        // Seed ONLY materialized v2_devices records (no v2_roster rows) to prove push/pull/admission
        // enforce keys and revocation through the materialized v2_devices path.
        store.seed_device_record(
            &scope,
            d_active.id().clone(),
            DeviceRecord {
                sign_key: d_active.sign_public(),
                revoked: false,
                ck_seq: 0,
            },
        )?;
        store.seed_device_record(
            &scope,
            d_revoked.id().clone(),
            DeviceRecord {
                sign_key: d_revoked.sign_public(),
                revoked: true,
                ck_seq: 0,
            },
        )?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

        // 1. Revoked device token refused at admission with 401 device_revoked (GET and POST).
        let rev_auth = bearer("alice", "ward", Some(d_revoked.id()))?;
        for (method, path) in [("GET", "/v2/sync/log"), ("POST", "/v2/sync/log/push")] {
            let resp = block_on(svc.handle_request(HttpRequest {
                method: method.to_owned(),
                path: path.to_owned(),
                query: None,
                authorization: Some(rev_auth.clone()),
                body: b"{not-json".to_vec(),
                now_ms: NOW_MS,
            }));
            assert_eq!(resp.status, 401);
            let body: serde_json::Value = serde_json::from_slice(&resp.body)?;
            assert_eq!(
                body.pointer("/error/code"),
                Some(&serde_json::json!("device_revoked"))
            );
        }

        // 2. Push signed by revoked device yields permanent device_revoked outcome.
        let rev_op = make_op(&d_revoked, "alice", 1, "item-rev", b"sealed")?;
        let push_res = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: rev_op,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            push_res.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: true,
                code: "device_revoked",
                ..
            })
        ));
        assert_eq!(push_res.head_seq, 0);

        // 3. Pull specifying revoked device query parameter yields 409 device_revoked.
        let pull_res = block_on(svc.pull_log(&scope, 0, 10, Some(d_revoked.id())));
        assert!(matches!(
            pull_res,
            Err(ServerError::Refused {
                status: 409,
                code: "device_revoked",
                ..
            })
        ));

        // 4. Active device in v2_devices succeeds on push and pull without any v2_roster replay.
        let ok_op = make_op(&d_active, "alice", 1, "item-ok", b"sealed-ok")?;
        let ok_push = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: ok_op,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            ok_push.outcomes.first(),
            Some(LogOutcome::Accepted { server_seq: 1, .. })
        ));
        let ok_pull = block_on(svc.pull_log(&scope, 0, 10, Some(d_active.id())))?;
        assert_eq!(ok_pull.ops.len(), 1);
        Ok(())
    }

    #[test]
    fn admission_enforced_on_push_before_body_parsing(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        store.seed_device_record(
            &scope,
            d1.id().clone(),
            DeviceRecord {
                sign_key: d1.sign_public(),
                revoked: false,
                ck_seq: 0,
            },
        )?;
        store.seed_device_record(
            &scope,
            d2.id().clone(),
            DeviceRecord {
                sign_key: d2.sign_public(),
                revoked: true,
                ck_seq: 0,
            },
        )?;

        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.single_owner = true;
        let svc = SyncService::new(store, cfg);

        let d1_auth = bearer("alice", "ward", Some(d1.id()))?;
        let d2_auth = bearer("alice", "ward", Some(d2.id()))?;
        let deviceless_auth = bearer("alice", "ward", None)?;
        let bob_auth = bearer("bob", "ward", None)?;

        let push_invalid_body = |auth: String| {
            block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/sync/log/push".to_owned(),
                query: None,
                authorization: Some(auth),
                body: b"{not-json".to_vec(),
                now_ms: NOW_MS,
            }))
        };

        // 1. Unclaimed single-owner -> 403 deployment_unclaimed (not 400 bad_json).
        let r1 = push_invalid_body(d1_auth.clone());
        assert_eq!(r1.status, 403);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&r1.body)?.pointer("/error/code"),
            Some(&serde_json::json!("deployment_unclaimed"))
        );

        // 2. Claimed owner -> wrong account gets 403 owner_mismatch.
        svc.store().seed_deployment_owner("ward", "alice")?;
        let r2 = push_invalid_body(bob_auth);
        assert_eq!(r2.status, 403);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&r2.body)?.pointer("/error/code"),
            Some(&serde_json::json!("owner_mismatch"))
        );

        // 3. Device-less token -> 401 device_token_needed.
        let r3 = push_invalid_body(deviceless_auth);
        assert_eq!(r3.status, 401);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&r3.body)?.pointer("/error/code"),
            Some(&serde_json::json!("device_token_needed"))
        );

        // 4. Revoked device token -> 401 device_revoked.
        let r4 = push_invalid_body(d2_auth);
        assert_eq!(r4.status, 401);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&r4.body)?.pointer("/error/code"),
            Some(&serde_json::json!("device_revoked"))
        );

        // 5. Erased account -> 401 token_revoked.
        svc.store().seed_erased_at(&scope, NOW_MS)?;
        let r5 = push_invalid_body(d1_auth);
        assert_eq!(r5.status, 401);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&r5.body)?.pointer("/error/code"),
            Some(&serde_json::json!("token_revoked"))
        );
        Ok(())
    }

    struct UnavailableVerifier;

    #[async_trait(?Send)]
    impl Ed25519Verifier for UnavailableVerifier {
        async fn verify_strict(
            &self,
            _pub_key: &[u8; 32],
            _msg: &[u8],
            _sig: &[u8; 64],
        ) -> Result<bool> {
            Err(ServerError::Refused {
                status: 503,
                code: "ed25519_unavailable",
                message: "WebCrypto Ed25519 verification is unavailable",
            })
        }
    }

    #[test]
    fn verifier_error_fails_closed_without_storing_ops(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        store.seed_device_record(
            &scope,
            d1.id().clone(),
            DeviceRecord {
                sign_key: d1.sign_public(),
                revoked: false,
                ck_seq: 0,
            },
        )?;

        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let svc = SyncService::with_verifier(
            store,
            ServiceConfig::new(SECRET, apps),
            UnavailableVerifier,
        );

        let op1 = make_op(&d1, "alice", 1, "item-1", b"sealed")?;
        let res = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: op1,
            }],
            NOW_MS,
        ));
        assert!(matches!(
            res,
            Err(ServerError::Refused {
                status: 503,
                code: "ed25519_unavailable",
                ..
            })
        ));
        // Nothing was persisted when verification errored.
        let head = block_on(svc.store().load_log_head(&scope))?;
        assert_eq!(head.seq, 0);
        Ok(())
    }
}
