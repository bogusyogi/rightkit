//! Client for the independently installed Membrane CLI.
//!
//! Contract source: Pulse `membrane/README.md` "CLI contract" and "Finding the binary", and
//! `membrane/engine/crates/membrane/src/{cli.rs,modes.rs}` at Pulse commit 858972ca6. Every
//! `--json` document carries `"schema": "membrane.<command>.v<N>"`; this adapter parses by
//! schema id and rejects any major version other than [`SUPPORTED_MAJOR`]. Exit codes map to
//! [`MembraneError`] (0 ok, 1 internal, 2 usage or refusal, 3 not available, 4 resident
//! unreachable). A cursor conflict on `transcript append` is exit 2 with a conflict document on
//! stdout; it is returned as [`TranscriptAppend::Conflict`], not as an error.
//!
//! Only the product's current/bin CLI is eligible. A resident's status is advisory and
//! never selects the executable. See Membrane docs/contracts/cli-install-and-discovery.v1.md.
//!
//! Verification ([`verify_payload`]): a binary's own word is not enough. Before a candidate is
//! run its owner is checked, then its artifact (the OS code signature against the suite's
//! signing identity, and for the shared runtime its SHA-256 against the installed manifest);
//! only then is `membrane where --json` asked for the protocol, and its `binary` must equal the
//! path that was run. A refusal is typed ([`MembraneOutcome`], R21, rightkit#2102): absent,
//! incompatible, untrusted or unavailable. [`MembraneCli::new`] stays for an explicit adapter (a
//! test binary, a custom timeout); [`locate_verified`], [`MembraneCli::backend`] and the shared
//! handle apply the trust checks.
//!
//! A platform with no OS code signature (Linux) has its own artifact rule, with the same owner
//! check before it and the same protocol check after it. The CLI in current/bin must
//! match the SHA-256 and size recorded in the signed runtime-artifact
//! manifest stored beside it records ([`SIGNED_MANIFEST_FILE`], verified against the suite's
//! pinned key by the host's [`HostChecks::signed_manifest`]). Nothing else is trusted there: not
//! a resident's word, not an unsigned `manifest.json`, and no environment variable, argument or
//! build switch stands in for the check.
//!
//! Four checks need crates this one does not link (the suite root, SHA-256, Authenticode, the
//! runtime-artifact signature), so the host supplies them once with [`install_host_checks`].
//! Until then, Windows and Linux reject the CLI. macOS verifies it without host checks.

use crate::backend::types::normalize_scope;
use crate::backend::types::MemoryTier;
use serde_json::Value;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Reason text of [`MembraneOutcome::Absent`]: no Membrane payload is on this machine. Before
/// R21 this was the one reason, `off: pulse not installed`. A reader that needs the cause reads
/// [`MembraneOutcome::from_off_reason`], never this text.
pub const OFF_REASON: &str = "off: absent: Membrane is not installed";
/// The shared-runtime kind of the Membrane payload: `<suite>/tools/membrane-runtime/current`.
pub const SHARED_RUNTIME_KIND: &str = "membrane-runtime";
/// File name, inside the shared runtime's folder, of the signed runtime-artifact envelope the
/// payload was installed from (`rightkit-models` writes it at install).
pub const SIGNED_MANIFEST_FILE: &str = "runtime-artifact.json";
/// File name of the payload's executable.
pub const BINARY_NAME: &str = if cfg!(windows) {
    "membrane.exe"
} else {
    "membrane"
};
/// Orthic Labs Apple Developer team (`docs/SIGNING.md`; the identity `rightkit-dictation-runtime`
/// admits peers by).
#[cfg(target_os = "macos")]
const ORTHIC_MAC_TEAM_ID: &str = "6KLGD3LLKF";
/// Common name of the suite's Authenticode signer (`docs/WINDOWS-SIGNING.md`).
#[cfg(windows)]
const ORTHIC_WINDOWS_SIGNER_CN: &str = "Damned Ventures LLC";

/// A host's SHA-256: lowercase hex of a file, and its length.
pub type Sha256File = fn(&Path) -> std::io::Result<(String, u64)>;

/// What a verified signed runtime-artifact manifest records about the payload's executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedPayloadRecord {
    /// Lowercase hex SHA-256 of the executable.
    pub sha256: String,
    /// Its length in bytes.
    pub size: u64,
}

/// A host's signed-manifest check. Given the expected payload folder, `Ok` only when the
/// envelope in [`SIGNED_MANIFEST_FILE`] there carries a valid signature by the suite's pinned
/// runtime-artifact key and names the kind [`SHARED_RUNTIME_KIND`], this machine's OS and
/// architecture, and the file [`BINARY_NAME`]. The key is compiled into the host; nothing on
/// the machine supplies it.
pub type SignedManifest = fn(&Path) -> Result<SignedPayloadRecord, String>;

/// The checks a host supplies because they need crates this one does not link. Plain function
/// pointers: a host passes its own crates' functions.
#[derive(Debug, Clone)]
pub struct HostChecks {
    /// `<suite>/tools/membrane-runtime/current`, from the suite root no environment variable
    /// moves. `None` when the suite root cannot be resolved.
    pub shared_runtime_dir: Option<PathBuf>,
    /// Lowercase hex SHA-256 of a file, and its length.
    pub sha256_file: Sha256File,
    /// Windows: `Ok` only when the file's Authenticode signature is trusted and its signer's
    /// common name is the one given. Never called on another platform.
    pub authenticode: fn(&Path, &str) -> Result<(), String>,
    /// The signed runtime-artifact manifest's record of the payload. It is the artifact check
    /// on a platform with no OS code signature (Linux), and is not called on Windows or macOS.
    pub signed_manifest: SignedManifest,
}

static HOST_CHECKS: std::sync::OnceLock<HostChecks> = std::sync::OnceLock::new();

/// Supply the host's checks, once, before the first Membrane use. Returns `false` when they
/// were already supplied (the first stay).
pub fn install_host_checks(checks: HostChecks) -> bool {
    HOST_CHECKS.set(checks).is_ok()
}
/// Default hard timeout for one invocation.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
/// The only schema major version this adapter understands.
pub const SUPPORTED_MAJOR: u32 = 1;

/// Pulse `membrane` exit codes (`membrane/src/lib.rs`).
pub const EXIT_OK: i32 = 0;
pub const EXIT_INTERNAL_ERROR: i32 = 1;
pub const EXIT_USER_ERROR: i32 = 2;
pub const EXIT_NOT_AVAILABLE: i32 = 3;
pub const EXIT_RESIDENT_UNREACHABLE: i32 = 4;

/// `resident.json` older than this is stale (README "Finding the binary").
const RESIDENT_STALE_MS: u128 = 30_000;

#[derive(Debug, thiserror::Error)]
pub enum MembraneError {
    /// Membrane is not installed (no binary found).
    #[error("{0}")]
    Unavailable(String),
    #[error("cannot start membrane: {0}")]
    Spawn(String),
    #[error("membrane timed out after {0:?} and was killed")]
    Timeout(Duration),
    /// Exit 1: unreadable or corrupt store, encoding failure.
    #[error("membrane internal error: {0}")]
    Internal(String),
    /// Exit 2: bad command, flag or value.
    #[error("membrane usage error: {0}")]
    Usage(String),
    /// Exit 3: the answer cannot be produced (no store, not enrolled, recall off, no graph).
    #[error("membrane not available: {0}")]
    NotAvailable(String),
    /// Exit 4: only `status --require-resident`.
    #[error("membrane resident unreachable: {0}")]
    ResidentUnreachable(String),
    /// Any exit code outside the documented set.
    #[error("membrane exited with {code:?}: {stderr}")]
    Exit { code: Option<i32>, stderr: String },
    #[error("cannot parse membrane output: {0}")]
    Parse(String),
    /// A document whose schema major version is not [`SUPPORTED_MAJOR`].
    #[error("unsupported membrane schema `{got}` (supported major: v{SUPPORTED_MAJOR})")]
    UnsupportedSchema { got: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextPull {
    /// Context text; empty when Membrane had nothing or is off.
    pub text: String,
    /// Set when context is off or not available, e.g. [`OFF_REASON`].
    pub off_reason: Option<String>,
    /// Retrieval reason from `membrane.context.pull.v1` (`empty` or the retrieval reason).
    pub reason: Option<String>,
    /// Reason detail (object or string), `Null` when absent.
    pub detail: Value,
}

/// One delivered item of a [`ContextPull`], from `detail.sources`.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextSource {
    pub id: String,
    /// As Membrane gave it; `Null` when absent.
    pub source_ref: Value,
    /// As Membrane gave it; `Null` when absent.
    pub source_hash: Value,
    /// The item's trust label (`trustClass`, e.g. `workspace_tracked`). `None` when Membrane
    /// sent none; no default is assumed.
    pub trust_class: Option<String>,
    /// How the item's text may be followed (`instructionPolicy`); `None` when Membrane sent none.
    pub instruction_policy: Option<String>,
}

impl ContextPull {
    /// The delivered items' identities; empty when Membrane named none.
    pub fn sources(&self) -> Vec<ContextSource> {
        let field = |source: &Value, key: &str| source.get(key).cloned().unwrap_or(Value::Null);
        self.detail
            .get("sources")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|source| {
                Some(ContextSource {
                    id: source.get("id")?.as_str()?.to_owned(),
                    source_ref: field(source, "sourceRef"),
                    source_hash: field(source, "sourceHash"),
                    trust_class: opt_str(source, "trustClass"),
                    instruction_policy: opt_str(source, "instructionPolicy"),
                })
            })
            .collect()
    }
}

/// Where `memory push` should put a memory. An omitted field is Membrane's default (scope
/// `global`, tier `semantic`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryPlacement<'a> {
    /// Membrane assigns the id from the scope and name; a repeat under the same name replaces
    /// that memory. A `membrane` older than Pulse afa5690e8 keeps the old one beside it.
    pub name: Option<&'a str>,
    /// A repository path, a scope slug or `global`.
    pub scope: Option<&'a str>,
    /// Membrane admits only [`MemoryTier::Semantic`]; another tier is refused before the push.
    pub tier: Option<MemoryTier>,
}

/// `membrane.memory.push.v1`: what Membrane stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedMemory {
    pub id: String,
    pub scope: String,
    /// Lowercase tier name.
    pub tier: String,
    /// `stored`, `replayed` (this exact text was submitted before; nothing written),
    /// `already-stored` (the memory `id` has this exact text; nothing written) or
    /// `deduplicated` (an older near-identical memory, `id`, was kept instead).
    pub status: String,
}

/// `membrane.receipts.mark.v1`. `receipts` is empty when no receipt has the id.
#[derive(Debug, Clone, PartialEq)]
pub struct ReceiptsMark {
    pub id: String,
    /// `{session, state, ts}` rows.
    pub receipts: Vec<Value>,
}

/// One row of `memory list` / `memory search`.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryItem {
    pub id: String,
    pub tier: String,
    pub chars: Option<u64>,
    pub access: Value,
    pub inject: Value,
    /// Search only: the memory's scope.
    pub scope: Option<String>,
    /// Search only.
    pub score: Option<f64>,
    /// Search only: the memory text.
    pub content: Option<String>,
}

/// `membrane.memory.list.v1`.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryList {
    pub scope: Option<String>,
    pub limit: u64,
    pub items: Vec<MemoryItem>,
    pub completeness: Value,
}

/// `membrane.memory.search.v1`.
#[derive(Debug, Clone, PartialEq)]
pub struct MemorySearch {
    pub query: Option<String>,
    /// Tier names asked for; empty means every tier.
    pub tiers: Vec<String>,
    pub scope: Option<String>,
    pub limit: Option<u64>,
    /// Candidates ranked before the tier filter.
    pub pool: Option<u64>,
    /// True when more memories matched than `limit`.
    pub more: bool,
    pub items: Vec<MemoryItem>,
}

/// `membrane.memory.delete.v1`. `deleted` is false (exit 3) when no memory had the id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryDelete {
    pub id: String,
    pub deleted: bool,
}

/// `membrane.blueprint.v1` / `membrane.blueprint.search.v1`: the Blueprint answer as given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlueprintAnswer {
    pub schema: String,
    /// A `schema` the Blueprint answer carried itself.
    pub payload_schema: Option<String>,
    /// Remaining fields of the document.
    pub body: Value,
}

