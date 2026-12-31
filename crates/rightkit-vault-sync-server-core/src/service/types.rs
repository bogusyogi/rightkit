use super::*;

/// Authenticated caller for pairing mailbox routes (`POST/GET /v2/pair/{slot}/messages`, `DELETE /v2/pair/{slot}`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairCaller {
    Approver { scope: Scope, erase_cutoff_ms: i64 },
    NewDevice { secret_hash: Hash },
}

/// Verified opaque recovery bearer session loaded during admission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdmittedRecoverySession {
    pub token_hash_hex: String,
    pub scope: Scope,
    pub generation: u64,
}

/// Authenticated and admitted route ready for host-side body reading and execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdmittedRoute {
    HealthV1,
    Health,
    OwnerClaim,
    DeviceChallenge,
    DeviceSession,
    AuthChallenge {
        caller: ChallengeCaller,
    },
    AuthProve {
        address: String,
    },
    AuthRotate {
        caller: RotateCaller,
        address: String,
    },
    AuthHeader {
        reader: HeaderReader,
    },
    PutAuthHeader {
        scope: Scope,
    },
    AuthRecover {
        ticket: String,
    },
    AuthEnroll {
        scope: Scope,
        erase_cutoff_ms: i64,
    },
    ListRoster {
        scope: Scope,
    },
    AppendRoster {
        scope: Scope,
        erase_cutoff_ms: i64,
        device: Option<DeviceId>,
    },
    ListCheckpoints {
        scope: Scope,
    },
    PutCheckpoint {
        scope: Scope,
        erase_cutoff_ms: i64,
    },
    PairOpen {
        scope: Scope,
        erase_cutoff_ms: i64,
        device: Option<DeviceId>,
        slot: String,
    },
    PairDelete {
        slot: String,
        caller: PairCaller,
    },
    PairPostMessage {
        slot: String,
        caller: PairCaller,
        client_ip: Option<String>,
    },
    PairGetMessages {
        slot: String,
        caller: PairCaller,
    },
    RecoveryRegister {
        scope: Scope,
        erase_cutoff_ms: i64,
        device: Option<DeviceId>,
    },
    RecoveryChallenge,
    RecoveryWebAuthnChallenge,
    RecoverySession,
    RecoveryWebAuthnSession,
    RecoveryBundle {
        session: AdmittedRecoverySession,
    },
    RecoveryEnroll {
        session: AdmittedRecoverySession,
    },
    ListFiles {
        scope: Scope,
    },
    GetFile {
        scope: Scope,
        id: String,
    },
    PutFile {
        scope: Scope,
        erase_cutoff_ms: i64,
        id: String,
        declared_size: u64,
        sha256: [u8; 32],
    },
    DeleteFiles {
        scope: Scope,
    },
    EraseAccount {
        scope: Scope,
    },
    ZonePrepare {
        scope: Scope,
        erase_cutoff_ms: i64,
        device: Option<DeviceId>,
        zone: String,
    },
    ZoneChanges {
        scope: Scope,
        zone: String,
    },
    ZoneGetRecord {
        scope: Scope,
        zone: String,
        name: String,
    },
    ZoneSave {
        scope: Scope,
        erase_cutoff_ms: i64,
        device: Option<DeviceId>,
        zone: String,
    },
    PushLog {
        scope: Scope,
        erase_cutoff_ms: i64,
    },
    PullLog {
        scope: Scope,
        device: Option<DeviceId>,
    },
    Batch {
        caller: BatchCaller,
    },
    /// `GET /v2/sync/live?mark=`: the host answers it (`LiveLine`), since holding a request open is the host's.
    Live {
        scope: Scope,
    },
}

/// Who sent a batch, admitted once for all of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchCaller {
    pub(super) scope: Scope,
    pub(super) erase_cutoff_ms: i64,
    pub(super) device: Option<DeviceId>,
    pub(super) proof: bool,
}

/// How long a host keeps a live request open when nothing changes. Proxies between a client and a Worker end a silent
/// request later than this.
pub const LIVE_WAIT_MS: u64 = 25_000;

/// The answer of `/v2/sync/live`. A client asks again with the mark it was given, and one that differs from it means that
/// something changed: nothing is missed between two requests, or when the host started again. It says nothing of what
/// changed.
pub fn live_answer(mark: &str) -> HttpResponse {
    HttpResponse::json(200, &serde_json::json!({ "mark": mark }), &[])
}

/// The one name a host keeps an account's live line under.
pub fn live_name(scope: &Scope) -> String {
    format!("{}|{}", scope.app(), scope.account())
}

