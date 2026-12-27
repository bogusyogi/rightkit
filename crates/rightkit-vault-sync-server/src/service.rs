//! Protocol handlers and HTTP router for the Step 1 `rightkit-sync-v2/1` vertical slice:
//! `GET /v2/sync/health`, `POST /v2/sync/log/push`, and `GET /v2/sync/log`.

use std::collections::{BTreeSet, HashMap};

use ed25519_dalek::{Signature, VerifyingKey};
use rightkit_vault_sync::{
    chain_link, DeviceId, Hash, OpKind, OpPage, PushItem, ServerOp, SignedOp, MAX_CIPHERTEXT,
    ZERO_HASH,
};
use serde::{Deserialize, Serialize};

use crate::auth::{authenticate, Principal, Scope};
use crate::error::{Result, ServerError, WireErrorBody, WireErrorInner};
use crate::store::{
    encode_stored_op_meta, AppendRowResult, LogHead, NewLogRow, SyncStore,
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
}

impl ServiceConfig {
    pub fn new(jwt_secret: impl Into<String>, allowed_apps: BTreeSet<String>) -> Self {
        Self {
            jwt_secret: jwt_secret.into(),
            jwt_secret_previous: None,
            allowed_apps,
            max_push_ops: DEFAULT_MAX_PUSH_OPS,
            storage_cap_bytes: DEFAULT_STORAGE_CAP_BYTES,
        }
    }

    pub fn effective_max_push_ops(&self) -> usize {
        self.max_push_ops.clamp(1, MAX_BATCH)
    }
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

#[derive(Deserialize)]
struct PushRequest {
    ops: Vec<PushItem>,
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

