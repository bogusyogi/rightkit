//! Membrane durable-memory and context operations.
//!
//! One-shot commands run in-process against the stores and never load the embedding model. The
//! resident (`membrane serve`) answers the same questions through the `op_*` functions below, so
//! both paths share one implementation. `membrane memory <command>` forwards to the
//! durable-memory command set defined here.

use crate::scope::normalize_scope;
use crate::store::{ExternalOutcome, ExternalRecord};
use crate::{CheckpointV1, MemDb, MemoryStore};
use clap::{Parser, Subcommand};
use rightkit_db::rusqlite;
use rightkit_fs::digest::{sha256_bytes, Sha256Hasher};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};

macro_rules! println {
    () => {{ crate::cli::emit_stdout(format_args!("")) }};
    ($($arg:tt)*) => {{ crate::cli::emit_stdout(format_args!($($arg)*)) }}
}
macro_rules! print {
    ($($arg:tt)*) => {{ crate::cli::emit_stdout_fragment(format_args!($($arg)*), false) }}
}
macro_rules! eprintln {
    () => {{ crate::cli::emit_stderr(format_args!("")) }};
    ($($arg:tt)*) => {{ crate::cli::emit_stderr(format_args!($($arg)*)) }}
}

mod commands;
mod entry;
mod installation_commands;
use commands::{
    acquire_owner_lock, caller_scope, emit_stdout_fragment, grant_profile_areas, hygiene_report,
    insight_admission_requests, open, profile_access, repository_for_scope, resolve_db,
    revoke_profile_areas, run_skill_read, session_caller, skill_library_source,
    skill_workspace_root, storage_hygiene_report, visible_hits, visible_ids,
};
pub use commands::{
    adapt_observation_in_process, adapt_operator_in_process, blueprint_args, blueprint_query_value,
    blueprint_verb_writes, blueprint_write_one_shot, canonical_write_scope, cortex_db_path,
    delete_memory_in_process, explain_memory, get_memory_in_process, list_memories_in_process,
    memory_info_in_process, memory_scopes_in_process, memory_search_as, op_blueprint,
    op_memory_delete, op_memory_search, op_pull, purge_memory_in_process, push_memory,
    push_memory_into, push_memory_request, scope_slug, search_memory_in_process, state_root,
    status_value, transcript_tip_in_process, validate_memory_name, write_scope_for,
};
pub(crate) use commands::{
    current_deployed_runtime, emit_stderr, emit_stdout, memory_tier_from_name, owner_lock,
    read_request_stdin,
};
pub use entry::{run_cli, run_cli_from, run_cortex_durable_cli_from};
use entry::{run_main_with_argv, secret_value_looks_credible};
pub(crate) use installation_commands::execute_adapt_command;
pub use installation_commands::run_native_adapt_mine;
use installation_commands::{
    build_info, cli_event_context, dry_run_copy, get_failure_shape, import_markdown_tree,
    lines_with_reserved_producer, lines_with_secret_material, neutral_lines_in_scope,
    propose_protected_changes, put_event_context, quarantine_untrusted_put, record_cli_external,
    replay_queries, run_installation, run_main, run_memory_review, store_failure_stage,
    trust_scan_content,
};
use std::time::{Duration, UNIX_EPOCH};

#[derive(Debug)]
pub(crate) struct DeployedRuntime {
    semantic_adjudicator_trust: PathBuf,
}

pub const SERVING_REFUSAL: &str = concat!(
    "membrane is serving: this write must go through the resident, or quit ",
    env!("RIGHTKIT_CONTEXT_HOST_TITLE"),
    " first"
);

const BLUEPRINT_VERBS: &[&str] = &[
    "status",
    "search",
    "resolve",
    "recall",
    "expand",
    "impact",
    "path",
    "architecture",
    "export",
    "documentTruth",
    "changes",
    "build",
    "refresh",
    "federate",
    "generate-docs",
    "doctor",
    "findings",
    "docs",
    "languages",
    "rules",
    "repair",
    "neighborhood",
    "traverse",
    "candidates",
    "grep",
    "read",
    "outline",
    "explore",
];

const FRESHNESS_SUBVERBS: &[&str] = &["observe", "barrier", "reconcile", "overlay"];

const PHASE2_SUBVERBS: &[&str] = &["plan", "verify", "seal"];

const DB_SUBVERBS: &[&str] = &["open", "migrate", "status"];

const GRANT_SUBVERBS: &[&str] = &["issue", "check"];