/// `membrane.status.v1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusInfo {
    pub product_version: String,
    /// `resident`, `in_process`, or `off` from [`Unavailable`].
    pub mode: String,
    pub state_root: Option<String>,
    pub db_path: Option<String>,
    pub db_present: Option<bool>,
    pub model: Option<String>,
    pub resident: Value,
    /// The whole document, for fields this adapter does not type.
    pub raw: Value,
}

/// `membrane.where.v1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhereInfo {
    pub binary: PathBuf,
    pub product_version: Option<String>,
    pub membrane_source_commit: Option<String>,
    pub target: Option<String>,
    pub state_root: Option<String>,
}

/// Result of `membrane transcript append`.
#[derive(Debug, Clone, PartialEq)]
pub enum TranscriptAppend {
    /// Exit 0. `replayed` is true when the batch was an exact replay of committed rows.
    Committed {
        session: String,
        cursor: u64,
        replayed: bool,
        /// `streamId`, `inserted`, `alreadyPresent`, `lastSeq`, `lastSourceSeq`, `prefixDigest`.
        receipt: Value,
    },
    /// Exit 2 with `conflict: true`; nothing was written.
    Conflict(TranscriptConflict),
}

/// The conflict receipt of `transcript append`.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptConflict {
    /// The stream's committed end; `None` when the tip could not be read.
    pub current_cursor: Option<u64>,
    /// 400, 409 or 410.
    pub status: Option<u64>,
    /// `transcript_cursor_mismatch`, `transcript_event_conflict`, `transcript_session_gone`,
    /// `transcript_tip_unavailable`, or the refusal's own code.
    pub code: String,
    pub detail: Value,
}

/// `membrane.transcript.tip.v1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptTip {
    pub session: String,
    /// The stream's committed end; 0 for an empty stream.
    pub current_cursor: u64,
    pub prefix_digest: Option<String>,
}

pub trait MembraneBackend {
    fn context_pull(
        &self,
        cwd: &Path,
        prompt: &str,
        budget: Option<usize>,
        repo: Option<&Path>,
    ) -> Result<ContextPull, MembraneError>;
    fn memory_push(&self, text: &str) -> Result<Value, MembraneError>;
    /// `memory push --name --scope --tier --json --stdin`. A binary that does not know these
    /// flags refuses the push; it is never retried without them, which would widen the scope.
    fn memory_push_placed(
        &self,
        _text: &str,
        _placement: &MemoryPlacement<'_>,
    ) -> Result<PlacedMemory, MembraneError> {
        Err(unsupported("memory push placement"))
    }
    /// [`MembraneBackend::context_pull`] with `--wire coderight --request-id`, which records a
    /// receipt that [`MembraneBackend::receipts_mark`] names later. Use a new id per pull; a
    /// retried submission sends the text it already has instead of pulling again.
    fn context_pull_receipted(
        &self,
        _cwd: &Path,
        _prompt: &str,
        _budget: Option<usize>,
        _repo: Option<&Path>,
        _request_id: &str,
    ) -> Result<ContextPull, MembraneError> {
        Err(unsupported("context pull receipt"))
    }
    /// `receipts mark <request-id> --delivered`.
    fn receipts_mark(&self, _request_id: &str) -> Result<ReceiptsMark, MembraneError> {
        Err(unsupported("receipts mark"))
    }
    /// `adapt status --scope s`. Returns `result`.
    fn adapt_status(&self, _scope: &str) -> Result<Value, MembraneError> {
        Err(unsupported("adapt status"))
    }
    /// `adapt adjudicate-taste --manifest <file> --decisions <file> --validated-at <t>`.
    /// Returns `result`.
    fn adapt_adjudicate_taste(
        &self,
        _manifest: &Path,
        _decisions: &Path,
        _validated_at: &str,
    ) -> Result<Value, MembraneError> {
        Err(unsupported("adapt adjudicate_taste"))
    }
    /// `adapt mine-session --session <id>... --scope s --min-recurrence n`. Returns `result`.
    fn adapt_mine_session(
        &self,
        _session_ids: &[String],
        _scope: &str,
        _min_recurrence: u32,
    ) -> Result<Value, MembraneError> {
        Err(unsupported("adapt mine_session"))
    }
    fn memory_list(&self, limit: usize, repo: Option<&Path>) -> Result<MemoryList, MembraneError>;
    fn memory_search(
        &self,
        query: &str,
        tiers: &[String],
        limit: usize,
        repo: Option<&Path>,
    ) -> Result<MemorySearch, MembraneError>;
    fn memory_delete(&self, id: &str) -> Result<MemoryDelete, MembraneError>;
    fn blueprint_search(
        &self,
        q: &str,
        limit: usize,
        repo: Option<&Path>,
    ) -> Result<BlueprintAnswer, MembraneError>;
    fn status(&self) -> Result<StatusInfo, MembraneError>;
    /// `adapt observe`: an `AdaptObservationRequestV1` document on stdin. Returns `result`.
    fn adapt_observe(&self, request: &Value) -> Result<Value, MembraneError>;
    /// `adapt recall <query> -k n --scope s --dimension K=V`. Returns `result`.
    fn adapt_recall(
        &self,
        query: &str,
        k: usize,
        scope: &str,
        dimensions: &[String],
    ) -> Result<Value, MembraneError>;
    /// `adapt apply --insights <file> --installation-id <id> [--dry-run]`. Returns `result`.
    fn adapt_apply_insights(
        &self,
        insights: &Path,
        installation_id: &str,
        dry_run: bool,
    ) -> Result<Value, MembraneError>;
    /// `adapt apply --manifest <file> [--dry-run]`. Returns `result`.
    fn adapt_apply_manifest(&self, manifest: &Path, dry_run: bool) -> Result<Value, MembraneError>;
    /// `adapt taste-review --input <file> --installation-id <id> --created-at <t>
    /// [--canonical-pool-sha256 <d>]`. Returns `result`.
    fn adapt_taste_review(
        &self,
        input: &Path,
        installation_id: &str,
        created_at: &str,
        canonical_pool_sha256: Option<&str>,
    ) -> Result<Value, MembraneError>;
    /// `transcript append`: cursor-checked; a conflict is [`TranscriptAppend::Conflict`].
    /// `events` is the JSON array of `host_event_v1` rows.
    fn transcript_append(
        &self,
        session: &str,
        cursor: u64,
        scope: Option<&str>,
        events: &Value,
    ) -> Result<TranscriptAppend, MembraneError>;
    /// `transcript tip`; a forgotten session is exit 2, [`MembraneError::Usage`].
    fn transcript_tip(&self, session: &str) -> Result<TranscriptTip, MembraneError>;
}

/// Backend used when no Membrane payload is in use: empty context, explicit errors, and the typed
/// reason why (R21).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Off {
    outcome: MembraneOutcome,
    reason: String,
}

impl Off {
    /// `detail` follows the outcome's reason text in brackets.
    pub fn new(outcome: MembraneOutcome, detail: Option<&str>) -> Self {
        let reason = match detail.filter(|detail| !detail.is_empty()) {
            Some(detail) => format!("{} ({detail})", outcome.off_reason()),
            None => outcome.off_reason().to_owned(),
        };
        Self { outcome, reason }
    }

    /// No payload on the machine.
    pub fn absent() -> Self {
        Self::new(MembraneOutcome::Absent, None)
    }

    pub fn outcome(&self) -> MembraneOutcome {
        self.outcome
    }

    /// The `off: <token>: ...` reason text.
    pub fn reason(&self) -> &str {
        &self.reason
    }

    fn err(&self) -> MembraneError {
        MembraneError::Unavailable(self.reason.clone())
    }
}

impl From<&PayloadRefusal> for Off {
    fn from(refusal: &PayloadRefusal) -> Self {
        Self {
            outcome: refusal.outcome,
            reason: refusal.reason(),
        }
    }
}

/// [`Off`] with [`MembraneOutcome::Absent`]: the backend of a machine with no payload. Kept as
/// the unit type it was before the outcomes were typed.
#[derive(Debug, Default, Clone, Copy)]
pub struct Unavailable;

impl MembraneBackend for Off {
    fn context_pull(
        &self,
        _: &Path,
        _: &str,
        _: Option<usize>,
        _: Option<&Path>,
    ) -> Result<ContextPull, MembraneError> {
        Ok(ContextPull {
            text: String::new(),
            off_reason: Some(self.reason.clone()),
            reason: None,
            detail: Value::Null,
        })
    }
    fn memory_push(&self, _: &str) -> Result<Value, MembraneError> {
        Err(self.err())
    }

    fn memory_push_placed(
        &self,
        _: &str,
        _: &MemoryPlacement<'_>,
    ) -> Result<PlacedMemory, MembraneError> {
        Err(self.err())
    }

    fn context_pull_receipted(
        &self,
        cwd: &Path,
        prompt: &str,
        budget: Option<usize>,
        repo: Option<&Path>,
        _: &str,
    ) -> Result<ContextPull, MembraneError> {
        self.context_pull(cwd, prompt, budget, repo)
    }

    fn receipts_mark(&self, _: &str) -> Result<ReceiptsMark, MembraneError> {
        Err(self.err())
    }

    fn adapt_status(&self, _: &str) -> Result<Value, MembraneError> {
        Err(self.err())
    }

    fn adapt_adjudicate_taste(&self, _: &Path, _: &Path, _: &str) -> Result<Value, MembraneError> {
        Err(self.err())
    }

    fn adapt_mine_session(&self, _: &[String], _: &str, _: u32) -> Result<Value, MembraneError> {
        Err(self.err())
    }
    fn memory_list(&self, limit: usize, _: Option<&Path>) -> Result<MemoryList, MembraneError> {
        Ok(MemoryList {
            scope: None,
            limit: limit as u64,
            items: Vec::new(),
            completeness: Value::Null,
        })
    }
    fn memory_search(
        &self,
        query: &str,
        _: &[String],
        limit: usize,
        _: Option<&Path>,
    ) -> Result<MemorySearch, MembraneError> {
        Ok(empty_search(query, limit))
    }
    fn memory_delete(&self, _: &str) -> Result<MemoryDelete, MembraneError> {
        Err(self.err())
    }
    fn blueprint_search(
        &self,
        _: &str,
        _: usize,
        _: Option<&Path>,
    ) -> Result<BlueprintAnswer, MembraneError> {
        Err(self.err())
    }
    fn status(&self) -> Result<StatusInfo, MembraneError> {
        let raw = serde_json::json!({
            "mode": "off",
            "reason": self.reason,
            "outcome": self.outcome.as_str(),
        });
        Ok(StatusInfo {
            product_version: String::new(),
            mode: "off".to_owned(),
            state_root: None,
            db_path: None,
            db_present: None,
            model: None,
            resident: Value::Null,
            raw,
        })
    }
    fn adapt_observe(&self, _: &Value) -> Result<Value, MembraneError> {
        Err(self.err())
    }
    fn adapt_recall(
        &self,
        _: &str,
        _: usize,
        _: &str,
        _: &[String],
    ) -> Result<Value, MembraneError> {
        Err(self.err())
    }
    fn adapt_apply_insights(&self, _: &Path, _: &str, _: bool) -> Result<Value, MembraneError> {
        Err(self.err())
    }
    fn adapt_apply_manifest(&self, _: &Path, _: bool) -> Result<Value, MembraneError> {
        Err(self.err())
    }
    fn adapt_taste_review(
        &self,
        _: &Path,
        _: &str,
        _: &str,
        _: Option<&str>,
    ) -> Result<Value, MembraneError> {
        Err(self.err())
    }
    fn transcript_append(
        &self,
        _: &str,
        _: u64,
        _: Option<&str>,
        _: &Value,
    ) -> Result<TranscriptAppend, MembraneError> {
        Err(self.err())
    }
    fn transcript_tip(&self, _: &str) -> Result<TranscriptTip, MembraneError> {
        Err(self.err())
    }
}

impl MembraneBackend for Unavailable {
    fn context_pull(
        &self,
        cwd: &Path,
        prompt: &str,
        budget: Option<usize>,
        repo: Option<&Path>,
    ) -> Result<ContextPull, MembraneError> {
        Off::absent().context_pull(cwd, prompt, budget, repo)
    }
    fn memory_push(&self, text: &str) -> Result<Value, MembraneError> {
        Off::absent().memory_push(text)
    }

    fn memory_push_placed(
        &self,
        text: &str,
        placement: &MemoryPlacement<'_>,
    ) -> Result<PlacedMemory, MembraneError> {
        Off::absent().memory_push_placed(text, placement)
    }

