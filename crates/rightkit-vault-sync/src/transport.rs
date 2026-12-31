//! The server as the client sees it. The server is hostile: it stores and orders signed ciphertext and answers
//! these calls, and the client verifies every answer. Nothing here is trusted for secrecy or authenticity.
//!
//! # Mapping to the sync server (`rightkit-vault-sync-server` / `rightkit-vault-sync-worker`)
//!
//! The operation log, the roster and the checkpoints are the worker's `rightkit-sync-v2/1` routes (README, "Account
//! operation log"); key wraps stay on the `rightkit-sync-http/1` record store. The [`crate::http`] module carries
//! this trait over both.
//!
//! | `SyncServer` call | Worker route |
//! | --- | --- |
//! | `roster_since` | `GET /v2/sync/roster?after=` (paged by the adapter) |
//! | `roster_append` | `POST /v2/sync/roster` `{entry}`. 409 `seq_taken` is `AppendOutcome::SeqTaken`; another 409/422 is `TransportError::Refused` with `RefusalCode::Roster(code)` |
//! | `ops_since` | `GET /v2/sync/log?after=&limit=&device=` |
//! | `ops_push` | `POST /v2/sync/log/push` `{ops:[{seq, prev, op}]}`. A `chain_mismatch` outcome is `Rejected { code: SeqTaken }` |
//! | `checkpoint_put` / `checkpoints` | `POST` / `GET /v2/sync/checkpoints` |
//! | `wraps_put` / `wraps_for` | v1 record store: zone `wraps`, record `wrap.<recipient>.<collection>.<epoch>.<issuer>`, type `Wrap` |
//!
//! # What a refusal means
//!
//! A refusal code names what the server said, not what is true. The client uses it to choose the safe reaction and
//! never to relax a check: `LogBehindCheckpoint` and `CursorAhead` become `Error::Rollback`, a checkpoint the server
//! says does not sit on its chain becomes `Error::Fork`, and `DeviceRevoked` is never believed on its word (the
//! client re-reads the signed roster; see `Error::ServerContradictsRoster`).

use core::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error as ThisError;

use crate::checkpoint::SignedCheckpoint;
use crate::codec::{hex_32, Hash};
use crate::identity::DeviceId;
use crate::keydist::KeyWrap;
use crate::ops::SignedOp;
use crate::roster::RosterEntry;

/// Which worker route a refusal came from. The same code string can mean different things on different routes, so
/// [`refusal_from_worker`] needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Roster,
    Log,
    Push,
    Checkpoint,
    Wraps,
    Files,
}

/// A refusal by the server, from the `code` of the worker's `{"error":{"code","message"}}` body (HTTP 409 and 422)
/// or of a rejected push outcome. Distinct on purpose: the client reacts differently to each.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RefusalCode {
    /// A different roster entry holds that sequence (409 `seq_taken`), or the log position or its predecessor link
    /// of a pushed operation is not the log's (outcome `chain_mismatch`): refetch and try again.
    SeqTaken,
    /// The log head is below a checkpoint some device had accepted (409 `log_behind_checkpoint`).
    LogBehindCheckpoint,
    /// The cursor is beyond the log head (409 `cursor_ahead`).
    CursorAhead,
    /// The device is revoked (`device_revoked`).
    DeviceRevoked,
    /// The device is not in the roster yet (`device_unknown`).
    DeviceUnknown,
    /// The ciphertext is over the limit (`op_too_large`).
    OpTooLarge,
    /// The account's storage cap is reached (`quota_exceeded`).
    QuotaExceeded,
    /// A signature the worker checked did not verify (`bad_signature` on a push or a checkpoint).
    BadSignature,
    /// The worker found the operation malformed (`invalid_op`, `op_id_mismatch`).
    InvalidOp,
    /// HTTP 401 or 403.
    Auth(u16),
    /// Any other 409 or 422 of the roster route: `seq_gap`, `prev_hash_mismatch`, `roster_full`,
    /// `device_id_mismatch`, `log_position_mismatch`, `log_position_regressed`, `bad_root`, `signer_unknown`,
    /// `signer_revoked`, `device_present`, `key_reuse`, `too_many_devices`, `pairing_required`, `revocation_fields`,
    /// `device_unknown`, `already_revoked`, `key_mismatch`, `last_device`, `bad_signature`, `bad_subject_signature`,
    /// `account_mismatch`.
    Roster(String),
    /// Any other 409 or 422 of the checkpoint route: `checkpoint_stale`, `checkpoint_fork`,
    /// `checkpoint_regression`, `checkpoint_ahead_of_log`, `checkpoint_chain_mismatch`,
    /// `checkpoint_roster_mismatch`, `account_mismatch`.
    Checkpoint(String),
    /// Anything else, with the code as sent.
    Other(String),
}

