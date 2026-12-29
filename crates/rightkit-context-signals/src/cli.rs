use crate::scope::normalize_scope;
use crate::store::{ExternalOutcome, ExternalRecord};
use crate::CheckpointV1;
use crate::MemDb;
use crate::MemoryStore;
use clap::Parser;
use clap::Subcommand;
pub use rightkit_context_pipeline::cli::*;
use rightkit_db::rusqlite;
use rightkit_fs::digest::{sha256_bytes, Sha256Hasher};
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use std::fmt;
use std::io::BufRead;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

mod commands;
mod installation_commands;
pub use commands::current_deployed_runtime;
pub use commands::insight_admission_requests;
pub use commands::{blueprint_args, blueprint_query_value};
pub use installation_commands::execute_adapt_command;
pub use installation_commands::run_native_adapt_mine;
use std::time::{Duration, UNIX_EPOCH};

#[derive(Debug)]
pub struct DeployedRuntime {
    semantic_adjudicator_trust: PathBuf,
}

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

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum AdaptCmd {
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
    pub fn requires_canonical_store(&self) -> bool {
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