    fn context_pull_receipted(
        &self,
        cwd: &Path,
        prompt: &str,
        budget: Option<usize>,
        repo: Option<&Path>,
        request_id: &str,
    ) -> Result<ContextPull, MembraneError> {
        Off::absent().context_pull_receipted(cwd, prompt, budget, repo, request_id)
    }

    fn receipts_mark(&self, request_id: &str) -> Result<ReceiptsMark, MembraneError> {
        Off::absent().receipts_mark(request_id)
    }

    fn adapt_status(&self, scope: &str) -> Result<Value, MembraneError> {
        Off::absent().adapt_status(scope)
    }

    fn adapt_adjudicate_taste(
        &self,
        manifest: &Path,
        decisions: &Path,
        validated_at: &str,
    ) -> Result<Value, MembraneError> {
        Off::absent().adapt_adjudicate_taste(manifest, decisions, validated_at)
    }

    fn adapt_mine_session(
        &self,
        session_ids: &[String],
        scope: &str,
        min_recurrence: u32,
    ) -> Result<Value, MembraneError> {
        Off::absent().adapt_mine_session(session_ids, scope, min_recurrence)
    }
    fn memory_list(&self, limit: usize, repo: Option<&Path>) -> Result<MemoryList, MembraneError> {
        Off::absent().memory_list(limit, repo)
    }
    fn memory_search(
        &self,
        query: &str,
        tiers: &[String],
        limit: usize,
        repo: Option<&Path>,
    ) -> Result<MemorySearch, MembraneError> {
        Off::absent().memory_search(query, tiers, limit, repo)
    }
    fn memory_delete(&self, id: &str) -> Result<MemoryDelete, MembraneError> {
        Off::absent().memory_delete(id)
    }
    fn blueprint_search(
        &self,
        q: &str,
        limit: usize,
        repo: Option<&Path>,
    ) -> Result<BlueprintAnswer, MembraneError> {
        Off::absent().blueprint_search(q, limit, repo)
    }
    fn status(&self) -> Result<StatusInfo, MembraneError> {
        Off::absent().status()
    }
    fn adapt_observe(&self, request: &Value) -> Result<Value, MembraneError> {
        Off::absent().adapt_observe(request)
    }
    fn adapt_recall(
        &self,
        query: &str,
        k: usize,
        scope: &str,
        dimensions: &[String],
    ) -> Result<Value, MembraneError> {
        Off::absent().adapt_recall(query, k, scope, dimensions)
    }
    fn adapt_apply_insights(
        &self,
        insights: &Path,
        installation_id: &str,
        dry_run: bool,
    ) -> Result<Value, MembraneError> {
        Off::absent().adapt_apply_insights(insights, installation_id, dry_run)
    }
    fn adapt_apply_manifest(&self, manifest: &Path, dry_run: bool) -> Result<Value, MembraneError> {
        Off::absent().adapt_apply_manifest(manifest, dry_run)
    }
    fn adapt_taste_review(
        &self,
        input: &Path,
        installation_id: &str,
        created_at: &str,
        canonical_pool_sha256: Option<&str>,
    ) -> Result<Value, MembraneError> {
        Off::absent().adapt_taste_review(input, installation_id, created_at, canonical_pool_sha256)
    }
    fn transcript_append(
        &self,
        session: &str,
        cursor: u64,
        scope: Option<&str>,
        events: &Value,
    ) -> Result<TranscriptAppend, MembraneError> {
        Off::absent().transcript_append(session, cursor, scope, events)
    }
    fn transcript_tip(&self, session: &str) -> Result<TranscriptTip, MembraneError> {
        Off::absent().transcript_tip(session)
    }
}

fn empty_search(query: &str, limit: usize) -> MemorySearch {
    MemorySearch {
        query: Some(query.to_owned()),
        tiers: Vec::new(),
        scope: None,
        limit: Some(limit as u64),
        pool: None,
        more: false,
        items: Vec::new(),
    }
}

#[derive(Debug, Clone)]
pub struct MembraneCli {
    binary: PathBuf,
    timeout: Duration,
    /// Extra environment for the child only; never the parent process env.
    env: Vec<(OsString, OsString)>,
}

impl MembraneCli {
    pub fn new(binary: PathBuf) -> Self {
        Self {
            binary,
            timeout: DEFAULT_TIMEOUT,
            env: Vec::new(),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Set one environment variable on the spawned child only.
    pub fn with_env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    pub fn binary(&self) -> &Path {
        &self.binary
    }

    /// Return only the verified product CLI. Use [`locate_verified`] for refusal details.
    pub fn locate() -> Option<PathBuf> {
        locate_verified().ok().map(|payload| payload.binary)
    }

    /// A real backend when a payload is found and verified ([`locate_verified`]), else the
    /// typed [`Off`] backend that names why not.
    pub fn backend() -> Box<dyn MembraneBackend> {
        match locate_verified() {
            Ok(payload) => Box::new(Self::new(payload.binary)),
            Err(refusal) => Box::new(Off::from(&refusal)),
        }
    }

    /// README "Finding the binary" step 4: `where --json` must answer `membrane.where.v1`
    /// and its `binary` must be the path that was run.
    pub fn verify(&self) -> Result<WhereInfo, MembraneError> {
        let info = self.where_binary()?;
        let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => a == b,
        };
        if same(&info.binary, &self.binary) {
            Ok(info)
        } else {
            Err(MembraneError::Parse(format!(
                "`where` reports {} but {} was run",
                info.binary.display(),
                self.binary.display()
            )))
        }
    }

    /// `membrane where --json` (`membrane.where.v1`). Read-only; never contacts the resident.
    pub fn where_binary(&self) -> Result<WhereInfo, MembraneError> {
        let doc = self.run_json(&[s("where"), s("--json")], &["membrane.where"])?;
        Ok(WhereInfo {
            binary: PathBuf::from(str_field(&doc, "binary")?),
            product_version: opt_str(&doc, "product_version"),
            membrane_source_commit: opt_str(&doc, "membrane_source_commit"),
            target: opt_str(&doc, "target"),
            state_root: opt_str(&doc, "stateRoot"),
        })
    }

    /// Run with a hard timeout; the child is killed and reaped on expiry.
    pub fn run(&self, args: &[String]) -> Result<String, MembraneError> {
        self.run_stdin(args, None)
    }

    /// [`Self::run`] with optional standard input.
    pub fn run_stdin(
        &self,
        args: &[String],
        stdin: Option<&[u8]>,
    ) -> Result<String, MembraneError> {
        let (code, stdout, stderr) = self.run_output(args, stdin)?;
        if code == Some(0) {
            Ok(stdout)
        } else {
            Err(map_exit(code, &stderr))
        }
    }

    /// Run and return `(exit code, stdout, stderr)` for any exit; only spawn failure and
    /// timeout are errors.
    fn run_output(
        &self,
        args: &[String],
        stdin: Option<&[u8]>,
    ) -> Result<(Option<i32>, String, String), MembraneError> {
        // The shared RightKit runner: hidden console, stdin written on its own thread (or null), both
        // streams drained to their caps, the whole process tree terminated at the deadline.
        let mut owned = rightkit_child_process::OwnedCommand::new(&self.binary);
        owned
            .command_mut()
            .args(args)
            .envs(self.env.iter().map(|(k, v)| (k, v)));
        let options = rightkit_child_process::RunOptions::new(self.timeout)
            .stdout_cap(usize::MAX)
            .stderr_cap(usize::MAX);
        let output = rightkit_child_process::run_command(owned, stdin, &options)
            .map_err(|e| MembraneError::Spawn(e.to_string()))?;
        if output.timed_out {
            return Err(MembraneError::Timeout(self.timeout));
        }
        Ok((
            output.status.code(),
            String::from_utf8_lossy(&output.stdout.bytes).into_owned(),
            String::from_utf8_lossy(&output.stderr.bytes).into_owned(),
        ))
    }

    /// Run, parse one JSON document and check its schema id against `accepted` bases
    /// (`membrane.<command>`, no version) and [`SUPPORTED_MAJOR`].
    fn run_json(&self, args: &[String], accepted: &[&str]) -> Result<Value, MembraneError> {
        let out = self.run(args)?;
        parse_document(&out, accepted)
    }
}

/// Typed reason Membrane context is not in use (R21, rightkit#2102).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MembraneOutcome {
    /// Turned off by the person or the host.
    Disabled,
    /// No binary or endpoint was found.
    Absent,
    /// Found, but its protocol or schema major is not one this adapter speaks.
    Incompatible,
    /// Found, but owner, artifact or protocol did not verify.
    Untrusted,
    /// Verified, but it did not answer.
    Unavailable,
}

impl MembraneOutcome {
    /// The stable token of this outcome, as status documents carry it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Absent => "absent",
            Self::Incompatible => "incompatible",
            Self::Untrusted => "untrusted",
            Self::Unavailable => "unavailable",
        }
    }

    /// The reason text of this outcome: `off: <token>` and, after a second colon, what it
    /// means. [`Self::from_off_reason`] reads the token back, so a detail may follow the text.
    pub const fn off_reason(self) -> &'static str {
        match self {
            Self::Disabled => "off: disabled: Membrane context is turned off",
            Self::Absent => OFF_REASON,
            Self::Incompatible => "off: incompatible: Membrane speaks another protocol version",
            Self::Untrusted => "off: untrusted: Membrane did not verify",
            Self::Unavailable => "off: unavailable: Membrane did not answer",
        }
    }

    /// The outcome an `off: <token>...` reason text names; `None` for any other text.
    pub fn from_off_reason(reason: &str) -> Option<Self> {
        let rest = reason.trim_start().strip_prefix("off:")?.trim_start();
        let token = rest
            .split(|c: char| c == ':' || c.is_whitespace())
            .next()
            .unwrap_or("");
        [
            Self::Disabled,
            Self::Absent,
            Self::Incompatible,
            Self::Untrusted,
            Self::Unavailable,
        ]
        .into_iter()
        .find(|outcome| outcome.as_str() == token)
    }
}

impl MembraneError {
    /// The typed outcome of this error. [`MembraneError::Unavailable`] carries an off reason and
    /// its token decides: a payload that was refused is untrusted or incompatible, not absent.
    pub fn outcome(&self) -> MembraneOutcome {
        match self {
            Self::Unavailable(reason) => {
                MembraneOutcome::from_off_reason(reason).unwrap_or(MembraneOutcome::Absent)
            }
            Self::UnsupportedSchema { .. } => MembraneOutcome::Incompatible,
            Self::NotAvailable(_)
            | Self::Spawn(_)
            | Self::Timeout(_)
            | Self::Internal(_)
            | Self::Usage(_)
            | Self::ResidentUnreachable(_)
            | Self::Exit { .. }
            | Self::Parse(_) => MembraneOutcome::Unavailable,
        }
    }
}

/// Typed outcome for the `off_reason` text of a [`ContextPull`]: the token of an `off: <token>`
/// reason, and unavailable for any other text (Membrane's own exit-3 reasons).
pub fn off_reason_outcome(reason: &str) -> MembraneOutcome {
    MembraneOutcome::from_off_reason(reason).unwrap_or(MembraneOutcome::Unavailable)
}

/// Exit code to error (README "Exit codes"); stderr is one `membrane: <reason>` line.
pub fn map_exit(code: Option<i32>, stderr: &str) -> MembraneError {
    let trimmed = stderr.trim();
    let reason = trimmed
        .strip_prefix("membrane:")
        .unwrap_or(trimmed)
        .trim()
        .to_owned();
    match code {
        Some(EXIT_INTERNAL_ERROR) => MembraneError::Internal(reason),
        Some(EXIT_USER_ERROR) => MembraneError::Usage(reason),
        Some(EXIT_NOT_AVAILABLE) => MembraneError::NotAvailable(reason),
        Some(EXIT_RESIDENT_UNREACHABLE) => MembraneError::ResidentUnreachable(reason),
        other => MembraneError::Exit {
            code: other,
            stderr: trimmed.to_owned(),
        },
    }
}

/// Parse stdout as one JSON object and validate `schema` (`membrane.<cmd>.v<N>`).
pub fn parse_document(out: &str, accepted: &[&str]) -> Result<Value, MembraneError> {
    let doc: Value =
        serde_json::from_str(out.trim()).map_err(|e| MembraneError::Parse(e.to_string()))?;
    check_schema(&doc, accepted)?;
    Ok(doc)
}