impl fmt::Display for RefusalCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RefusalCode::SeqTaken => f.write_str("seq_taken"),
            RefusalCode::LogBehindCheckpoint => f.write_str("log_behind_checkpoint"),
            RefusalCode::CursorAhead => f.write_str("cursor_ahead"),
            RefusalCode::DeviceRevoked => f.write_str("device_revoked"),
            RefusalCode::DeviceUnknown => f.write_str("device_unknown"),
            RefusalCode::OpTooLarge => f.write_str("op_too_large"),
            RefusalCode::QuotaExceeded => f.write_str("quota_exceeded"),
            RefusalCode::BadSignature => f.write_str("bad_signature"),
            RefusalCode::InvalidOp => f.write_str("invalid_op"),
            RefusalCode::Auth(status) => write!(f, "auth_{status}"),
            RefusalCode::Roster(code) => write!(f, "roster:{code}"),
            RefusalCode::Checkpoint(code) => write!(f, "checkpoint:{code}"),
            RefusalCode::Other(code) => write!(f, "other:{code}"),
        }
    }
}

/// The one table from a worker code string to a [`RefusalCode`]. `code` is untrusted text from the server and is
/// only compared and carried, never interpreted further.
pub fn refusal_from_worker(route: Route, code: &str) -> RefusalCode {
    match code {
        "seq_taken" => return RefusalCode::SeqTaken,
        "log_behind_checkpoint" => return RefusalCode::LogBehindCheckpoint,
        "cursor_ahead" => return RefusalCode::CursorAhead,
        "device_revoked" => return RefusalCode::DeviceRevoked,
        "op_too_large" => return RefusalCode::OpTooLarge,
        "quota_exceeded" => return RefusalCode::QuotaExceeded,
        _ => {}
    }
    match (route, code) {
        (Route::Push, "chain_mismatch") => RefusalCode::SeqTaken,
        (Route::Push, "device_unknown") => RefusalCode::DeviceUnknown,
        (Route::Push, "bad_signature") | (Route::Checkpoint, "bad_signature") => {
            RefusalCode::BadSignature
        }
        (Route::Checkpoint, "device_unknown") => RefusalCode::DeviceUnknown,
        (Route::Push, "invalid_op") | (Route::Push, "op_id_mismatch") => RefusalCode::InvalidOp,
        (Route::Roster, other) => RefusalCode::Roster(other.to_string()),
        (Route::Checkpoint, other) => RefusalCode::Checkpoint(other.to_string()),
        (_, other) => RefusalCode::Other(other.to_string()),
    }
}

/// A failed call. Every variant leaves the client's verified state as it was.
#[derive(Debug, Clone, PartialEq, Eq, ThisError)]
pub enum TransportError {
    /// Network down, 5xx, 429. The client retries after `retry_after_ms`, or after its own backoff.
    #[error("the server is unavailable")]
    Unavailable { retry_after_ms: Option<u64> },
    /// The server refused the call itself in a way that has no code (bad request, an unexpected answer).
    #[error("the server refused the call: {0}")]
    Rejected(String),
    /// The server refused with a code. `message` is the server's text, shortened; it is untrusted.
    #[error("the server refused the call ({code}): {message}")]
    Refused { code: RefusalCode, message: String },
}

/// One logged operation with the sequence the server gave it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerOp {
    pub server_seq: u64,
    pub op: SignedOp,
}