impl AdmittedRoute {
    /// The account whose other devices should look, when this route was answered with success. Checkpoints are left out:
    /// every device writes one after it has read what changed.
    pub fn changes(&self, body: &[u8]) -> Option<String> {
        let scope = match self {
            Self::PushLog { scope, .. }
            | Self::AppendRoster { scope, .. }
            | Self::PutAuthHeader { scope }
            | Self::ZoneSave { scope, .. } => scope,
            Self::AuthEnroll { scope, .. } => scope,
            Self::Batch { caller } if holds(body, b"/v2/sync/log/push") => &caller.scope,
            _ => return None,
        };
        Some(live_name(scope))
    }
}

/// Whether this answer to such a route changed something: a push or a zone save of which nothing was taken did not, and telling its sender
/// would only have it try again.
pub fn worth_telling(answer: &HttpResponse) -> bool {
    answer.status < 300
        && (!holds(&answer.body, b"\"outcomes\"")
            || holds(&answer.body, b"\"status\":\"accepted\"")
            || holds(&answer.body, b"\"status\":\"ok\""))
}

fn holds(body: &[u8], text: &[u8]) -> bool {
    body.windows(text.len()).any(|part| part == text)
}

/// Request headers inspected during admission before reading the request body.
#[derive(Clone, Copy, Debug, Default)]
pub struct RouteHeaders<'a> {
    pub authorization: Option<&'a str>,
    pub client_ip: Option<&'a str>,
    pub x_rightkit_confirm: Option<&'a str>,
    pub x_rightkit_sha256: Option<&'a str>,
    pub content_length: Option<&'a str>,
}

/// Evaluated CORS headers for one request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CorsPlan {
    pub allow_origin: Option<String>,
    pub vary_origin: bool,
}

/// Compressed Ed25519 basepoint `B` (`y = 4/5 mod p`, prime order `L`): canonical, on-curve,
/// and non-weak so dummy constant-timing verification passes `check_strict_ed25519_inputs` and
/// executes full curve verification in both `DalekVerifier` and `WebCryptoEd25519Verifier`.
pub(super) const DUMMY_VERIFY_KEY: [u8; 32] = [
    0x58, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
    0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
];

/// Canonical dummy signature (`R = B`, `S = 1 < L`) paired with [`DUMMY_VERIFY_KEY`].
pub(super) const DUMMY_SIGNATURE: [u8; 64] = [
    0x58, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
    0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

impl AdmittedRoute {
    /// Returns `true` when this admitted route proved caller identity (bearer JWT, claim secret,
    /// pairing secret, or recovery session). Unauthenticated routes return `false`.
    pub const fn is_authenticated(&self) -> bool {
        !matches!(
            self,
            Self::HealthV1
                | Self::Health
                | Self::DeviceChallenge
                | Self::DeviceSession
                | Self::AuthProve { .. }
                | Self::RecoveryChallenge
                | Self::RecoveryWebAuthnChallenge
                | Self::RecoverySession
                | Self::RecoveryWebAuthnSession
        )
    }

    /// Maximum request body size (bytes) permitted for this route; `0` means no body is read.
    pub const fn max_body_bytes(&self) -> usize {
        match self {
            Self::HealthV1
            | Self::Health
            | Self::ListRoster { .. }
            | Self::ListCheckpoints { .. }
            | Self::PairDelete { .. }
            | Self::PairGetMessages { .. }
            | Self::RecoveryBundle { .. }
            | Self::ListFiles { .. }
            | Self::GetFile { .. }
            | Self::EraseAccount { .. }
            | Self::ZoneChanges { .. }
            | Self::ZoneGetRecord { .. }
            | Self::PullLog { .. }
            | Self::Live { .. }
            | Self::AuthChallenge { .. }
            | Self::AuthHeader { .. } => 0,
            Self::PutAuthHeader { .. } => VAULT_HEADER_MAX_BYTES + 64,
            Self::AuthEnroll { .. } => ROSTER_POST_MAX_BODY_BYTES,
            Self::AuthRecover { .. } => AUTH_BODY_MAX_BYTES,
            Self::AuthProve { .. } | Self::AuthRotate { .. } => AUTH_BODY_MAX_BYTES,
            Self::OwnerClaim => MAX_ROSTER_ENTRY_BYTES + 1024,
            Self::AppendRoster { .. } | Self::ZonePrepare { .. } => ROSTER_POST_MAX_BODY_BYTES,
            Self::PutCheckpoint { .. } => CHECKPOINT_POST_MAX_BODY_BYTES,
            Self::PairOpen { .. } => PAIR_OPEN_MAX_BODY_BYTES,
            Self::PairPostMessage { .. } => PAIR_MAX_REQUEST_BYTES,
            Self::DeviceChallenge
            | Self::DeviceSession
            | Self::RecoveryChallenge
            | Self::RecoveryWebAuthnChallenge
            | Self::RecoverySession
            | Self::RecoveryWebAuthnSession => RECOVERY_SMALL_BODY_BYTES,
            Self::RecoveryRegister { .. } => RECOVERY_REGISTER_BYTES,
            Self::RecoveryEnroll { .. } => RECOVERY_ENROLL_BYTES,
            Self::DeleteFiles { .. } => FILES_DELETE_MAX_BODY_BYTES,
            Self::PutFile { .. } => MAX_FILE_BYTES,
            Self::ZoneSave { .. } | Self::PushLog { .. } | Self::Batch { .. } => MAX_BODY_BYTES,
        }
    }
}

/// Wire body of `POST /v1/sync/zones/{zone}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZonePrepareResponse {
    pub zone: String,
    pub created: bool,
}