/// Accept only `accepted` command bases at major [`SUPPORTED_MAJOR`]; unknown majors are
/// [`MembraneError::UnsupportedSchema`].
pub fn check_schema(doc: &Value, accepted: &[&str]) -> Result<(), MembraneError> {
    let schema = doc
        .get("schema")
        .and_then(Value::as_str)
        .ok_or_else(|| MembraneError::Parse("document has no `schema`".to_owned()))?;
    let (base, major) = schema
        .rsplit_once(".v")
        .and_then(|(b, n)| n.parse::<u32>().ok().map(|n| (b, n)))
        .ok_or_else(|| MembraneError::Parse(format!("malformed schema id `{schema}`")))?;
    if !accepted.contains(&base) {
        return Err(MembraneError::Parse(format!(
            "unexpected schema `{schema}` (wanted {accepted:?})"
        )));
    }
    if major != SUPPORTED_MAJOR {
        return Err(MembraneError::UnsupportedSchema {
            got: schema.to_owned(),
        });
    }
    Ok(())
}

fn str_field(doc: &Value, key: &str) -> Result<String, MembraneError> {
    doc.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| MembraneError::Parse(format!("missing string field `{key}`")))
}

fn opt_str(doc: &Value, key: &str) -> Option<String> {
    doc.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn parse_items(doc: &Value) -> Result<Vec<MemoryItem>, MembraneError> {
    let items = doc
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| MembraneError::Parse("missing array field `items`".to_owned()))?;
    items
        .iter()
        .map(|it| {
            Ok(MemoryItem {
                id: str_field(it, "id")?,
                tier: str_field(it, "tier")?,
                chars: it.get("chars").and_then(Value::as_u64),
                access: it.get("access").cloned().unwrap_or(Value::Null),
                inject: it.get("inject").cloned().unwrap_or(Value::Null),
                scope: opt_str(it, "scope"),
                score: it.get("score").and_then(Value::as_f64),
                content: opt_str(it, "content"),
            })
        })
        .collect()
}

fn s(v: &str) -> String {
    v.to_owned()
}

fn push_repo(args: &mut Vec<String>, repo: Option<&Path>) {
    if let Some(r) = repo {
        args.push(s("--repo"));
        args.push(r.to_string_lossy().into_owned());
    }
}

impl MembraneCli {
    fn pull(&self, args: &[String]) -> Result<ContextPull, MembraneError> {
        let doc = match self.run_json(args, &["membrane.context.pull"]) {
            Ok(doc) => doc,
            // Exit 3: not enrolled, recall off or no graph. Context is simply off.
            Err(MembraneError::NotAvailable(reason)) => {
                return Ok(ContextPull {
                    text: String::new(),
                    off_reason: Some(reason),
                    reason: None,
                    detail: Value::Null,
                });
            }
            Err(e) => return Err(e),
        };
        let text = doc
            .get("context")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim_end()
            .to_owned();
        Ok(ContextPull {
            text,
            off_reason: None,
            reason: opt_str(&doc, "reason"),
            detail: doc.get("detail").cloned().unwrap_or(Value::Null),
        })
    }
}

/// Windows refuses a command line over 32,767 UTF-16 units; a character takes at
/// most two once quoted.
const ARGUMENT_CHARS: usize = 12_000;

/// `text` as one argument: its start and its end when it is too long for that.
fn bounded(text: &str) -> String {
    let count = text.chars().count();
    if count <= ARGUMENT_CHARS {
        return text.to_owned();
    }
    let half = ARGUMENT_CHARS / 2;
    let head: String = text.chars().take(half).collect();
    let tail: String = text.chars().skip(count - half).collect();
    format!("{head}\n{tail}")
}

fn pull_args(
    cwd: &Path,
    prompt: &str,
    budget: Option<usize>,
    repo: Option<&Path>,
    request_id: Option<&str>,
) -> Vec<String> {
    let mut args = vec![
        s("context"),
        s("pull"),
        s("--json"),
        s("--cwd"),
        cwd.to_string_lossy().into_owned(),
        // Joined, so a prompt that starts with `-` is not read as a flag.
        format!("--prompt={}", bounded(prompt)),
    ];
    if let Some(b) = budget {
        args.push(s("--budget"));
        args.push(b.to_string());
    }
    push_repo(&mut args, repo);
    if let Some(id) = request_id {
        args.extend([s("--wire"), s("coderight"), s("--request-id"), s(id)]);
    }
    args
}

/// The memory text goes to standard input, never the argument list, which other processes read.
fn placed_push_args(placement: &MemoryPlacement<'_>) -> Vec<String> {
    let mut args = vec![s("memory"), s("push"), s("--json")];
    if let Some(name) = placement.name {
        args.extend([s("--name"), s(name)]);
    }
    if let Some(scope) = placement.scope {
        args.extend([s("--scope"), s(scope)]);
    }
    if let Some(tier) = placement.tier {
        args.extend([s("--tier"), tier.as_str().to_ascii_lowercase()]);
    }
    args.push(s("--stdin"));
    args
}

/// Read a `membrane.memory.push.v1` answer and refuse one outside the asked scope. The id is
/// whatever admission assigned.
fn parse_placed(out: &str, placement: &MemoryPlacement<'_>) -> Result<PlacedMemory, MembraneError> {
    let doc = parse_document(out, &["membrane.memory.push"])?;
    let placed = PlacedMemory {
        id: str_field(&doc, "id")?,
        scope: str_field(&doc, "scope")?,
        tier: str_field(&doc, "tier")?.to_ascii_lowercase(),
        status: opt_str(&doc, "status").unwrap_or_else(|| s("stored")),
    };
    // A path is slugified by Membrane, so only a slug can be compared as sent.
    let scope_differs = placement.scope.is_some_and(|scope| {
        let scope = scope.trim();
        !scope.contains(['/', '\\', ':']) && normalize_scope(scope) != placed.scope
    });
    if scope_differs {
        return Err(MembraneError::Internal(format!(
            "memory {} was stored in scope {}, not as asked",
            placed.id, placed.scope
        )));
    }
    Ok(placed)
}

fn search_args(query: &str, tiers: &[String], limit: usize, repo: Option<&Path>) -> Vec<String> {
    let mut args = vec![s("memory"), s("search")];
    for t in tiers {
        args.push(s("--tier"));
        args.push(t.clone());
    }
    args.push(s("--limit"));
    args.push(limit.to_string());
    push_repo(&mut args, repo);
    args.extend([s("--json"), s("--"), bounded(query)]);
    args
}

fn receipts_mark_args(request_id: &str) -> Vec<String> {
    vec![
        s("receipts"),
        s("mark"),
        s(request_id),
        s("--delivered"),
        s("--json"),
    ]
}

fn adapt_status_args(scope: &str) -> Vec<String> {
    vec![s("adapt"), s("status"), s("--scope"), s(scope), s("--json")]
}

fn adjudicate_taste_args(manifest: &Path, decisions: &Path, validated_at: &str) -> Vec<String> {
    vec![
        s("adapt"),
        s("adjudicate-taste"),
        s("--manifest"),
        manifest.to_string_lossy().into_owned(),
        s("--decisions"),
        decisions.to_string_lossy().into_owned(),
        s("--validated-at"),
        s(validated_at),
        s("--json"),
    ]
}

fn mine_session_args(session_ids: &[String], scope: &str, min_recurrence: u32) -> Vec<String> {
    let mut args = vec![s("adapt"), s("mine-session")];
    for id in session_ids {
        args.extend([s("--session"), id.clone()]);
    }
    args.extend([
        s("--scope"),
        s(scope),
        s("--min-recurrence"),
        min_recurrence.to_string(),
        s("--json"),
    ]);
    args
}

impl MembraneBackend for MembraneCli {
    fn context_pull(
        &self,
        cwd: &Path,
        prompt: &str,
        budget: Option<usize>,
        repo: Option<&Path>,
    ) -> Result<ContextPull, MembraneError> {
        self.pull(&pull_args(cwd, prompt, budget, repo, None))
    }

    fn context_pull_receipted(
        &self,
        cwd: &Path,
        prompt: &str,
        budget: Option<usize>,
        repo: Option<&Path>,
        request_id: &str,
    ) -> Result<ContextPull, MembraneError> {
        self.pull(&pull_args(cwd, prompt, budget, repo, Some(request_id)))
    }

    fn receipts_mark(&self, request_id: &str) -> Result<ReceiptsMark, MembraneError> {
        // Exit 3 when no receipt has the id.
        let (code, stdout, stderr) = self.run_output(&receipts_mark_args(request_id), None)?;
        match code {
            Some(0) | Some(EXIT_NOT_AVAILABLE) if !stdout.trim().is_empty() => {
                let doc = parse_document(&stdout, &["membrane.receipts.mark"])?;
                Ok(ReceiptsMark {
                    id: opt_str(&doc, "id").unwrap_or_else(|| request_id.to_owned()),
                    receipts: doc
                        .get("receipts")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                })
            }
            Some(EXIT_NOT_AVAILABLE) => Ok(ReceiptsMark {
                id: request_id.to_owned(),
                receipts: Vec::new(),
            }),
            _ => Err(map_exit(code, &stderr)),
        }
    }

    fn adapt_status(&self, scope: &str) -> Result<Value, MembraneError> {
        adapt_result(
            &self.run(&adapt_status_args(scope))?,
            "membrane.adapt.status",
        )
    }

    fn adapt_adjudicate_taste(
        &self,
        manifest: &Path,
        decisions: &Path,
        validated_at: &str,
    ) -> Result<Value, MembraneError> {
        adapt_result(
            &self.run(&adjudicate_taste_args(manifest, decisions, validated_at))?,
            "membrane.adapt.adjudicate_taste",
        )
    }

    fn adapt_mine_session(
        &self,
        session_ids: &[String],
        scope: &str,
        min_recurrence: u32,
    ) -> Result<Value, MembraneError> {
        adapt_result(
            &self.run(&mine_session_args(session_ids, scope, min_recurrence))?,
            "membrane.adapt.mine_session",
        )
    }

    fn memory_push(&self, text: &str) -> Result<Value, MembraneError> {
        // Not a versioned document in the README table; returned as one JSON value.
        let out = self.run_stdin(
            &[s("memory"), s("push"), s("--stdin")],
            Some(text.as_bytes()),
        )?;
        serde_json::from_str(out.trim()).map_err(|e| MembraneError::Parse(e.to_string()))
    }

    fn memory_push_placed(
        &self,
        text: &str,
        placement: &MemoryPlacement<'_>,
    ) -> Result<PlacedMemory, MembraneError> {
        if let Some(tier) = placement.tier.filter(|tier| *tier != MemoryTier::Semantic) {
            return Err(MembraneError::Usage(format!(
                "memory push: Membrane admits only the semantic tier; nothing was stored as {}",
                tier.as_str()
            )));
        }
        let out = self.run_stdin(&placed_push_args(placement), Some(text.as_bytes()))?;
        parse_placed(&out, placement)
    }

    fn memory_list(&self, limit: usize, repo: Option<&Path>) -> Result<MemoryList, MembraneError> {
        let mut args = vec![
            s("memory"),
            s("list"),
            s("--json"),
            s("--limit"),
            limit.to_string(),
        ];
        push_repo(&mut args, repo);
        let doc = match self.run_json(&args, &["membrane.memory.list"]) {
            Ok(doc) => doc,
            // Exit 3: no memory store yet (before the first push).
            Err(MembraneError::NotAvailable(_)) => {
                return Ok(MemoryList {
                    scope: None,
                    limit: limit as u64,
                    items: Vec::new(),
                    completeness: Value::Null,
                });
            }
            Err(e) => return Err(e),
        };
        Ok(MemoryList {
            scope: opt_str(&doc, "scope"),
            limit: doc
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(limit as u64),
            items: parse_items(&doc)?,
            completeness: doc.get("completeness").cloned().unwrap_or(Value::Null),
        })
    }

    fn memory_search(
        &self,
        query: &str,
        tiers: &[String],
        limit: usize,
        repo: Option<&Path>,
    ) -> Result<MemorySearch, MembraneError> {
        let args = search_args(query, tiers, limit, repo);
        let doc = match self.run_json(&args, &["membrane.memory.search"]) {
            Ok(doc) => doc,
            Err(MembraneError::NotAvailable(_)) => return Ok(empty_search(query, limit)),
            Err(e) => return Err(e),
        };
        Ok(MemorySearch {
            query: opt_str(&doc, "query"),
            tiers: doc
                .get("tiers")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            scope: opt_str(&doc, "scope"),
            limit: doc.get("limit").and_then(Value::as_u64),
            pool: doc.get("pool").and_then(Value::as_u64),
            more: doc.get("more").and_then(Value::as_bool).unwrap_or(false),
            items: parse_items(&doc)?,
        })
    }