/// A page of the operation log after a cursor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpPage {
    /// Operations `cursor + 1`, `cursor + 2`, ... with no gap.
    pub ops: Vec<ServerOp>,
    /// How far the log goes.
    pub head_seq: u64,
    /// The chain link at `head_seq`.
    #[serde(with = "hex_32")]
    pub head_link: Hash,
    /// The chain link at `cursor`; zeros for cursor 0. The client compares it with its own, which is how a fork
    /// below the cursor shows.
    #[serde(with = "hex_32")]
    pub prev_link: Hash,
    /// More pages follow.
    pub more: bool,
    /// The highest checkpoint position the server holds for the device named in the call (0 when none). A server
    /// that reports less than the client last published has lost the checkpoint: the client treats it as a rollback.
    #[serde(default)]
    pub floor: u64,
    /// The highest checkpoint position the server holds for any device of the account.
    #[serde(default)]
    pub account_floor: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppendOutcome {
    Appended,
    /// The same entry is already at that sequence.
    AlreadyPresent,
    /// A different entry holds that sequence.
    SeqTaken,
}

/// One operation of a push, with the position the client wants for it and the chain link it believes precedes it.
/// The worker appends it only when `seq` is the log head plus one and `prev_link` is the log's head link, so two
/// writers cannot make a gap or a fork. The position is not signed: a signed operation can be pushed again at a new
/// position after a refetch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushItem {
    pub seq: u64,
    #[serde(rename = "prev", with = "hex_32")]
    pub prev_link: Hash,
    pub op: SignedOp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PushOutcome {
    /// Appended at `server_seq` with chain link `link`. The client recomputes both and refuses a different answer.
    Accepted {
        server_seq: u64,
        #[serde(with = "hex_32")]
        link: Hash,
    },
    /// The operation id is already in the log, at its original position. Not an error: a retry after an uncertain
    /// write lands here.
    Duplicate {
        server_seq: u64,
        #[serde(with = "hex_32")]
        link: Hash,
    },
    /// The server will not take it. `permanent` ones are dropped by the client (except `DeviceRevoked`, which is
    /// checked against the roster first); the others are retried later. `code` `SeqTaken` means "refetch, then push
    /// again".
    Rejected {
        permanent: bool,
        code: RefusalCode,
        reason: String,
    },
}

/// One sealed attachment the server holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredFile {
    pub id: String,
    pub size: u64,
    /// Unix milliseconds.
    pub uploaded: u64,
}

/// Where the server keeps sealed attachments, each under its random id. A stored file never changes.
pub trait FileStore {
    fn list(&self) -> core::result::Result<Vec<StoredFile>, TransportError>;
    /// The sealed bytes, at most `size` of them. The caller checks them.
    fn get(&self, id: &str, size: u64) -> core::result::Result<Vec<u8>, TransportError>;
    fn put(
        &self,
        id: &str,
        sha256_hex: &str,
        sealed: Vec<u8>,
    ) -> core::result::Result<(), TransportError>;
    /// An id that is not there is not an error.
    fn delete(&self, ids: &[String]) -> core::result::Result<(), TransportError>;
}

/// What the live line said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Live {
    /// The mark to ask with next. One that is not the mark asked with: something changed on the server.
    Mark(String),
    /// This server has no live line.
    Unserved,
    Failed,
}

/// One wait on the live line. It blocks for up to half a minute, holds this device's token and none of its keys, and gives
/// up when the flag is set.
pub type LiveWait = Box<dyn FnOnce(std::sync::Arc<std::sync::atomic::AtomicBool>) -> Live + Send>;

pub trait SyncServer {
    /// Drops what [`SyncServer::read_ahead`] brought and nothing has asked for. A host whose saved state changed since then
    /// must: an answer older than the state reads as a rollback.
    fn forget_ahead(&self) {}

    /// Waits until another device changes something after `mark` (`GET /v2/sync/live`). `None`: this transport has no way
    /// to, or this device is not signed in. The answer is a hint to run a pass, which verifies everything itself.
    fn live_wait(&self, _mark: Option<&str>) -> Option<LiveWait> {
        None
    }