const HYGIENE_SUBVERBS: &[&str] = &["status", "refresh"];

const GRAPH_SUBVERBS: &[&str] = &["manifest", "schema", "mermaid", "audit", "audit-projection"];

const GRAPH_READING_VERBS: &[&str] = &[
    "search",
    "resolve",
    "recall",
    "expand",
    "impact",
    "path",
    "architecture",
    "export",
    "documentTruth",
    "changes",
    "docs",
    "snapshot_list",
    "snapshot_get",
    "findings.get",
    "findings.explain",
    "findings.sarif",
    "findings.evidence_pack",
    "findings.baseline.capture",
    "findings.baseline.list",
    "neighborhood",
    "traverse",
    "candidates",
    "outline",
    "explore",
    "phase2_plan",
    "phase2_verify",
    "phase2_seal",
    "grant_issue",
    "grant_check",
    "graph_manifest",
    "graph_mermaid",
    "graph_audit",
    "graph_audit_projection",
];

/// Most results one `memory search` returns.
pub const MEMORY_SEARCH_MAX_LIMIT: usize = 100;

const PROFILE_AREAS: [&str; 10] = [
    "identity",
    "work",
    "jobs",
    "now",
    "people",
    "health",
    "money",
    "home_travel",
    "routines",
    "writing",
];

const MEMORY_ROW_SQL: &str =
    "SELECT id, tier, content, keywords, scope_id, created_at, access_count FROM memories";

#[derive(Parser)]
#[command(name = "membrane", version, about = "Membrane durable-memory commands")]
struct Cli {
    #[arg(long, global = true)]
    db: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum InstallationCmd {
    #[command(about = "Print this installation's id without changing it.")]
    Show,
    /// Rotate a quarantined cloned installation to a fresh UUID while preserving lineage.
    Rotate {
        #[arg(long)]
        reason: String,
    },
}

#[derive(Subcommand)]
enum CheckpointCmd {
    /// Persist a typed checkpoint JSON payload in the local A0/session lane.
    Save {
        #[arg(long)]
        input: Option<PathBuf>,
    },
    /// Load one unexpired checkpoint at a fixed Unix epoch millisecond instant.
    Load {
        id: String,
        #[arg(long)]
        as_of_ms: Option<i64>,
    },
    /// List currently resumable checkpoints within an exact scope.
    List {
        #[arg(long)]
        scope: String,
        #[arg(long)]
        as_of_ms: Option<i64>,
    },
    /// Retire a checkpoint without deleting its audit row.
    Done { id: String },
    /// Emit a normal-admission proposal; never writes durable knowledge directly.
    Promote {
        id: String,
        #[arg(long)]
        as_of_ms: Option<i64>,
    },
}

#[derive(Subcommand)]
enum HygieneCmd {
    /// Inventory configured SQLite storage without opening it for write or creating it.
    Storage,
    /// Audit memory, context, provenance, link, embedding, and feedback hygiene.
    Audit,
    /// Emit a reversible cleanup plan. This command never mutates storage.
    Clean {
        #[arg(long)]
        plan: bool,
    },
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum AdaptCmd {
    /// Inspect live Adapt progress. Requires the active installed daemon.
    Status {
        #[arg(long, default_value = "global")]
        scope: String,
    },
    /// Inspect persisted report-only Insight issues without changing lifecycle.
    InspectIssues {
        #[arg(long, default_value = "workspace")]
        scope: String,
        #[arg(long, default_value_t = 16)]
        limit: usize,
    },
    /// Evaluate a bounded candidate comparison; never applies its winner.
    Compare {
        #[arg(long)]
        input: PathBuf,
    },
    /// Evaluate learned guard rollout eligibility; never grants host permission.
    GuardEligibility {
        #[arg(long)]
        input: PathBuf,
    },
    /// Execute one sealed model-proposal lifecycle transition. This never
    /// writes durable knowledge; Apply remains separate admission authority.
    ProposalPlan {
        #[arg(long)]
        store: PathBuf,
        #[arg(long)]
        input: PathBuf,
    },
    /// Normalize transcripts & mine deterministic Taste/Insights evidence.
    Mine {
        #[arg(required = true)]
        transcripts: Vec<PathBuf>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long, default_value = "workspace")]
        scope: String,
        #[arg(long, default_value_t = 2)]
        min_recurrence: u32,
    },
    /// Mine committed agent-server session events from the absorbed stream —
    /// the native Lane-C source. Reads `absorbed_events` rows per session,
    /// normalizes the stream host's `<host>_event_v1` payloads (`coderight_event_v1`
    /// for CodeRight) through the same pipeline as
    /// file transcripts, and emits the same response/taste_review shape.
    /// Requires the resident store; routes through the installed daemon.
    MineSession {
        #[arg(required = true)]
        session_ids: Vec<String>,
        #[arg(long, default_value = "workspace")]
        scope: String,
        #[arg(long, default_value_t = 2)]
        min_recurrence: u32,
    },
    /// Review mined Insight issues from a MineResponse JSON document.
    Review {
        #[arg(long)]
        input: PathBuf,
        #[arg(long = "issue")]
        issue_ids: Vec<String>,
    },
    /// Build an evidence-bound pending Taste manifest from native mine output.
    ReviewTaste {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        installation_id: String,
        #[arg(long)]
        canonical_pool_sha256: Option<String>,
        #[arg(long)]
        created_at: String,
    },
    /// Bind complete independent semantic decisions to a pending Taste manifest.
    AdjudicateTaste {
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long)]
        decisions: PathBuf,
        #[arg(long)]
        validated_at: String,
    },
    /// Validate & atomically admit accepted Taste records through Cortex.
    Apply {
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long)]
        dry_run: bool,
    },
    /// Verify sealed Insight issues & atomically request Cortex admission.
    ApplyInsights {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        installation_id: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Recall the active, applicable Taste records whose rule shares a word with the query.
    Recall {
        query: String,
        #[arg(short, default_value_t = 6)]
        k: usize,
        #[arg(long, default_value = "global")]
        scope: String,
        #[arg(long = "dimension", value_name = "KEY=VALUE")]
        dimensions: Vec<String>,
    },
    /// Aggregate mitigation outcomes from a ReportRequest JSON document.
    Report {
        #[arg(long)]
        input: PathBuf,
    },
    /// Score detectors from a BenchmarkRequest JSON document.
    Benchmark {
        #[arg(long)]
        input: PathBuf,
    },
    /// Validate issue/episode integrity from a DoctorRequest JSON document.
    Doctor {
        #[arg(long)]
        input: Option<PathBuf>,
    },
    /// Analyze supplied trusted-host billing observations; does not discover provider bills.
    ContextCost {
        #[arg(long)]
        input: PathBuf,
    },
}