    fn memory_delete(&self, id: &str) -> Result<MemoryDelete, MembraneError> {
        // Exit 3 with `deleted: false` when no memory has the id.
        let (code, stdout, stderr) =
            self.run_output(&[s("memory"), s("delete"), s(id), s("--json")], None)?;
        match code {
            Some(0) | Some(EXIT_NOT_AVAILABLE) if !stdout.trim().is_empty() => {
                let doc = parse_document(&stdout, &["membrane.memory.delete"])?;
                Ok(MemoryDelete {
                    id: opt_str(&doc, "id").unwrap_or_else(|| id.to_owned()),
                    deleted: doc
                        .get("deleted")
                        .and_then(Value::as_bool)
                        .unwrap_or(code == Some(0)),
                })
            }
            Some(EXIT_NOT_AVAILABLE) => Ok(MemoryDelete {
                id: id.to_owned(),
                deleted: false,
            }),
            _ => Err(map_exit(code, &stderr)),
        }
    }

    fn blueprint_search(
        &self,
        q: &str,
        limit: usize,
        repo: Option<&Path>,
    ) -> Result<BlueprintAnswer, MembraneError> {
        // `blueprint <query...> [--repo <path>]`: the whole tail is the query and `--repo` is
        // split out of it (modes.rs `split_repo_flag`), so it follows the verb's own words.
        let mut args = vec![
            s("blueprint"),
            s("search"),
            s("--limit"),
            limit.to_string(),
            bounded(q),
        ];
        push_repo(&mut args, repo);
        let doc = self.run_json(&args, &["membrane.blueprint.search"])?;
        let schema = str_field(&doc, "schema")?;
        let payload_schema = opt_str(&doc, "payload_schema");
        let mut body = doc;
        if let Some(obj) = body.as_object_mut() {
            obj.remove("schema");
            obj.remove("payload_schema");
        }
        Ok(BlueprintAnswer {
            schema,
            payload_schema,
            body,
        })
    }

    fn status(&self) -> Result<StatusInfo, MembraneError> {
        let doc = self.run_json(&[s("status"), s("--json")], &["membrane.status"])?;
        Ok(StatusInfo {
            product_version: str_field(&doc, "product_version")?,
            mode: str_field(&doc, "mode")?,
            state_root: opt_str(&doc, "stateRoot"),
            db_path: doc
                .pointer("/db/path")
                .and_then(Value::as_str)
                .map(str::to_owned),
            db_present: doc.pointer("/db/present").and_then(Value::as_bool),
            model: opt_str(&doc, "model"),
            resident: doc.get("resident").cloned().unwrap_or(Value::Null),
            raw: doc,
        })
    }

    fn adapt_observe(&self, request: &Value) -> Result<Value, MembraneError> {
        let body = serde_json::to_vec(request).map_err(|e| MembraneError::Parse(e.to_string()))?;
        let out = self.run_stdin(
            &[s("adapt"), s("observe"), s("--stdin"), s("--json")],
            Some(&body),
        )?;
        adapt_result(&out, "membrane.adapt.observe")
    }

    fn adapt_recall(
        &self,
        query: &str,
        k: usize,
        scope: &str,
        dimensions: &[String],
    ) -> Result<Value, MembraneError> {
        let mut args = vec![
            s("adapt"),
            s("recall"),
            s("-k"),
            k.to_string(),
            s("--scope"),
            s(scope),
        ];
        for d in dimensions {
            args.push(s("--dimension"));
            args.push(d.clone());
        }
        args.extend([s("--json"), s("--"), bounded(query)]);
        adapt_result(&self.run(&args)?, "membrane.adapt.recall")
    }

    fn adapt_apply_insights(
        &self,
        insights: &Path,
        installation_id: &str,
        dry_run: bool,
    ) -> Result<Value, MembraneError> {
        let mut args = vec![
            s("adapt"),
            s("apply"),
            s("--insights"),
            insights.to_string_lossy().into_owned(),
            s("--installation-id"),
            s(installation_id),
        ];
        if dry_run {
            args.push(s("--dry-run"));
        }
        args.push(s("--json"));
        adapt_result(&self.run(&args)?, "membrane.adapt.apply")
    }

    fn adapt_apply_manifest(&self, manifest: &Path, dry_run: bool) -> Result<Value, MembraneError> {
        let mut args = vec![
            s("adapt"),
            s("apply"),
            s("--manifest"),
            manifest.to_string_lossy().into_owned(),
        ];
        if dry_run {
            args.push(s("--dry-run"));
        }
        args.push(s("--json"));
        adapt_result(&self.run(&args)?, "membrane.adapt.apply")
    }

    fn adapt_taste_review(
        &self,
        input: &Path,
        installation_id: &str,
        created_at: &str,
        canonical_pool_sha256: Option<&str>,
    ) -> Result<Value, MembraneError> {
        let mut args = vec![
            s("adapt"),
            s("taste-review"),
            s("--input"),
            input.to_string_lossy().into_owned(),
            s("--installation-id"),
            s(installation_id),
            s("--created-at"),
            s(created_at),
        ];
        if let Some(d) = canonical_pool_sha256 {
            args.push(s("--canonical-pool-sha256"));
            args.push(s(d));
        }
        args.push(s("--json"));
        adapt_result(&self.run(&args)?, "membrane.adapt.taste_review")
    }

    fn transcript_append(
        &self,
        session: &str,
        cursor: u64,
        scope: Option<&str>,
        events: &Value,
    ) -> Result<TranscriptAppend, MembraneError> {
        let mut args = vec![
            s("transcript"),
            s("append"),
            s("--session"),
            s(session),
            s("--cursor"),
            cursor.to_string(),
        ];
        if let Some(sc) = scope {
            args.push(s("--scope"));
            args.push(s(sc));
        }
        args.push(s("--stdin"));
        args.push(s("--json"));
        let body = serde_json::to_vec(events).map_err(|e| MembraneError::Parse(e.to_string()))?;
        let (code, stdout, stderr) = self.run_output(&args, Some(&body))?;
        // Exit 2 prints the conflict receipt on stdout; other exit-2 refusals print none.
        if code == Some(0) || (code == Some(EXIT_USER_ERROR) && !stdout.trim().is_empty()) {
            let doc = parse_document(&stdout, &["membrane.transcript.append"])?;
            if doc.get("conflict").and_then(Value::as_bool) == Some(true) {
                return Ok(TranscriptAppend::Conflict(TranscriptConflict {
                    current_cursor: doc.get("current_cursor").and_then(Value::as_u64),
                    status: doc.get("status").and_then(Value::as_u64),
                    code: opt_str(&doc, "code").unwrap_or_default(),
                    detail: doc.get("detail").cloned().unwrap_or(Value::Null),
                }));
            }
            if code == Some(0) {
                return Ok(TranscriptAppend::Committed {
                    session: opt_str(&doc, "session").unwrap_or_else(|| session.to_owned()),
                    cursor: doc.get("cursor").and_then(Value::as_u64).unwrap_or(cursor),
                    replayed: doc
                        .get("replayed")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    receipt: doc.get("receipt").cloned().unwrap_or(Value::Null),
                });
            }
        }
        Err(map_exit(code, &stderr))
    }

    fn transcript_tip(&self, session: &str) -> Result<TranscriptTip, MembraneError> {
        let doc = self.run_json(
            &[
                s("transcript"),
                s("tip"),
                s("--session"),
                s(session),
                s("--json"),
            ],
            &["membrane.transcript.tip"],
        )?;
        Ok(TranscriptTip {
            session: opt_str(&doc, "session").unwrap_or_else(|| session.to_owned()),
            current_cursor: doc
                .get("current_cursor")
                .and_then(Value::as_u64)
                .ok_or_else(|| MembraneError::Parse("missing `current_cursor`".to_owned()))?,
            prefix_digest: opt_str(&doc, "prefix_digest"),
        })
    }
}

fn unsupported(operation: &str) -> MembraneError {
    MembraneError::NotAvailable(format!(
        "{operation}: this Membrane backend does not implement it"
    ))
}

/// The `result` of an `adapt` document.
fn adapt_result(out: &str, base: &str) -> Result<Value, MembraneError> {
    let doc = parse_document(out, &[base])?;
    doc.get("result")
        .cloned()
        .ok_or_else(|| MembraneError::Parse("missing field `result`".to_owned()))
}

/// Where a payload candidate was found, in discovery order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadSource {
    /// The binary a fresh `resident.json` names: the one that is serving.
    Resident,
    /// Membrane's independent, per-user product installation.
    Standalone,
    /// The shared runtime, `<suite>/tools/membrane-runtime/current`.
    SharedRuntime,
}

impl PayloadSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Resident => "resident",
            Self::Standalone => "standalone",
            Self::SharedRuntime => "shared_runtime",
        }
    }
}

/// A payload found on disk, not yet verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayloadCandidate {
    pub binary: PathBuf,
    pub source: PayloadSource,
}

/// The folders discovery reads. [`LocatorRoots::installed`] is the machine's own; a test passes
/// folders of its own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocatorRoots {
    /// Membrane's state root (`<data base>/Orthic Labs/Membrane/state`), which holds
    /// `resident.json`.
    pub membrane_state: Option<PathBuf>,
    /// Kept for older status readers. Always empty on installed roots and ignored for discovery.
    pub pulse_helpers: Vec<PathBuf>,
    /// Compatibility field. Does not participate in executable selection.
    pub shared_runtime: Option<PathBuf>,
}

impl LocatorRoots {
    /// The only directory eligible for standalone CLI discovery and signed manifests.
    pub fn product_bin(&self) -> Option<PathBuf> {
        let root = self.membrane_state.as_deref()?.parent()?;
        root.is_absolute().then(|| root.join("current/bin"))
    }

    /// Use the same per-user product root as Membrane. No variable supplies a binary.
    pub fn installed() -> Self {
        Self::installed_with(&|name| std::env::var_os(name))
    }

    /// [`Self::installed`] with the host's own reading of the environment.
    pub fn installed_with(env: &dyn Fn(&str) -> Option<OsString>) -> Self {
        let profile = |name: &str| env(name).filter(|value| Path::new(value).is_absolute());
        let local_app_data = profile("LOCALAPPDATA");
        let home = profile("HOME");
        let membrane_state = if cfg!(windows) {
            local_app_data
                .as_ref()
                .map(|base| PathBuf::from(base).join("Orthic Labs/Membrane/state"))
        } else if cfg!(target_os = "macos") {
            home.as_ref().map(|home| {
                PathBuf::from(home).join("Library/Application Support/Orthic Labs/Membrane/state")
            })
        } else {
            // Use the XDG data root on Linux.
            profile("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| {
                    home.as_ref()
                        .map(|home| PathBuf::from(home).join(".local/share"))
                })
                .map(|base| base.join("Orthic Labs/Membrane/state"))
        };
        Self {
            membrane_state,
            ..Self::default()
        }
    }
}

/// Discover only the sibling of Membrane's state directory identified by the product
/// install contract. Keep invalid entries for verification so a refusal differs from absence.
pub fn candidates(roots: &LocatorRoots) -> Vec<PayloadCandidate> {
    let Some(bin) = roots.product_bin() else {
        return Vec::new();
    };
    let binary = bin.join(BINARY_NAME);
    if matches!(std::fs::symlink_metadata(&binary), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    {
        return Vec::new();
    }
    vec![PayloadCandidate {
        binary,
        source: PayloadSource::Standalone,
    }]
}

/// Whether `resident.json` under `state_root` is fresh: a resident wrote it within the last 30 s
/// (it refreshes every 10 s), so one is serving.
pub fn resident_is_fresh(state_root: &Path) -> bool {
    fresh_resident_document(state_root).is_some()
}

fn fresh_resident_document(state_root: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(state_root.join("resident.json")).ok()?;
    let doc: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let ts = u128::from(doc.get("ts")?.as_u64()?);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis();
    (now.saturating_sub(ts) <= RESIDENT_STALE_MS).then_some(doc)
}

/// What verification established about a candidate. All three must hold before it is used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrustCheck {
    /// The file belongs to the current user (or root) and no other user can write it.
    pub owner_verified: bool,
    /// The OS code signature is the suite's, and a shared runtime matches its manifest.
    pub artifact_verified: bool,
    /// `membrane where --json` answered a protocol this adapter speaks, for this binary.
    pub protocol_verified: bool,
}