/// Wire record for `rightkit-sync-http/1` (`GET .../changes`, `GET .../records/{name}`, conflicts).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WireRecord {
    pub name: String,
    #[serde(rename = "type")]
    pub record_type: String,
    pub seq: u64,
    pub change_tag: String,
    pub updated_at: i64,
    pub deleted_at: Option<i64>,
    pub enc: Option<String>,
}

/// Wire body of `GET /v1/sync/zones/{zone}/changes`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZoneChangesResponse {
    pub records: Vec<WireRecord>,
    pub deleted_record_names: Vec<String>,
    pub new_token: String,
    pub more_coming: bool,
}

/// Wire body of `GET /v1/sync/zones/{zone}/records/{name}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZoneRecordResponse {
    pub record: Option<WireRecord>,
}

/// Per-record outcome inside `POST /v1/sync/zones/{zone}/save`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ZoneSaveOutcome {
    Ok {
        name: String,
        change_tag: String,
        seq: u64,
    },
    Conflict {
        name: String,
        server_record: Option<WireRecord>,
    },
    Error {
        name: String,
        code: String,
        message: String,
    },
}

/// Wire body of `POST /v1/sync/zones/{zone}/save`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZoneSaveResponse {
    pub outcomes: Vec<ZoneSaveOutcome>,
}

/// Wire body of `POST /v2/sync/checkpoints`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CheckpointPutResponse {
    pub accepted: bool,
    pub counter: u64,
    pub floor: u64,
}

/// Wire body of `GET /v2/sync/checkpoints`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CheckpointListResponse {
    pub checkpoints: Vec<serde_json::Value>,
    pub floors: BTreeMap<String, u64>,
}

/// Wire body of `POST /v2/pair/{slot}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairOpenResponse {
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
}

/// Wire body of `POST /v2/pair/{slot}/messages`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairPostMessageResponse {
    pub n: u64,
}

/// One message entry inside `GET /v2/pair/{slot}/messages`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairMessageWire {
    pub n: u64,
    pub from: String,
    pub kind: String,
    pub body: String,
}

/// Wire body of `GET /v2/pair/{slot}/messages`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairMessagesResponse {
    pub messages: Vec<PairMessageWire>,
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
}

/// Wire body of `DELETE /v2/pair/{slot}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairDeleteResponse {
    pub deleted: bool,
}

/// Wire body of `POST /v2/recovery/register`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecoveryRegisterResponse {
    pub generation: u64,
}

/// Wire body of `POST /v2/recovery/challenge`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecoveryChallengeResponse {
    pub challenge: String,
    pub audience: String,
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
}

/// Wire body of `POST /v2/recovery/webauthn/challenge`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecoveryWebAuthnChallengeResponse {
    pub challenge: String,
    pub audience: String,
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
    #[serde(rename = "credentialIds")]
    pub credential_ids: Vec<String>,
}

/// Wire body of `POST /v2/recovery/session` and `POST /v2/recovery/webauthn/session`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecoverySessionResponse {
    pub token: String,
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
    pub scope: &'static str,
}

/// Wire body of `GET /v2/recovery/bundle`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecoveryBundleResponse {
    pub meta: serde_json::Value,
    pub roster: Vec<serde_json::Value>,
    pub generation: u64,
    pub statements: serde_json::Value,
}

/// Wire body of `POST /v2/recovery/enroll`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecoveryEnrollResponse {
    pub outcome: &'static str,
    pub generation: u64,
}

/// One sealed attachment entry inside `GET /v2/files`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StoredFileSummary {
    pub id: String,
    pub size: u64,
    pub uploaded: i64,
}

/// Wire body of `GET /v2/files`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileListResponse {
    pub files: Vec<StoredFileSummary>,
    /// Pass back as `cursor` to read the next page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// The bytes of one `POST /v2/files/{id}` and what the client says they are.