#[derive(clap::Args)]
struct PutArgs {
    name: String,
    #[arg(long, default_value = "proposed")]
    scope: String,
    /// Working | Episodic | Semantic
    #[arg(long, default_value = "Working")]
    tier: String,
    #[arg(long)]
    file: Option<String>,
    #[arg(long, default_value = "memory")]
    artifact_family: String,
    #[arg(long, default_value = "manual")]
    producer: String,
    #[arg(long, default_value = "memory")]
    record_type: String,
    #[arg(long, default_value = "A0")]
    authority: String,
    #[arg(long, default_value = "data_only")]
    influence_class: String,
    #[arg(long)]
    session: Option<String>,
    #[arg(long)]
    trace: Option<String>,
    #[arg(long)]
    effective_from_ms: Option<i64>,
    #[arg(long)]
    effective_until_ms: Option<i64>,
    #[arg(long)]
    expires_at_ms: Option<i64>,
    #[arg(long)]
    review_after_ms: Option<i64>,
    #[arg(long)]
    priority_class: Option<String>,
    #[arg(long)]
    confidence: Option<f64>,
    #[arg(long)]
    confidence_basis: Option<String>,
    #[arg(long)]
    supersedes: Option<String>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Inspect or recover this installation's opaque machine identity.
    Installation {
        #[command(subcommand)]
        command: InstallationCmd,
    },
    /// Machine-local checkpoint verbs; no checkpoint enters ordinary semantic recall.
    Checkpoint {
        #[command(subcommand)]
        command: CheckpointCmd,
    },
    /// Inspect hygiene or emit a non-mutating cleanup plan.
    Hygiene {
        #[command(subcommand)]
        command: HygieneCmd,
    },
    /// Explain one memory's content-free lifecycle, provenance, and use metadata.
    Explain { id: String },
    /// Recall against the store.
    Recall {
        query: String,
        #[arg(short, default_value_t = 6)]
        k: usize,
        #[arg(long)]
        scope: Option<String>,
        /// Fixed Unix epoch milliseconds for replay/audit admission.
        #[arg(long)]
        as_of_ms: Option<i64>,
        /// Include expired rows for audit only; superseded and non-active rows remain excluded.
        #[arg(long)]
        include_expired: bool,
        #[arg(long, value_enum, default_value = "hybrid")]
        arm: RetrievalArmArg,
    },
    /// Evaluation-only batch recall. Reads JSONL queries and emits ranked IDs without logging.
    Replay {
        #[arg(long)]
        input: Option<PathBuf>,
        #[arg(short, default_value_t = 20)]
        k: usize,
    },
    /// Run one dream consolidation pass now (L8 curation).
    Curate {
        /// Override the date (YYYY-MM-DD). Defaults to today (UTC).
        #[arg(long)]
        today: Option<String>,
        /// Clear the dry-run-only hold on this route after reading the proposed changes.
        #[arg(long)]
        acknowledge: bool,
    },
    /// List memories held outside active recall by reversible curation.
    QuarantineList,
    /// Restore one quarantined memory into active recall.
    QuarantineRestore { id: String },
    /// Fetch a memory's FULL content by id and record the fetch as a use — the effectiveness
    /// signal behind the injected previews (`full: cortex get <id>`).
    Get { id: String },
    /// Let one specialist read the named profile areas, replacing what it was granted before.
    ProfileGrant {
        specialist: String,
        #[arg(long = "area", required = true)]
        areas: Vec<String>,
    },
    /// Take back what one specialist was granted; it keeps the identity card.
    ProfileRevoke { specialist: String },
    /// Print the profile areas one specialist was granted beyond the identity card.
    ProfileAccess { specialist: String },
    /// Record per-candidate recall feedback (the feedback rail). `--outcome`
    /// used|ignored|contradicted; `--source` observed_action|cited_verdict|advisory (default
    /// advisory — only verified sources rank; a cited_verdict needs `--verdict-ref`).
    Feedback {
        #[arg(long)]
        trace: String,
        #[arg(long)]
        candidate: String,
        #[arg(long)]
        sha: String,
        #[arg(long)]
        outcome: String,
        #[arg(long, default_value = "advisory")]
        source: String,
        #[arg(long)]
        verdict_ref: Option<String>,
        #[arg(long, default_value = "global")]
        scope: String,
    },
    /// Close unmatched production deliveries as provisional unknown after one bounded observation window.
    CloseUnknown {
        #[arg(long)]
        observed_since: String,
        #[arg(long)]
        observed_through: String,
        #[arg(long)]
        max_deliveries: usize,
    },
    /// Preregister an immutable causal-learning experiment from JSON.
    LearningRegister {
        #[arg(long)]
        input: PathBuf,
    },
    /// Evaluate trusted controlled evidence and apply only a qualified update.
    LearningQualify { experiment: String },
    /// Read one immutable learning-promotion receipt.
    LearningReceipt { experiment: String },
    /// Ingest git-tracked skill bodies into the engine `skills` table WITHOUT the full re-embed
    /// that `reindex` does. Cheap (no embedding) — run after `git pull` (daily-sync) so the other
    /// machine's engine store stays current with authored skills.
    IngestSkills {
        /// Read `<root>/tools/skills` instead of the installed library (authoring override).
        #[arg(long)]
        root: Option<String>,
        /// Read this skill library directory (the one holding `library/manifest.json`) instead
        /// of the installed one at `<suite>/tools/skill-library/current`.
        #[arg(long, conflicts_with = "root")]
        library: Option<PathBuf>,
    },
    /// Resolve a WORKSPACE skill body by name (the `resolver` handle the skills provider emits).
    /// Reads `<workspace>/tools/skills/<name>/SKILL.md` regardless of the current repo — this is
    /// what lets a session in any repo LOAD a workspace skill it discovered, without a filesystem
    /// symlink. Traversal-guarded; prints the body to stdout and its bodyHash to stderr.
    SkillRead {
        name: String,
        /// Override the workspace root (else derived from the deployed binary location).
        #[arg(long)]
        root: Option<String>,
        /// Read this skill library directory instead of the installed one.
        #[arg(long, conflicts_with = "root")]
        library: Option<PathBuf>,
        /// Hard character ceiling for returned body text.
        #[arg(long, default_value_t = 65_536)]
        max_chars: usize,
        /// JSON object of caller-held privacy values keyed by placeholder name.
        #[arg(long)]
        privacy_values: Option<PathBuf>,
    },
    /// DB-first write path: upsert a memory through the engine (embeds + persists immediately).
    /// Content from --file, or stdin when omitted.
    Put(Box<PutArgs>),
    /// Delete a memory by id (row + in-RAM entry).
    Delete { id: String },
    /// Browse the store: id, tier, chars, access/inject counts.
    List {
        #[arg(long)]
        scope: Option<String>,
        #[arg(long, default_value_t = 1_000)]
        limit: usize,
    },
    /// List active rows due for review (read-only; never mutates authority). Surfaces all
    /// CTX-010 triggers: an elapsed time clock (`expired`/`review_after_elapsed`), an in-place
    /// content edit outside governed supersession (`version_changed`), and a verified
    /// `contradicted` recall outcome against a still-active row (`outcome_contradicted`).
    ReviewDue {
        #[arg(long)]
        scope: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Drain installation-local background-review proposals into the governed proposal queue (proposal-first; never admits).
    DrainBackgroundProposals {
        repository: String,
        path: PathBuf,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Emit the embedding-neighbor graph; --anonymous removes memory IDs and scopes.
    Graph {
        #[arg(long)]
        anonymous: bool,
        #[arg(long, default_value_t = 3)]
        neighbors: usize,
        #[arg(long, default_value_t = 0.55)]
        min_cosine: f32,
    },
    /// Re-embed EVERY row from DB content (embedder swaps / hash-vector repair). No files needed.
    Reindex,
    /// Permanently erase one memory by id (governed hard erase; terminal, not suppression).
    Erase { id: String },
    /// Write a digest-sealed Cortex backup envelope to FILE.
    Backup { output: PathBuf },
    /// Restore a Cortex backup envelope from FILE (transactional; refuses tampered envelopes).
    Restore { input: PathBuf },
    /// Export the whole store as a canonical-scoped markdown tree (audit + sync medium).
    /// The DB stays authoritative; these files are generated FROM it.
    ExportMd { dir: String },
    /// Export the whole store to `cortex-export/` unless another directory is supplied.
    Export {
        #[arg(default_value = "cortex-export")]
        dir: PathBuf,
    },
    /// Export a deterministic review queue; content is omitted unless explicitly requested.
    VaultExport {
        #[arg(long)]
        output: PathBuf,
        #[arg(long, default_value = "json")]
        format: String,
        #[arg(long)]
        include_content: bool,
    },
    /// Import a canonical Cortex Markdown export from `cortex-export/` by default.
    Import {
        #[arg(default_value = "cortex-export")]
        dir: PathBuf,
    },
    /// Write every memory as one neutral JSON line (`rightkit.memory.neutral.v1`) to FILE.
    /// Read-only: the store is opened read-only and never created, FILE must not exist yet,
    /// and nothing is deleted.
    ExportNeutral {
        #[arg(long)]
        scope: Option<String>,
        output: PathBuf,
    },
    /// Add the neutral lines in FILE to the store. Additive: nothing is updated or deleted, a
    /// line that collides or fails its checks is rejected, and the outcome of every line is
    /// printed. Refuses to run without `--confirm-a1` (C-M2 amendment A1 is unsigned).
    ImportNeutral {
        input: PathBuf,
        #[arg(long)]
        confirm_a1: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// ME-2: the earlier memories of a neutral export, each with its review decision
    /// (`membrane.memory.review_list.v1`). Read-only. `--input` defaults to the review folder under
    /// the state root.
    ReviewList {
        #[arg(long)]
        input: Option<PathBuf>,
        #[arg(long)]
        sidecar: Option<PathBuf>,
    },
    /// ME-2: record one review decision (keep, correct or drop) in the sidecar file beside the
    /// export. Writes the sidecar only, never the store. `correct` reads the corrected text from
    /// standard input.
    ReviewDecide {
        #[arg(long)]
        input: Option<PathBuf>,
        #[arg(long)]
        sidecar: Option<PathBuf>,
        #[arg(long)]
        id: String,
        /// Digest shown by review-list. Required for additional source bodies.
        #[arg(long)]
        reviewed_line_sha256: Option<String>,
        #[arg(long)]
        decision: String,
        #[arg(long)]
        reason: Option<String>,
        #[arg(long)]
        corrected_stdin: bool,
    },
    /// ME-2: write the memories decided keep or correct to a new neutral file (`--output` must not
    /// exist; the default is a time-stamped file in the review folder). Imports nothing.
    ReviewPrepare {
        #[arg(long)]
        input: Option<PathBuf>,
        #[arg(long)]
        sidecar: Option<PathBuf>,
        #[arg(long)]
        output: Option<PathBuf>,
    },
}

/// What an import did with each file.
#[derive(Default)]
struct Imported {
    stored: usize,
    /// Says what a memory of another id already says.
    joined: usize,
    /// Differs in a detail from a memory it is close to: kept in quarantine for a person.
    in_quarantine: usize,
}

const TASTE_REVIEW_INPUT_CONTRACT: &str = "adapt.taste-review-input.v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TasteReviewSourceV1 {
    /// Canonical absolute path for file sources; empty only when
    /// `stream_id` binds an absorbed-stream source instead.
    path: PathBuf,
    #[serde(default)]
    host: Option<String>,
    /// File sources: the parser prefix receipt digest. Stream sources: the
    /// committed stream tip `prefixDigest` at `tip_seq`.
    prefix_digest: String,
    /// Absorbed-stream identity (the CodeRight session id). Present only on
    /// `MineSession` output; when set the source is reverified against the
    /// committed stream tip at `tip_seq`, never the filesystem.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stream_id: Option<String>,
    /// The stream position the mine was bound to; reverification replays
    /// exactly `1..=tip_seq` so later appends cannot move the reviewed set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tip_seq: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TasteReviewInputV1 {
    contract: String,
    scope: String,
    sources: Vec<TasteReviewSourceV1>,
    candidate_set_sha256: String,
}

/// Hub-safe input for native Adapt mining. Caller-selected transcript files
/// are the only Taste source; source binding is established by the parser
/// prefix receipt and rechecked during review.
#[derive(Debug, Clone)]
pub struct NativeAdaptMineRequest {
    pub transcripts: Vec<PathBuf>,
    pub host: Option<String>,
    pub scope: String,
    pub min_recurrence: u32,
}

impl AdaptCmd {
    pub(crate) fn requires_canonical_store(&self) -> bool {
        !matches!(
            self,
            Self::Mine { .. }
                | Self::Review { .. }
                | Self::Report { .. }
                | Self::Benchmark { .. }
                | Self::ContextCost { .. }
                | Self::Doctor { input: Some(_) }
        )
    }
}

#[derive(Debug, Deserialize)]
struct ReplayQuery {
    row_id: String,
    query: String,
    scope: String,
}

#[derive(Debug, Serialize)]
struct ReplayResult {
    row_id: String,
    ranked_ids: Vec<String>,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum RetrievalArmArg {
    LexicalOnly,
    VectorOnly,
    Hybrid,
}

impl From<RetrievalArmArg> for rightkit_memory_core::retriever::RetrievalArm {
    fn from(value: RetrievalArmArg) -> Self {
        match value {
            RetrievalArmArg::LexicalOnly => Self::LexicalOnly,
            RetrievalArmArg::VectorOnly => Self::VectorOnly,
            RetrievalArmArg::Hybrid => Self::Hybrid,
        }
    }
}

pub const CORTEX_DURABLE_COMMANDS: &[&str] = &[
    "backup",
    "checkpoint",
    "close-unknown",
    "curate",
    "delete",
    "drain-background-proposals",
    "erase",
    "explain",
    "export",
    "export-md",
    "export-neutral",
    "feedback",
    "get",
    "graph",
    "hygiene",
    "import",
    "import-neutral",
    "installation",
    "learning-qualify",
    "learning-receipt",
    "learning-register",
    "list",
    "profile-access",
    "profile-grant",
    "profile-revoke",
    "put",
    "quarantine-list",
    "quarantine-restore",
    "recall",
    "replay",
    "reindex",
    "restore",
    "review-due",
    "review-decide",
    "review-list",
    "review-prepare",
    "ingest-skills",
    "skill-read",
    "vault-export",
];

#[cfg(all(test, windows))]
mod outside_path_query_tests {
    use super::*;

    #[test]
    fn a_query_naming_a_network_path_is_refused_before_its_verb_runs() {
        let net = r"\\name.invalid\share";
        let repo = format!("a={net}");
        let path = format!("--path={net}");
        for line in [
            &["doctor", "--repo-root", net][..],
            &["federate", "q", "--repo", &repo],
            &["read_exact", &path, "--hash", "0"],
            &["list", "--path", net],
        ] {
            let query: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
            let answer = blueprint_query_value(&query, None);
            assert_eq!(
                answer,
                Err(crate::outside_path::REFUSED.to_owned()),
                "{line:?}"
            );
        }
    }
}