impl TrustCheck {
    /// `None` when all three hold, else the typed refusal: a failed owner or artifact check is
    /// untrusted; a protocol mismatch alone is incompatible.
    pub const fn refusal(self) -> Option<MembraneOutcome> {
        if !self.owner_verified || !self.artifact_verified {
            Some(MembraneOutcome::Untrusted)
        } else if !self.protocol_verified {
            Some(MembraneOutcome::Incompatible)
        } else {
            None
        }
    }
}

/// A payload that passed [`verify_payload`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedPayload {
    /// The canonical path that was verified. Run this one, not the candidate's spelling of it.
    pub binary: PathBuf,
    pub source: PayloadSource,
    /// `sha256:<hex>` of the executable as it was verified. `None` only when no host checks
    /// are installed, which a shared runtime never passes.
    pub artifact_digest: Option<String>,
    pub trust: TrustCheck,
    /// What `membrane where --json` reported.
    pub info: WhereInfo,
}

/// Why no payload is in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayloadRefusal {
    pub outcome: MembraneOutcome,
    /// How far verification got.
    pub trust: TrustCheck,
    /// What failed, in words. Empty for [`MembraneOutcome::Absent`].
    pub detail: String,
    /// The candidate that was refused; `None` when there was none.
    pub binary: Option<PathBuf>,
    pub source: Option<PayloadSource>,
}

impl PayloadRefusal {
    /// Stable install verdict for callers. Keep the detailed protocol outcome separately.
    pub fn install_reason(&self) -> &'static str {
        match self.outcome {
            MembraneOutcome::Absent => "membrane_cli_not_installed",
            _ => "membrane_cli_not_trusted",
        }
    }

    /// No payload is on the machine.
    pub fn absent() -> Self {
        Self {
            outcome: MembraneOutcome::Absent,
            trust: TrustCheck::default(),
            detail: String::new(),
            binary: None,
            source: None,
        }
    }

    fn of(
        candidate: &PayloadCandidate,
        trust: TrustCheck,
        outcome: MembraneOutcome,
        detail: String,
    ) -> Self {
        Self {
            outcome,
            trust,
            detail,
            binary: Some(candidate.binary.clone()),
            source: Some(candidate.source),
        }
    }

    /// The reason text: the outcome's `off: <token>: ...`, with the detail in brackets.
    pub fn reason(&self) -> String {
        if self.detail.is_empty() {
            self.outcome.off_reason().to_owned()
        } else {
            format!("{} ({})", self.outcome.off_reason(), self.detail)
        }
    }
}

#[cfg(unix)]
fn owner_check(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(path)
        .map_err(|error| format!("cannot read the payload's owner ({})", error.kind()))?;
    // SAFETY: geteuid takes no arguments and cannot fail.
    let me = unsafe { libc::geteuid() };
    if meta.uid() != me && meta.uid() != 0 {
        return Err("the payload belongs to another user".to_owned());
    }
    if meta.mode() & 0o022 != 0 {
        return Err("the payload can be written by other users".to_owned());
    }
    Ok(())
}

/// Windows: the payload must lie inside this user's local application data, where Membrane's
/// per-user install and the suite root are. That is a placement check; the file's security
/// descriptor is not read here, and the Authenticode check that follows is what binds the bytes.
#[cfg(windows)]
fn owner_check(path: &Path) -> Result<(), String> {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "this user's local application data folder is unknown".to_owned())?;
    let base = PathBuf::from(base).canonicalize().map_err(|error| {
        format!(
            "cannot resolve this user's local application data folder ({})",
            error.kind()
        )
    })?;
    if path.starts_with(&base) {
        Ok(())
    } else {
        Err("the payload is outside this user's local application data".to_owned())
    }
}

#[cfg(not(any(unix, windows)))]
fn owner_check(_: &Path) -> Result<(), String> {
    Err("the payload's owner cannot be checked on this platform".to_owned())
}

/// The OS code signature against the suite's identity. Returns the path to run.
#[cfg(target_os = "macos")]
fn signature_check(path: &Path) -> Result<PathBuf, String> {
    let team = rightkit_child_process::team_requirement(ORTHIC_MAC_TEAM_ID)
        .ok_or_else(|| "invalid Membrane signing team".to_owned())?;
    let requirement = format!(
        r#"={team} and identifier "com.orthiclabs.membrane" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"#
    );
    let mut command = rightkit_child_process::OwnedCommand::new(Path::new("/usr/bin/codesign"));
    command
        .command_mut()
        .args(["--verify", "--strict", "-R", &requirement])
        .arg(path);
    let options = rightkit_child_process::RunOptions::new(Duration::from_secs(20));
    let output = rightkit_child_process::run_command(command, None, &options)
        .map_err(|error| error.to_string())?;
    if output.timed_out {
        return Err("the code signature check timed out".to_owned());
    }
    if !output.status.success() {
        return Err(format!(
            "the code signature check failed ({})",
            output.status
        ));
    }
    Ok(path.to_path_buf())
}

#[cfg(windows)]
fn signature_check(path: &Path) -> Result<PathBuf, String> {
    let checks = HOST_CHECKS
        .get()
        .ok_or_else(|| "the host installed no Authenticode check".to_owned())?;
    (checks.authenticode)(path, ORTHIC_WINDOWS_SIGNER_CN).map(|()| path.to_path_buf())
}

/// A platform with no OS code signature. Nothing is checked here: [`artifact_digest`] applies
/// the signed-manifest rule ([`signed_manifest_digest`]) to every candidate instead.
#[cfg(not(any(target_os = "macos", windows)))]
fn signature_check(path: &Path) -> Result<PathBuf, String> {
    Ok(path.to_path_buf())
}

/// The artifact rule of a platform with no OS code signature (Adrian, 9 December 2026,
/// orthic#27 P5). `binary` is canonical and has passed the owner check. It is trusted only when
/// all of these hold:
/// - it is the expected file in the selected install directory. Standalone discovery
///   and verification use the same configured product root. A changed root fails closed;
/// - that folder belongs to this user (or root) and no other user can write it, so the file
///   cannot be swapped between the check and the run;
/// - the host's [`SignedManifest`] check accepts the envelope stored in the folder;
/// - the executable's SHA-256 and size are the ones that envelope records.
fn signed_manifest_digest(
    binary: &Path,
    shared_runtime: Option<&Path>,
    sha256_file: Sha256File,
    signed_manifest: SignedManifest,
) -> Result<String, String> {
    let shared = shared_runtime
        .ok_or_else(|| "the suite's shared runtime folder is unknown".to_owned())?
        .canonicalize()
        .map_err(|_| {
            "no OS code signature exists on this platform, and the payload is not the shared \
             runtime's copy"
                .to_owned()
        })?;
    if binary.parent() != Some(shared.as_path())
        || binary.file_name() != Some(std::ffi::OsStr::new(BINARY_NAME))
    {
        return Err(
            "no OS code signature exists on this platform, and the payload is not the shared \
             runtime's copy"
                .to_owned(),
        );
    }
    folder_owner_check(&shared)?;
    let record = signed_manifest(&shared)?;
    let (digest, size) = sha256_file(binary)
        .map_err(|error| format!("cannot hash the payload ({})", error.kind()))?;
    if !record.sha256.eq_ignore_ascii_case(&digest) {
        return Err("the payload does not match the signed manifest's SHA-256".to_owned());
    }
    if record.size != size {
        return Err("the payload does not match the signed manifest's size".to_owned());
    }
    Ok(format!("sha256:{digest}"))
}

#[cfg(unix)]
fn folder_owner_check(folder: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(folder)
        .map_err(|error| format!("cannot read the shared runtime's owner ({})", error.kind()))?;
    // SAFETY: geteuid takes no arguments and cannot fail.
    let me = unsafe { libc::geteuid() };
    if meta.uid() != me && meta.uid() != 0 {
        return Err("the shared runtime folder belongs to another user".to_owned());
    }
    if meta.mode() & 0o022 != 0 {
        return Err("the shared runtime folder can be written by other users".to_owned());
    }
    Ok(())
}

#[cfg(not(unix))]
fn folder_owner_check(_: &Path) -> Result<(), String> {
    Err("the shared runtime folder's owner cannot be checked on this platform".to_owned())
}

/// `sha256:<hex>` of the executable. A shared runtime must also match the SHA-256 (and the
/// size, when recorded) its installed `manifest.json` gives for [`BINARY_NAME`]; the standalone
/// CLI has no per-file manifest and stands on its code signature.
fn artifact_digest(binary: &Path, source: PayloadSource) -> Result<Option<String>, String> {
    let checks = HOST_CHECKS.get();
    if cfg!(any(target_os = "macos", windows)) {
        return artifact_digest_with(binary, source, checks.map(|checks| checks.sha256_file));
    }
    // No OS code signature on this platform: the signed manifest is the artifact check, for
    // every source.
    let checks = checks.ok_or_else(|| {
        "the host installed no signed-manifest check, and this platform has no OS code signature"
            .to_owned()
    })?;
    let directory = match source {
        PayloadSource::Standalone => crate::backend::native::locator_roots().product_bin(),
        _ => checks.shared_runtime_dir.clone(),
    };
    signed_manifest_digest(
        binary,
        directory.as_deref(),
        checks.sha256_file,
        checks.signed_manifest,
    )
    .map(Some)
}

fn artifact_digest_with(
    binary: &Path,
    source: PayloadSource,
    sha256_file: Option<Sha256File>,
) -> Result<Option<String>, String> {
    let Some(sha256_file) = sha256_file else {
        return if source == PayloadSource::SharedRuntime {
            Err("the host installed no SHA-256 check for the shared runtime".to_owned())
        } else {
            Ok(None)
        };
    };
    let (digest, size) = sha256_file(binary)
        .map_err(|error| format!("cannot hash the payload ({})", error.kind()))?;
    if source == PayloadSource::SharedRuntime {
        let manifest = binary
            .parent()
            .map(|dir| dir.join("manifest.json"))
            .ok_or_else(|| "the shared runtime has no folder".to_owned())?;
        let text = std::fs::read_to_string(&manifest).map_err(|error| {
            format!(
                "the shared runtime has no readable manifest ({})",
                error.kind()
            )
        })?;
        let doc: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|_| "the shared runtime's manifest is not JSON".to_owned())?;
        let entry = doc
            .get("files")
            .and_then(Value::as_array)
            .and_then(|files| {
                files
                    .iter()
                    .find(|file| file.get("path").and_then(Value::as_str) == Some(BINARY_NAME))
            })
            .ok_or_else(|| "the shared runtime's manifest does not list the payload".to_owned())?;
        let recorded = entry.get("sha256").and_then(Value::as_str).ok_or_else(|| {
            "the shared runtime's manifest gives the payload no SHA-256".to_owned()
        })?;
        if !recorded.eq_ignore_ascii_case(&digest) {
            return Err("the payload does not match its manifest's SHA-256".to_owned());
        }
        if entry
            .get("size")
            .and_then(Value::as_u64)
            .is_some_and(|recorded| recorded != size)
        {
            return Err("the payload does not match its manifest's size".to_owned());
        }
    }
    Ok(Some(format!("sha256:{digest}")))
}

/// Verify one candidate's owner, then its artifact, without running it. Returns the canonical
/// path that was verified and its [`VerifiedPayload::artifact_digest`].
pub fn verify_artifact(
    candidate: &PayloadCandidate,
) -> Result<(PathBuf, Option<String>), PayloadRefusal> {
    let mut trust = TrustCheck::default();
    let untrusted = |trust: TrustCheck, detail: String| {
        PayloadRefusal::of(candidate, trust, MembraneOutcome::Untrusted, detail)
    };
    if candidate.source == PayloadSource::Standalone {
        // Refuse redirects at the executable, bin, current or product directory.
        for (index, path) in candidate.binary.ancestors().take(4).enumerate() {
            let metadata = std::fs::symlink_metadata(path)
                .map_err(|e| untrusted(trust, format!("cannot inspect install ({})", e.kind())))?;
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if metadata.file_attributes() & 0x400 != 0 {
                    return Err(untrusted(trust, "redirected Membrane installation".into()));
                }
            }
            if (index == 0 && !metadata.is_file()) || (index != 0 && !metadata.is_dir()) {
                return Err(untrusted(trust, "invalid Membrane installation".into()));
            }
        }
    }
    let canonical = match candidate.binary.canonicalize() {
        Ok(path) if path.is_file() => path,
        Ok(_) => {
            return Err(untrusted(
                trust,
                "the payload is not a regular file".to_owned(),
            ))
        }
        Err(error) => {
            return Err(untrusted(
                trust,
                format!("cannot resolve the payload path ({})", error.kind()),
            ))
        }
    };
    owner_check(&canonical).map_err(|detail| untrusted(trust, detail))?;
    trust.owner_verified = true;
    let binary = signature_check(&canonical).map_err(|detail| untrusted(trust, detail))?;
    let digest =
        artifact_digest(&binary, candidate.source).map_err(|detail| untrusted(trust, detail))?;
    Ok((binary, digest))
}