pub(super) struct FileUpload<S> {
    pub(super) declared_size: u64,
    pub(super) sha256: [u8; 32],
    pub(super) ttl_ms: Option<i64>,
    pub(super) source: S,
}

/// Wire body of `POST /v2/files/{id}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileStoreResponse {
    pub stored: bool,
}

/// Wire body of `POST /v2/files/delete`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileDeleteResponse {
    pub deleted: usize,
}

/// Wire body of `DELETE /v1/sync/account`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EraseAccountResponse {
    pub erased: EraseReport,
}

/// Wire body of `POST /v2/owner/claim` (HTTP `201`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OwnerClaimResponse {
    pub outcome: &'static str,
    pub app: String,
    pub account: String,
    pub device: String,
    pub head_seq: u64,
    #[serde(with = "hex_32")]
    pub head_hash: Hash,
    pub token: String,
    #[serde(rename = "expiresIn")]
    pub expires_in: i64,
}

/// Wire body of `GET /v2/sync/roster`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RosterListResponse {
    pub entries: Vec<serde_json::Value>,
    pub head_seq: u64,
    #[serde(with = "hex_32")]
    pub head_hash: Hash,
    pub more: bool,
}

/// Wire body of `POST /v2/sync/roster`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RosterAppendResponse {
    pub outcome: &'static str,
    pub head_seq: u64,
    #[serde(with = "hex_32")]
    pub head_hash: Hash,
}

/// Wire body of `POST /v2/device/challenge`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeviceChallengeResponse {
    pub challenge: String,
    pub audience: String,
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
}

/// Wire body of `POST /v2/device/session`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeviceSessionResponse {
    pub token: String,
    #[serde(rename = "expiresIn")]
    pub expires_in: i64,
}

/// Wire body of `GET /v1/sync/health` (`rightkit-sync-http/1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthV1Response {
    pub ok: bool,
    pub protocol: &'static str,
    pub max_save_records: usize,
}

/// Wire body of `GET /v2/sync/health` (`rightkit-sync-v2/1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ok: bool,
    pub protocol: &'static str,
    pub max_push_ops: usize,
    pub max_op_ciphertext_bytes: usize,
    pub max_push_ciphertext_bytes: usize,
    pub signature_verify: bool,
    /// Present in `single-owner` deployments: whether the one-time owner claim has landed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claimed: Option<bool>,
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

pub(super) enum ParsedPushItem {
    Valid(Box<PushItem>),
    Invalid(&'static str, &'static str),
}

#[derive(Clone, Copy)]
pub(super) struct PushCtx<'a> {
    pub(super) scope: &'a Scope,
    pub(super) erase_cutoff_ms: i64,
    pub(super) now_ms: i64,
}

/// Host-agnostic HTTP request passed into [`SyncService::handle_request`].
#[derive(Clone, Debug, Default)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub query: Option<String>,
    pub authorization: Option<String>,
    pub origin: String,
    pub origin_header: Option<String>,
    pub client_ip: Option<String>,
    pub x_rightkit_confirm: Option<String>,
    pub x_rightkit_sha256: Option<String>,
    pub content_length: Option<String>,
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
    pub(super) fn json<T: Serialize>(
        status: u16,
        payload: &T,
        extra_headers: &[(&str, &str)],
    ) -> Self {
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
        if let Some(retry_after) = err.retry_after_seconds() {
            let retry_str = retry_after.to_string();
            Self::json(status, &payload, &[("retry-after", retry_str.as_str())])
        } else if status == 401 {
            Self::json(status, &payload, &[("www-authenticate", "Bearer")])
        } else {
            Self::json(status, &payload, &[])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_wakes_the_other_devices_only_when_something_was_taken() {
        let zone = |outcome| {
            HttpResponse::json(
                200,
                &serde_json::json!({ "outcomes": [outcome] }),
                &[] as &[(&str, &str)],
            )
        };
        let refused = LogOutcome::Rejected {
            permanent: false,
            code: "quota_exceeded",
            message: "full",
        };
        let taken = LogOutcome::Accepted {
            server_seq: 1,
            link: [0; 32],
        };
        assert!(!worth_telling(&zone(serde_json::json!(refused))));
        assert!(worth_telling(&zone(serde_json::json!(taken))));
        let saved = ZoneSaveOutcome::Ok {
            name: "made-up".to_owned(),
            change_tag: "1".to_owned(),
            seq: 1,
        };
        let conflict = ZoneSaveOutcome::Conflict {
            name: "made-up".to_owned(),
            server_record: None,
        };
        assert!(worth_telling(&zone(serde_json::json!(saved))));
        assert!(!worth_telling(&zone(serde_json::json!(conflict))));
    }
}