    fn from_error(err: &ServerError) -> Self {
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

/// Portable `rightkit-sync-v2/1` server over any [`SyncStore`].
pub struct SyncService<S: SyncStore> {
    store: S,
    config: ServiceConfig,
}

impl<S: SyncStore> SyncService<S> {
    pub fn new(store: S, config: ServiceConfig) -> Self {
        Self { store, config }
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

    /// `POST /v2/sync/log/push`.
    pub async fn push_log(
        &self,
        scope: &Scope,
        batch: &[PushItem],
        now_ms: i64,
    ) -> Result<LogWrite> {
        let max_ops = self.config.effective_max_push_ops();
        if batch.is_empty() || batch.len() > max_ops {
            return Err(ServerError::refused(
                400,
                "bad_batch",
                "ops must be a non-empty array within max_push_ops",
            ));
        }
        let total_ciphertext = batch
            .iter()
            .fold(0usize, |acc, item| acc.saturating_add(item.op.ciphertext.len()));
        if total_ciphertext > MAX_PUSH_CIPHERTEXT_BYTES {
            return Err(ServerError::refused(
                413,
                "body_too_large",
                "ciphertext batch exceeds max_push_ciphertext_bytes",
            ));
        }

        let roster = self.store.load_roster(scope).await?;
        let floors = self.store.load_floors(scope).await?;
        let mut head = self.store.load_log_head(scope).await?;
        let account_floor = floors.values().copied().max().unwrap_or(0);
        if head.seq < account_floor {
            return Err(ServerError::refused(
                409,
                "log_behind_checkpoint",
                "log head is below an acknowledged checkpoint",
            ));
        }

        let mut outcomes = Vec::with_capacity(batch.len());
        let mut seen_ids: BTreeSet<String> = BTreeSet::new();

        for item in batch {
            let outcome = self
                .push_one(scope, roster.as_ref(), &mut head, &mut seen_ids, item, now_ms)
                .await?;
            outcomes.push(outcome);
        }

        Ok(LogWrite {
            outcomes,
            head_seq: head.seq,
            head_link: head.link,
        })
    }

    async fn push_one(
        &self,
        scope: &Scope,
        roster: Option<&rightkit_vault_sync::Roster>,
        head: &mut LogHead,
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
            return Ok(rejected(
                true,
                "invalid_op",
                "op repeated within one push",
            ));
        }
        if let Some((server_seq, link)) = self.store.find_op_by_id(scope, &op.op_id).await? {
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
        let Some(device) = roster.and_then(|r| r.device(&op.device)) else {
            return Ok(rejected(
                false,
                "device_unknown",
                "device is not in the roster",
            ));
        };
        if device.revoked.is_some() {
            return Ok(rejected(true, "device_revoked", "device was revoked"));
        }
        if !verify_op_signature(&device.sign_key, op) {
            return Ok(rejected(
                true,
                "bad_signature",
                "signature does not verify",
            ));
        }
        if item.seq == 0 || item.seq > MAX_SEQUENCE {
            return Ok(rejected(true, "invalid_op", "seq is out of range"));
        }
        if item.seq != head.seq.saturating_add(1) || item.prev_link != head.link {
            return Ok(rejected(
                false,
                "chain_mismatch",
                "pull, then push with seq and prev from the head",
            ));
        }

        let size_bytes = u64::try_from(op.ciphertext.len()).map_err(|_| ServerError::Corrupt)?;
        let used = head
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

        let link = chain_link(&head.link, item.seq, &op.envelope_hash());
        let new_row = NewLogRow {
            seq: item.seq,
            op_id: op.op_id.clone(),
            link,
            prev_link: head.link,
            device: op.device.clone(),
            size_bytes,
            bytes_cum: used,
            op_meta_json: encode_stored_op_meta(op)?,
            ciphertext: op.ciphertext.clone(),
            created_at: now_ms,
        };

        match self.store.append_log_row(scope, &new_row).await? {
            AppendRowResult::Accepted => {
                *head = LogHead {
                    seq: item.seq,
                    link,
                    bytes_cum: used,
                };
                Ok(LogOutcome::Accepted {
                    server_seq: item.seq,
                    link,
                })
            }
            AppendRowResult::Duplicate { server_seq, link } => {
                *head = self.store.load_log_head(scope).await?;
                Ok(LogOutcome::Duplicate { server_seq, link })
            }
            AppendRowResult::DeviceRevoked => {
                Ok(rejected(true, "device_revoked", "device was revoked"))
            }
            AppendRowResult::ChainMismatch { head: fresh } => {
                *head = fresh;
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

        let head = self.store.load_log_head(scope).await?;
        let floors = self.store.load_floors(scope).await?;
        let account_floor = floors.values().copied().max().unwrap_or(0);
        if head.seq < account_floor {
            return Err(ServerError::refused(
                409,
                "log_behind_checkpoint",
                "log head is below an acknowledged checkpoint",
            ));
        }

        if let Some(dev) = device {
            let roster = self.store.load_roster(scope).await?;
            if roster
                .as_ref()
                .and_then(|r| r.device(dev))
                .is_some_and(|rec| rec.revoked.is_some())
            {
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
            let expected_seq = ops
                .last()
                .map_or(after.saturating_add(1), |last| last.server_seq.saturating_add(1));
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
            .and_then(|d| floors.get(d).copied())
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

    async fn check_principal_device_active(&self, principal: &Principal, scope: &Scope) -> Result<()> {
        let Some(ref dev) = principal.device else {
            return Ok(());
        };
        let roster = self.store.load_roster(scope).await?;
        let active = roster
            .as_ref()
            .and_then(|r| r.device(dev))
            .is_some_and(|rec| rec.revoked.is_none());
        if !active {
            return Err(ServerError::refused(
                401,
                "device_revoked",
                "this device is not active on the account",
            ));
        }
        Ok(())
    }

    /// Pure HTTP router for Step 1 (`GET /v2/sync/health`, `POST /v2/sync/log/push`, `GET /v2/sync/log`).
    pub async fn handle_request(&self, req: HttpRequest) -> HttpResponse {
        match self.route(req).await {
            Ok(resp) => resp,
            Err(err) => HttpResponse::from_error(&err),
        }
    }

    async fn route(&self, req: HttpRequest) -> Result<HttpResponse> {
        let path = req.path.trim_end_matches('/');
        match path {
            "/v2/sync/health" => {
                if req.method != "GET" {
                    return Err(ServerError::refused(
                        405,
                        "method_not_allowed",
                        "use GET",
                    ));
                }
                Ok(HttpResponse::json(200, &self.health(), &[]))
            }
            "/v2/sync/log/push" => {
                if req.method != "POST" {
                    return Err(ServerError::refused(
                        405,
                        "method_not_allowed",
                        "use POST",
                    ));
                }
                let principal = self.authenticate_header(req.authorization.as_deref(), req.now_ms)?;
                let scope = principal.scope()?;
                self.check_principal_device_active(&principal, &scope).await?;
                if req.body.len() > MAX_BODY_BYTES {
                    return Err(ServerError::refused(
                        413,
                        "body_too_large",
                        "request body too large",
                    ));
                }
                let parsed: PushRequest = serde_json::from_slice(&req.body).map_err(|_| {
                    ServerError::refused(400, "bad_batch", "body must be {\"ops\": [...]}")
                })?;
                let write = self.push_log(&scope, &parsed.ops, req.now_ms).await?;
                Ok(HttpResponse::json(200, &write, &[]))
            }
            "/v2/sync/log" => {
                if req.method != "GET" {
                    return Err(ServerError::refused(
                        405,
                        "method_not_allowed",
                        "use GET",
                    ));
                }
                let principal = self.authenticate_header(req.authorization.as_deref(), req.now_ms)?;
                let scope = principal.scope()?;
                self.check_principal_device_active(&principal, &scope).await?;
                let params = parse_query(req.query.as_deref());
                let after = parse_after(params.get("after").map(String::as_str))?;
                let limit = parse_limit(params.get("limit").map(String::as_str))?;
                let device = parse_device(params.get("device").map(String::as_str))?;
                let page = self
                    .pull_log(&scope, after, limit, device.as_ref())
                    .await?;
                Ok(HttpResponse::json(200, &page, &[]))
            }
            _ => Err(ServerError::refused(404, "not_found", "unknown route")),
        }
    }
}

const fn rejected(permanent: bool, code: &'static str, message: &'static str) -> LogOutcome {
    LogOutcome::Rejected {
        permanent,
        code,
        message,
    }
}

fn verify_op_signature(sign_key: &[u8; 32], op: &SignedOp) -> bool {
    let Ok(key) = VerifyingKey::from_bytes(sign_key) else {
        return false;
    };
    let Ok(raw): core::result::Result<[u8; 64], _> = op.signature.as_slice().try_into() else {
        return false;
    };
    key.verify_strict(&op.signing_bytes(), &Signature::from_bytes(&raw))
        .is_ok()
}

fn parse_query(raw: Option<&str>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(q) = raw else {
        return map;
    };
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        map.insert(k.to_owned(), v.to_owned());
    }
    map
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
    let n = val.parse::<usize>().map_err(|_| {
        ServerError::refused(400, "bad_limit", "limit must be a positive integer")
    })?;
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
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};

    struct NoopWake;
    impl Wake for NoopWake {
        fn wake(self: Arc<Self>) {}
    }

    let waker = Waker::from(Arc::new(NoopWake));
    let mut cx = Context::from_waker(&waker);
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
    use crate::store::MemorySyncStore;
    use rightkit_vault_sync::{DeviceKeys, OpDraft, PairingProof, RosterEntry};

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
    fn jwt_auth_validates_signature_expiry_audience_and_app() -> core::result::Result<(), Box<dyn std::error::Error>> {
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
        assert_eq!(val.pointer("/outcomes/0/status"), Some(&serde_json::json!("accepted")));
        assert_eq!(val.pointer("/outcomes/0/server_seq"), Some(&serde_json::json!(1)));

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
}