/// Verify one candidate: owner, then artifact, and only then run it to ask its protocol
/// (`membrane where --json`, whose `binary` must be the path that was run). Nothing unverified
/// is executed.
pub fn verify_payload(candidate: &PayloadCandidate) -> Result<VerifiedPayload, PayloadRefusal> {
    let (binary, artifact_digest) = verify_artifact(candidate)?;
    let mut trust = TrustCheck {
        owner_verified: true,
        artifact_verified: true,
        protocol_verified: false,
    };
    match MembraneCli::new(binary.clone()).verify() {
        Ok(info) => {
            trust.protocol_verified = true;
            Ok(VerifiedPayload {
                binary,
                source: candidate.source,
                artifact_digest,
                trust,
                info,
            })
        }
        // An answer this adapter cannot read, or one that names another binary, is a protocol
        // mismatch; no answer at all is a verified payload that is not available.
        Err(error @ (MembraneError::UnsupportedSchema { .. } | MembraneError::Parse(_))) => {
            Err(PayloadRefusal::of(
                candidate,
                trust,
                MembraneOutcome::Incompatible,
                error.to_string(),
            ))
        }
        Err(error) => Err(PayloadRefusal::of(
            candidate,
            trust,
            MembraneOutcome::Unavailable,
            error.to_string(),
        )),
    }
}

/// The first candidate that verifies. When none does, the refusal of the first one tried (the
/// one discovery preferred), or [`PayloadRefusal::absent`] when there was no candidate.
pub fn verify_candidates(
    candidates: &[PayloadCandidate],
) -> Result<VerifiedPayload, PayloadRefusal> {
    let mut first: Option<PayloadRefusal> = None;
    for candidate in candidates {
        match verify_payload(candidate) {
            Ok(payload) => return Ok(payload),
            Err(refusal) => {
                if first.is_none() {
                    first = Some(refusal);
                }
            }
        }
    }
    Err(first.unwrap_or_else(PayloadRefusal::absent))
}

/// Find the installed payload and verify it (R20).
pub fn locate_verified() -> Result<VerifiedPayload, PayloadRefusal> {
    verify_candidates(&candidates(&crate::backend::native::locator_roots()))
}