    /// A pass begins and will read all of this: a server that can asks for it in one request. The calls below still
    /// give every answer, and the client checks each as before.
    fn read_ahead(
        &self,
        _roster_after: u64,
        _cursor: u64,
        _limit: usize,
        _device: &DeviceId,
    ) -> core::result::Result<(), TransportError> {
        Ok(())
    }

    /// Roster entries with `seq > after_seq`, in order.
    fn roster_since(
        &self,
        after_seq: u64,
    ) -> core::result::Result<Vec<RosterEntry>, TransportError>;
    /// Append one entry. The server SHOULD refuse a sequence number that is taken (`SeqTaken`); the client does not
    /// rely on it.
    fn roster_append(
        &self,
        entry: &RosterEntry,
    ) -> core::result::Result<AppendOutcome, TransportError>;

    /// The log after `cursor`, at most `limit` operations. `device` is the caller's own id: the server reports that
    /// device's checkpoint floor and refuses a device it has revoked. It is advisory (the token is account level).
    fn ops_since(
        &self,
        cursor: u64,
        limit: usize,
        device: &DeviceId,
    ) -> core::result::Result<OpPage, TransportError>;
    /// Append operations in order, each at the position and after the link it names. One outcome per operation, in
    /// order. Idempotent on `op_id`. Once one operation is refused the server refuses the rest of the push.
    fn ops_push(&self, ops: &[PushItem]) -> core::result::Result<Vec<PushOutcome>, TransportError>;

    /// Store this device's latest checkpoint.
    fn checkpoint_put(
        &self,
        checkpoint: &SignedCheckpoint,
    ) -> core::result::Result<(), TransportError>;
    /// The latest checkpoint of each device the server holds one for.
    fn checkpoints(&self) -> core::result::Result<Vec<SignedCheckpoint>, TransportError>;

    fn wraps_put(&self, wraps: &[KeyWrap]) -> core::result::Result<(), TransportError>;
    /// Every wrap addressed to `recipient`.
    fn wraps_for(&self, recipient: &DeviceId)
        -> core::result::Result<Vec<KeyWrap>, TransportError>;

    /// `POST /v2/auth/challenge` with this device's session (contract C2). `None`: the server has no proof routes.
    fn auth_challenge(&self) -> core::result::Result<Option<Vec<u8>>, TransportError> {
        Ok(None)
    }
    /// `GET /v2/auth/header` behind a recovery ticket: `{recovery_wraps, nonce, expires_at}`. `None`: not served.
    fn auth_recovery_challenge(
        &self,
        _recovery_ticket: &str,
    ) -> core::result::Result<Option<Vec<u8>>, TransportError> {
        Ok(None)
    }
    /// `POST /v2/auth/recover` behind a recovery ticket with `{nonce, signature}` signed by a held key.
    fn auth_recover(
        &self,
        _recovery_ticket: &str,
        _body: &serde_json::Value,
    ) -> core::result::Result<Option<Vec<u8>>, TransportError> {
        Ok(None)
    }
    /// `POST /v2/auth/rotate`. `false`: the server has no proof routes.
    fn auth_rotate(&self, _body: &serde_json::Value) -> core::result::Result<bool, TransportError> {
        Ok(false)
    }
    /// `POST /v2/recovery/register` `{verifier, meta, generation}`, for a server reached without this device's own
    /// HTTP session: the generation it took. `None`: the driver sends it itself.
    fn recovery_register(
        &self,
        _body: &serde_json::Value,
    ) -> core::result::Result<Option<u64>, TransportError> {
        Ok(None)
    }
    /// `GET /v2/auth/header` with this device's session. `None`: not served, or nothing kept yet.
    fn auth_header_get(&self) -> core::result::Result<Option<Vec<u8>>, TransportError> {
        Ok(None)
    }
    /// `POST /v2/auth/header`: what a new browser signs in with (`account_device`). `false`: not served.
    fn auth_header_put(
        &self,
        _body: &serde_json::Value,
    ) -> core::result::Result<bool, TransportError> {
        Ok(false)
    }

    /// The server's file store, when it is reached in a way that can carry files.
    fn files(&self) -> Option<&dyn FileStore> {
        None
    }
}