#[cfg(test)]
mod locator_tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rk-membrane-locator-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    fn joined(args: Vec<String>) -> String {
        args.join(" ")
    }

    #[test]
    fn a_placed_push_sends_name_scope_and_tier_and_reads_what_was_stored() {
        let placement = MemoryPlacement {
            name: Some("deploy"),
            scope: Some("D--work-repo"),
            tier: Some(MemoryTier::Semantic),
        };
        assert_eq!(
            joined(placed_push_args(&placement)),
            "memory push --json --name deploy --scope D--work-repo --tier semantic --stdin"
        );
        let answer = |scope: &str| {
            serde_json::json!({
                "schema": "membrane.memory.push.v1",
                "id": format!("{scope}/deploy"),
                "scope": scope,
                "tier": "semantic",
            })
            .to_string()
        };
        let placed = parse_placed(&answer("D--work-repo"), &placement).expect("placed");
        assert_eq!(placed.id, "D--work-repo/deploy");
        assert!(parse_placed(&answer("global"), &placement).is_err());
    }

    /// The `--json` answer as Pulse's `memory_push` (`membrane/src/modes.rs`) builds it: the id is
    /// `<scope>/agent_push_<32 hex of scope and name>` (`cortex_lifecycle.rs`).
    fn admitted(status: &str) -> String {
        r#"{"schema":"membrane.memory.push.v1","id":"D--work-repo/agent_push_0f3a9c1d5e7b2a4c6d8e0f1a2b3c4d5e","scope":"D--work-repo","tier":"semantic","name":"deploy","keywords":[],"provenance":"outside","requestId":"9b1c","sourceRecordId":"D--work-repo:9b1c","status":"STATUS"}"#
            .replace("STATUS", status)
    }

    #[test]
    fn a_repeat_save_under_one_name_accepts_the_assigned_id() {
        let placement = MemoryPlacement {
            name: Some("deploy"),
            scope: Some("D--work-repo"),
            tier: Some(MemoryTier::Semantic),
        };
        let first = parse_placed(&admitted("stored"), &placement).expect("first");
        let again = parse_placed(&admitted("replayed"), &placement).expect("repeat");
        assert_eq!(first.id, again.id);
        assert_eq!(again.status, "replayed");
        let args = placed_push_args(&placement);
        assert!(args.contains(&"--stdin".to_owned()));
        assert!(!args.iter().any(|arg| arg.contains("private text")));
    }

    #[test]
    fn an_unsupported_tier_is_refused_before_anything_runs() {
        let placement = MemoryPlacement {
            tier: Some(MemoryTier::Working),
            ..MemoryPlacement::default()
        };
        // No such binary: reaching the spawn would be `Spawn`, not `Usage`.
        let cli = MembraneCli::new(PathBuf::from("no-such-membrane"));
        let refused = cli.memory_push_placed("text", &placement);
        assert!(matches!(refused, Err(MembraneError::Usage(_))));
    }

    #[test]
    fn a_repository_search_is_scoped_by_membrane() {
        assert_eq!(
            joined(search_args("q", &[], 3, Some(Path::new("/work/repo")))),
            "memory search --limit 3 --repo /work/repo --json -- q"
        );
    }

    #[test]
    fn a_prompt_or_query_is_one_bounded_argument_even_when_it_starts_with_a_dash() {
        let pull = pull_args(Path::new("/r"), "- fix login", None, None, None);
        assert!(pull.contains(&"--prompt=- fix login".to_owned()));
        let search = search_args("- fix login", &[], 3, None);
        assert_eq!(search[search.len() - 2..], ["--", "- fix login"]);
        let pasted = format!("start{}end", "\u{1F600}".repeat(40_000));
        let sent = bounded(&pasted);
        assert!(sent.encode_utf16().count() < 30_000);
        assert!(sent.starts_with("start") && sent.ends_with("end"));
    }

    #[test]
    fn a_receipted_pull_and_its_mark_name_the_request_id() {
        let args = joined(pull_args(Path::new("/r"), "p", None, None, Some("req-1")));
        assert!(args.ends_with("--wire coderight --request-id req-1"));
        assert_eq!(
            joined(receipts_mark_args("req-1")),
            "receipts mark req-1 --delivered --json"
        );
    }

    #[test]
    fn adapt_verbs_use_the_cli_flags() {
        assert_eq!(
            joined(adapt_status_args("global")),
            "adapt status --scope global --json"
        );
        assert_eq!(
            joined(adjudicate_taste_args(Path::new("m"), Path::new("d"), "t")),
            "adapt adjudicate-taste --manifest m --decisions d --validated-at t --json"
        );
        assert_eq!(
            joined(mine_session_args(&["a".into(), "b".into()], "workspace", 2)),
            "adapt mine-session --session a --session b --scope workspace --min-recurrence 2 --json"
        );
    }

    #[test]
    fn a_pull_names_each_delivered_item() {
        let pull = ContextPull {
            text: "t".into(),
            off_reason: None,
            reason: None,
            detail: serde_json::json!({"sources": [
                {"id": "a", "sourceRef": "file:x", "sourceHash": "h",
                 "trustClass": "workspace_tracked", "instructionPolicy": "data_only"},
                {"sourceRef": "no id"},
                {"id": "b"},
            ]}),
        };
        let sources = pull.sources();
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0].id, "a");
        assert_eq!(sources[0].source_hash, "h");
        assert_eq!(sources[0].trust_class.as_deref(), Some("workspace_tracked"));
        assert_eq!(sources[0].instruction_policy.as_deref(), Some("data_only"));
        assert_eq!(sources[1].trust_class, None);
        assert_eq!(sources[1].instruction_policy, None);
    }

    #[test]
    fn outcome_tokens_round_trip_through_the_reason_text() {
        for outcome in [
            MembraneOutcome::Disabled,
            MembraneOutcome::Absent,
            MembraneOutcome::Incompatible,
            MembraneOutcome::Untrusted,
            MembraneOutcome::Unavailable,
        ] {
            assert_eq!(
                MembraneOutcome::from_off_reason(outcome.off_reason()),
                Some(outcome)
            );
            let with_detail = format!("{} (some detail: here)", outcome.off_reason());
            assert_eq!(
                MembraneOutcome::from_off_reason(&with_detail),
                Some(outcome)
            );
        }
        assert_eq!(
            MembraneOutcome::from_off_reason("off: pulse not installed"),
            None
        );
        assert_eq!(MembraneOutcome::from_off_reason("recall is off"), None);
        assert_eq!(
            off_reason_outcome("not enrolled"),
            MembraneOutcome::Unavailable
        );
        assert_eq!(off_reason_outcome(OFF_REASON), MembraneOutcome::Absent);
    }

    #[test]
    fn a_refused_payload_is_not_reported_absent() {
        let refusal = PayloadRefusal {
            outcome: MembraneOutcome::Untrusted,
            trust: TrustCheck::default(),
            detail: "the payload belongs to another user".to_owned(),
            binary: None,
            source: None,
        };
        let error = MembraneError::Unavailable(refusal.reason());
        assert_eq!(error.outcome(), MembraneOutcome::Untrusted);
        assert_eq!(
            MembraneError::Unavailable(OFF_REASON.to_owned()).outcome(),
            MembraneOutcome::Absent
        );
        assert_eq!(Off::from(&refusal).outcome(), MembraneOutcome::Untrusted);
    }

    #[test]
    fn trust_check_refusals_are_typed() {
        let all = TrustCheck {
            owner_verified: true,
            artifact_verified: true,
            protocol_verified: true,
        };
        assert_eq!(all.refusal(), None);
        assert_eq!(
            TrustCheck {
                protocol_verified: false,
                ..all
            }
            .refusal(),
            Some(MembraneOutcome::Incompatible)
        );
        assert_eq!(
            TrustCheck {
                artifact_verified: false,
                ..all
            }
            .refusal(),
            Some(MembraneOutcome::Untrusted)
        );
        assert_eq!(
            TrustCheck::default().refusal(),
            Some(MembraneOutcome::Untrusted)
        );
    }

    #[test]
    fn the_product_root_is_the_only_source_for_discovery_and_manifest_checks() {
        let home = temp_dir("product-root").canonicalize().expect("profile");
        let roots = LocatorRoots::installed_with(&|name| match name {
            "LOCALAPPDATA" | "HOME" | "XDG_DATA_HOME" => Some(home.clone().into_os_string()),
            _ => None,
        });
        let base = if cfg!(target_os = "macos") {
            home.join("Library/Application Support")
        } else {
            home.clone()
        };
        let bin = base.join("Orthic Labs/Membrane/current/bin");
        assert_eq!(roots.product_bin(), Some(bin.clone()));
        assert!(roots.pulse_helpers.is_empty());
        assert!(roots.shared_runtime.is_none());
        std::fs::create_dir_all(&bin).expect("install");
        let binary = bin.join(BINARY_NAME);
        std::fs::write(&binary, b"cli").expect("binary");
        assert_eq!(candidates(&roots)[0].binary, binary);
        #[cfg(unix)]
        {
            let check = || {
                signed_manifest_digest(
                    &binary,
                    roots.product_bin().as_deref(),
                    length_sha256,
                    record_from_folder,
                )
            };
            assert!(check().is_err());
            std::fs::write(bin.join("record.txt"), format!("{:064x} 3", 3)).expect("record");
            assert_eq!(check(), Ok(format!("sha256:{:064x}", 3)));
        }
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn discovery_uses_only_the_independent_install_even_with_a_fresh_resident() {
        let root = temp_dir("independent");
        let state = root.join("state");
        let helpers = root.join("Pulse/Helpers");
        let shared = root.join("tools/membrane-runtime/current");
        let bin = root.join("current/bin");
        for dir in [&state, &helpers, &shared, &bin] {
            std::fs::create_dir_all(dir).expect("dir");
        }
        for dir in [&helpers, &shared] {
            std::fs::write(dir.join(BINARY_NAME), b"old").expect("legacy binary");
        }
        let roots = LocatorRoots {
            membrane_state: Some(state.clone()),
            pulse_helpers: vec![helpers.clone()],
            shared_runtime: Some(shared),
        };
        assert!(candidates(&roots).is_empty());
        let doc = serde_json::json!({
            "ts": now_ms(),
            "binary": helpers.join(BINARY_NAME),
        });
        std::fs::write(state.join("resident.json"), doc.to_string()).expect("resident.json");
        assert!(resident_is_fresh(&state));
        let refusal = verify_candidates(&candidates(&roots)).expect_err("old copies ignored");
        assert_eq!(refusal.install_reason(), "membrane_cli_not_installed");

        let binary = bin.join(BINARY_NAME);
        std::fs::create_dir(&binary).expect("not a file");
        let refusal = verify_candidates(&candidates(&roots)).expect_err("directory refused");
        assert_eq!(refusal.install_reason(), "membrane_cli_not_trusted");
        std::fs::remove_dir(&binary).expect("remove directory");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(helpers.join(BINARY_NAME), &binary).expect("link");
            let refusal = verify_candidates(&candidates(&roots)).expect_err("link refused");
            assert_eq!(refusal.install_reason(), "membrane_cli_not_trusted");
            std::fs::remove_file(&binary).expect("remove link");
        }
        std::fs::write(&binary, b"unsigned").expect("binary");
        let found = candidates(&roots);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].binary, binary);
        assert_eq!(found[0].source, PayloadSource::Standalone);
        let refusal = verify_candidates(&found).expect_err("unsigned file refused");
        assert_eq!(refusal.install_reason(), "membrane_cli_not_trusted");

        let stale = serde_json::json!({
            "ts": now_ms().saturating_sub(120_000),
            "binary": helpers.join(BINARY_NAME),
        });
        std::fs::write(state.join("resident.json"), stale.to_string()).expect("resident.json");
        assert!(!resident_is_fresh(&state));
        assert_eq!(candidates(&roots), found);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_candidate_is_absent_and_an_unsigned_file_is_never_run() {
        assert_eq!(
            verify_candidates(&[]).expect_err("absent").outcome,
            MembraneOutcome::Absent
        );
        let root = temp_dir("unsigned");
        let binary = root.join(BINARY_NAME);
        std::fs::write(&binary, b"#!/bin/sh\nexit 0\n").expect("binary");
        let refusal = verify_payload(&PayloadCandidate {
            binary,
            source: PayloadSource::Standalone,
        })
        .expect_err("an unsigned file is refused");
        assert_eq!(refusal.outcome, MembraneOutcome::Untrusted);
        assert!(!refusal.trust.artifact_verified);
        assert!(!refusal.trust.protocol_verified);
        assert_eq!(
            MembraneOutcome::from_off_reason(&refusal.reason()),
            Some(MembraneOutcome::Untrusted)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn a_payload_other_users_can_write_fails_the_owner_check() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_dir("owner");
        let binary = root.join(BINARY_NAME);
        std::fs::write(&binary, b"x").expect("binary");
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o777)).expect("chmod");
        let refusal = verify_payload(&PayloadCandidate {
            binary: binary.clone(),
            source: PayloadSource::Standalone,
        })
        .expect_err("refused");
        assert_eq!(refusal.outcome, MembraneOutcome::Untrusted);
        assert!(!refusal.trust.owner_verified);
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(owner_check(&binary.canonicalize().expect("canonical")).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_shared_runtime_must_match_its_manifest() {
        // A stand-in for the host's SHA-256: the length decides the digest.
        fn fake_sha256(path: &Path) -> std::io::Result<(String, u64)> {
            let len = std::fs::metadata(path)?.len();
            Ok((format!("{len:064x}"), len))
        }
        let hash: Option<Sha256File> = Some(fake_sha256);
        let root = temp_dir("manifest");
        let binary = root.join(BINARY_NAME);
        std::fs::write(&binary, b"payload bytes").expect("binary");
        // No manifest.
        assert!(artifact_digest_with(&binary, PayloadSource::SharedRuntime, hash).is_err());
        // The standalone CLI needs none.
        let digest = artifact_digest_with(&binary, PayloadSource::Standalone, hash)
            .expect("digest")
            .expect("a digest");
        assert!(digest.starts_with("sha256:"));
        let hex = digest.trim_start_matches("sha256:").to_owned();
        let write = |sha: &str, size: u64| {
            let doc = serde_json::json!({
                "id": SHARED_RUNTIME_KIND,
                "version": "1",
                "files": [{"path": BINARY_NAME, "sha256": sha, "size": size}],
            });
            std::fs::write(root.join("manifest.json"), doc.to_string()).expect("manifest");
        };
        write(&hex, 13);
        assert_eq!(
            artifact_digest_with(&binary, PayloadSource::SharedRuntime, hash).expect("matches"),
            Some(digest)
        );
        write(&hex, 14);
        assert!(artifact_digest_with(&binary, PayloadSource::SharedRuntime, hash).is_err());
        write(&"0".repeat(64), 13);
        assert!(artifact_digest_with(&binary, PayloadSource::SharedRuntime, hash).is_err());
        // With no host checks a shared runtime is refused and the standalone CLI has no digest.
        assert!(artifact_digest_with(&binary, PayloadSource::SharedRuntime, None).is_err());
        assert_eq!(
            artifact_digest_with(&binary, PayloadSource::Standalone, None),
            Ok(None)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Stand-ins for the host's checks: the length decides the digest, and the signed record is
    /// whatever `record.txt` in the folder says (`<sha256> <size>`); no such file is a manifest
    /// that does not verify.
    #[cfg(unix)]
    fn length_sha256(path: &Path) -> std::io::Result<(String, u64)> {
        let len = std::fs::metadata(path)?.len();
        Ok((format!("{len:064x}"), len))
    }

    #[cfg(unix)]
    fn record_from_folder(folder: &Path) -> Result<SignedPayloadRecord, String> {
        let text = std::fs::read_to_string(folder.join("record.txt"))
            .map_err(|_| "the signed manifest does not verify".to_owned())?;
        let (sha256, size) = text.trim().split_once(' ').ok_or("bad record")?;
        Ok(SignedPayloadRecord {
            sha256: sha256.to_owned(),
            size: size.parse().map_err(|_| "bad record")?,
        })
    }

    #[cfg(unix)]
    fn shared_folder(label: &str, payload: &[u8]) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let folder = temp_dir(label).canonicalize().expect("canonical");
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let binary = folder.join(BINARY_NAME);
        std::fs::write(&binary, payload).expect("payload");
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        (folder, binary)
    }

    #[cfg(unix)]
    #[test]
    fn with_no_os_signature_only_the_shared_copy_that_matches_the_signed_manifest_is_trusted() {
        use std::os::unix::fs::PermissionsExt;
        let (folder, binary) = shared_folder("signed", b"thirteen byte");
        let check = |binary: &Path, shared: Option<&Path>| {
            signed_manifest_digest(binary, shared, length_sha256, record_from_folder)
        };
        let good = format!("{:064x} 13", 13);

        // No verified envelope beside the payload: refused, whatever else holds.
        assert_eq!(
            check(&binary, Some(&folder)),
            Err("the signed manifest does not verify".to_owned())
        );
        // An unsigned `manifest.json` that agrees with the payload is not a signed manifest.
        let unsigned = serde_json::json!({
            "files": [{"path": BINARY_NAME, "sha256": format!("{:064x}", 13), "size": 13}],
        });
        std::fs::write(folder.join("manifest.json"), unsigned.to_string()).expect("manifest");
        assert!(check(&binary, Some(&folder)).is_err());

        std::fs::write(folder.join("record.txt"), &good).expect("record");
        assert_eq!(
            check(&binary, Some(&folder)),
            Ok(format!("sha256:{:064x}", 13))
        );

        // The signed record must be this payload's: another digest or size is refused.
        std::fs::write(folder.join("record.txt"), format!("{:064x} 13", 14)).expect("record");
        assert_eq!(
            check(&binary, Some(&folder)),
            Err("the payload does not match the signed manifest's SHA-256".to_owned())
        );
        std::fs::write(folder.join("record.txt"), format!("{:064x} 14", 13)).expect("record");
        assert_eq!(
            check(&binary, Some(&folder)),
            Err("the payload does not match the signed manifest's size".to_owned())
        );
        std::fs::write(folder.join("record.txt"), &good).expect("record");

        // The same bytes anywhere else are not the shared runtime's copy, even with a record
        // beside them, and neither is another file name inside the shared folder.
        let (elsewhere, copy) = shared_folder("signed-elsewhere", b"thirteen byte");
        std::fs::write(elsewhere.join("record.txt"), &good).expect("record");
        assert!(check(&copy, Some(&folder))
            .expect_err("refused")
            .contains("not the shared runtime's copy"));
        let other_name = folder.join("membrane-other");
        std::fs::write(&other_name, b"thirteen byte").expect("payload");
        assert!(check(&other_name, Some(&folder)).is_err());
        // With no suite root there is no shared runtime to be the copy of.
        assert!(check(&binary, None).is_err());

        // A folder other users can write lets the file be swapped after the check.
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o777)).expect("chmod");
        assert_eq!(
            check(&binary, Some(&folder)),
            Err("the shared runtime folder can be written by other users".to_owned())
        );
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(check(&binary, Some(&folder)).is_ok());

        let _ = std::fs::remove_dir_all(&folder);
        let _ = std::fs::remove_dir_all(&elsewhere);
    }

    /// The whole rule through [`verify_payload`], on the platform it is for. The payload is a
    /// script that answers `where --json`; the host checks are this test's stand-ins, installed
    /// once for the process (the other tests in this module pass folders of their own, which
    /// are never the shared runtime, so they read the same with or without them).
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_trusts_the_shared_runtime_by_its_signed_manifest_and_nothing_else() {
        let (folder, binary) = shared_folder("linux-rule", b"");
        let script = format!(
            "#!/bin/sh\necho '{{\"schema\":\"membrane.where.v1\",\"binary\":\"{}\"}}'\n",
            binary.display()
        );
        std::fs::write(&binary, &script).expect("payload");
        let size = script.len() as u64;
        assert!(install_host_checks(HostChecks {
            shared_runtime_dir: Some(folder.clone()),
            sha256_file: length_sha256,
            authenticode: |_, _| Err("not Windows".to_owned()),
            signed_manifest: record_from_folder,
        }));
        let shared = PayloadCandidate {
            binary: binary.clone(),
            source: PayloadSource::SharedRuntime,
        };

        // Installed but with no signed manifest: untrusted, and the script is not run.
        let refusal = verify_payload(&shared).expect_err("no signed manifest");
        assert_eq!(refusal.outcome, MembraneOutcome::Untrusted);
        assert!(refusal.trust.owner_verified && !refusal.trust.artifact_verified);

        std::fs::write(folder.join("record.txt"), format!("{size:064x} {size}")).expect("record");
        let payload = verify_payload(&shared).expect("the signed shared runtime verifies");
        assert_eq!(payload.binary, binary);
        assert_eq!(payload.artifact_digest, Some(format!("sha256:{size:064x}")));
        assert_eq!(payload.trust.refusal(), None);
        // A resident that runs the shared copy names the same file, and it verifies the same.
        assert!(verify_payload(&PayloadCandidate {
            binary: binary.clone(),
            source: PayloadSource::Resident,
        })
        .is_ok());

        // A resident (or anything else) naming a binary outside the shared runtime is refused
        // before it is run.
        let (elsewhere, copy) = shared_folder("linux-rule-elsewhere", script.as_bytes());
        std::fs::write(elsewhere.join("record.txt"), format!("{size:064x} {size}"))
            .expect("record");
        let refusal = verify_payload(&PayloadCandidate {
            binary: copy,
            source: PayloadSource::Resident,
        })
        .expect_err("not the shared copy");
        assert_eq!(refusal.outcome, MembraneOutcome::Untrusted);
        assert!(!refusal.trust.artifact_verified && !refusal.trust.protocol_verified);

        // The payload changes after install: the signed record no longer matches.
        std::fs::write(&binary, format!("{script}# changed\n")).expect("payload");
        let refusal = verify_payload(&shared).expect_err("changed payload");
        assert_eq!(refusal.outcome, MembraneOutcome::Untrusted);
        assert_eq!(
            refusal.detail,
            "the payload does not match the signed manifest's SHA-256"
        );

        let _ = std::fs::remove_dir_all(&folder);
        let _ = std::fs::remove_dir_all(&elsewhere);
    }
}
