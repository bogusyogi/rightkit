//! Membrane federation gateway — Rust shell.
//!
//! Per dispatch §G3A + §G5: the authenticated local Membrane gateway
//! is the SOLE owner of provider fan-out and admission. Clients (Claude,
//! Codex, MCP) submit (task, repo_root, client, session, max_tokens, anchors,
//! scope_grant_id, remainingContextCeiling); the gateway invokes provider adapters in
//! parallel, runs the deterministic in-process admission, and emits a
//! content-free ContextPacket v1 plus per-candidate ContextReceipt v2.
//!
//! This Rust module is the native dispatcher and planner-envelope adapter.
//!
//! Provider payload formats and SQLite details never enter client
//! adapters. Cortex durable storage is never modified. Bearer tokens
//! are passed via the standard `RIGHTKIT_CONTEXT_API_TOKEN_FILE` env, never in
//! argv or stdout. ScopeGrant enforcement happens in native source bindings.

use super::federation_sources;
use super::federation_sources::RuntimeReleaseSource;
use super::native_federation;
use crate::pull::packet_selection::WholeResponseError;
use crate::pull::planner::plan;
use crate::pull::planner::ContextCandidateSetV1;
use crate::pull::planner::PlannerInput;
use rightkit_context_protocol::LoadedContextIdentitiesV1;
use rightkit_context_protocol::ObservationCoverageV1;
use rightkit_context_protocol::PublicationFenceChangeV1;
use rightkit_context_protocol::PublicationFenceStatusV1;
use rightkit_context_protocol::PublicationFenceV1;
use rightkit_context_protocol::RepresentationClassV1;
use rightkit_context_protocol::RepresentationHandleV1;
use rightkit_fs::digest::sha256_bytes;
use serde_json::Value;
use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Instant;
mod dispatch;
mod native_packet;
pub use dispatch::{
    hook_mode_federate, hook_mode_federate_authorized, hook_mode_federate_with_observation,
    native_route_response, native_route_response_with_store, publication_fence_for_observations,
};
pub use dispatch::{
    packet_protected_blocks, publication_grant_lookup, publication_grant_observation, request_root,
    run_federate_value,
};
pub use native_packet::{
    collect_native_receipts, current_loaded_context, federation_timeout_refusal,
    final_requirement_evidence_map, host_context_epoch, merge_bm10_accounting,
    merge_native_receipts, native_request, native_request_with_h8, negotiated_consumer_resolvers,
    planner_authored_sufficiency_contract, post_fusion_publication_fence_until,
    push_policy_for_request, request_time_refusal, sha256_digest,
};
pub use native_packet::{
    envelope_from_ccs, fence_packet_emission, memory_candidates_payload,
    memory_candidates_payload_for_descriptor, memory_candidates_payload_for_descriptor_cancellable,
    memory_candidates_payload_for_descriptor_cancellable_with_temporal,
    memory_candidates_payload_for_descriptor_lexical, native_response_to_ccs,
};

const COMPACTION_DECISION_LEASE_MS: u64 = 30_000;
static COMPACTION_MONOTONIC_ORIGIN: OnceLock<Instant> = OnceLock::new();

/// Pull's two explicit request-time budget modes (implementation-contract
/// §"Pull budget contract", PUL-050). `BoundedResponse` fits the complete
/// rendered response under a positive caller- or configured-declared budget
/// and reports unobserved host capacity without failing; `HostFit` requires
/// a trusted, fresh, exact, identity-matched request-time H8 and never
/// silently downgrades.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullBudgetMode {
    BoundedResponse,
    HostFit,
}

impl PullBudgetMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BoundedResponse => "bounded_response",
            Self::HostFit => "host_fit",
        }
    }
}

/// Budget-mode inputs carried through every bounded/host-fit emission path.
#[derive(Debug, Clone)]
pub struct BudgetFit {
    /// Caller-declared mode; `None` means the request did not declare one and
    /// the mode was mapped by supplied-observation compatibility rules.
    pub declared: Option<PullBudgetMode>,
    /// Positive declared response budget in `o200k_base/1` tokens.
    pub response_tokens: u64,
    /// Where the declared budget came from: `"caller"` or `"configured"`.
    pub provenance: &'static str,
    /// The request is an explicit pull (`membrane context pull`, one-shot or resident), whose
    /// consumer receives a complete response in one delivery mode: under a declared budget the
    /// representation is chosen by the exact bytes of that response, and Cortex recall may
    /// answer by the registry scan when the FTS query finds nothing. Hooks and the `/federate`
    /// routes set `false` and keep their serialized-packet selection and ambient recall.
    pub explicit_pull: bool,
    /// What the explicit pull's consumer receives (delivery mode and receipt id); `Some` exactly
    /// when `explicit_pull`.
    pub projection: Option<crate::hook::PullProjectionSpec>,
}

#[derive(Debug)]
enum NativeRouteError {
    Internal(String),
    PolicyChanged(String),
    RequestTime(crate::pull::selection::PacketReductionRequestError),
}

impl From<String> for NativeRouteError {
    fn from(error: String) -> Self {
        Self::Internal(error)
    }
}

/// Arguments of `run_federate`.
pub struct RunFederateArgs {
    pub task: String,
    pub repo: PathBuf,
    pub max_tokens: usize,
    pub packet_char_budget_override: Option<usize>,
    pub packet_char_budget_model: Option<String>,
    pub client: String,
    pub session: Option<String>,
    pub anchors: Vec<String>,
    pub scope_grant_id: Option<String>,
    pub federation_script: Option<PathBuf>,
    pub accepted_receipt_versions: Vec<u32>,
}

/// Run native federation end-to-end and emit its final planner envelope.
pub fn run_federate(args: RunFederateArgs) -> Result<(), String> {
    let RunFederateArgs {
        task,
        repo,
        max_tokens,
        packet_char_budget_override,
        packet_char_budget_model,
        client,
        session,
        anchors,
        scope_grant_id,
        federation_script,
        accepted_receipt_versions,
    } = args;
    // Kept for V1 CLI call compatibility; native execution never consults it.
    let _ = federation_script;
    // Explicit one-shot federate is not latency-bound like an inline editor
    // request: with the Hub off it must cold-build the Blueprint generation
    // during freshness binding (measured ~28-40s on a real repo), then run
    // providers. 2s (and even 30s) exhausted during owner binding, so give
    // it a build-class budget. A resident Hub keeps freshness warm and
    // returns far faster; this ceiling only bounds the cold one-shot.
    let payload = run_federate_value(
        FederateAsk {
            task,
            repo,
            max_tokens,
            packet_char_budget_override,
            packet_char_budget_model,
            client,
            session,
            anchors,
            scope_grant_id,
            accepted_receipt_versions,
        },
        FederateBudget {
            deadline_ms: 180_000,
            budget_policy: "explicit",
            ceiling: None,
            fit: BudgetFit {
                declared: None,
                response_tokens: max_tokens as u64,
                provenance: "caller",
                explicit_pull: false,
                projection: None,
            },
        },
        FederateRuntime {
            resident: None,
            shared_runtime: None,
            inherited_cancellation: None,
            inherited_deadline: None,
        },
        None,
        None,
    )?;
    crate::cli::emit_stdout(format_args!(
        "{}",
        serde_json::to_string_pretty(&payload).map_err(|e| format!("serialize: {e}"))?
    ));
    Ok(())
}

#[derive(Clone, Debug)]
pub struct FederateAsk {
    pub task: String,
    pub repo: PathBuf,
    pub max_tokens: usize,
    pub packet_char_budget_override: Option<usize>,
    pub packet_char_budget_model: Option<String>,
    pub client: String,
    pub session: Option<String>,
    pub anchors: Vec<String>,
    pub scope_grant_id: Option<String>,
    pub accepted_receipt_versions: Vec<u32>,
}

#[derive(Clone)]
pub struct FederateBudget<'a> {
    pub deadline_ms: u64,
    pub budget_policy: &'a str,
    pub ceiling: Option<rightkit_context_protocol::RemainingContextCeilingV1>,
    pub fit: BudgetFit,
}

#[derive(Clone)]
pub struct FederateRuntime<'a> {
    pub resident: Option<&'a crate::MemoryStore>,
    pub shared_runtime: Option<tokio::runtime::Handle>,
    pub inherited_cancellation: Option<tokio_util::sync::CancellationToken>,
    pub inherited_deadline: Option<rightkit_context_federation::deadline::Deadline>,
}

#[derive(Clone, Copy)]
pub struct HookCaller<'a> {
    pub client: &'a str,
    pub session: &'a str,
}

#[derive(Clone)]
pub struct HookBudget {
    pub deadline_ms: u64,
    pub ceiling: Option<rightkit_context_protocol::RemainingContextCeilingV1>,
}

#[derive(Debug)]
pub enum NativePlanError {
    Capacity {
        protected: Vec<(String, String)>,
        reason: String,
    },
    Fatal(String),
}

impl NativePlanError {
    pub fn from_selection(
        error: crate::pull::selection::PacketReductionRequestError,
        packet: &rightkit_memory_core::planner::ContextPacketV1,
    ) -> Self {
        let reason = format!("request_time_selection_refused:{}:{error}", error.kind());
        match error {
            crate::pull::selection::PacketReductionRequestError::Selection(
                rightkit_context_protocol::push::PacketReductionSelectionError::NoRepresentationFits {
                    ..
                },
            ) => Self::Capacity {
                protected: packet_protected_blocks(packet),
                reason,
            },
            _ => Self::Fatal(reason),
        }
    }
}

impl From<String> for NativePlanError {
    fn from(error: String) -> Self {
        Self::Fatal(error)
    }
}

/// A grant snapshot captured before provider fan-out. The policy epoch is a
/// deterministic fingerprint of the grant policy fields because the runtime
/// catalog's grant owner exposes no separate mutable epoch column. It is only
/// compared with the fresh owner read; it is never used as authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicationGrantObservation {
    pub grant_id: String,
    pub policy_epoch: String,
    pub revoked: bool,
}

#[derive(Clone)]
pub struct FederationCaller<'a> {
    pub client: &'a str,
    pub session: &'a str,
    pub anchors: Vec<String>,
    pub scope_grant_id: Option<String>,
}

#[derive(Clone)]
pub struct H8Extras<'a> {
    pub sufficiency_contract: Option<Value>,
    pub ceiling: &'a rightkit_context_protocol::host_observation::RemainingContextCeilingV1,
}

/// Planner-side half of one federation cycle, shared verbatim by the CLI
/// (`run_federate`) and the resident `/federate` route: parse the gateway's
/// CCS line, surface fail-closed aborts, run the in-process planner, and
/// assemble the client envelope.
pub struct EnvelopeInput {
    pub max_tokens: usize,
    pub packet_char_budget_override: Option<usize>,
    pub packet_char_budget_model: Option<String>,
    pub accepted_receipt_versions: Vec<u32>,
    pub scope_grant_present: bool,
    /// Resolver mechanisms the consumer has negotiated and can call.
    pub consumer_resolvers: Vec<String>,
    /// Publication fence input (pending §17.2). The grant owner re-validated
    /// the bound scope grant after fusion and passes the typed verdict here:
    /// `None` is honest only when no grant was ever bound (scope-free
    /// request); `Some(tripped)` refuses packet emission fail-closed.
    pub scope_grant_fence: Option<PublicationFenceV1>,
    /// Wall time spent obtaining the CCS (process spawn or worker roundtrip).
    pub gateway_process_ms: f64,
}

/// Reason code for a memory candidate that scored well enough to be considered but was cut by
/// the caller's `max_candidates` ceiling. Mirrors the `Omission.reason` convention in
/// `memory_provider.rs::reasons`, scoped locally since this function's admission model (a single
/// recall pass, not `consider_entries`/`partition`) has no other omission source to report.
const OMISSION_REASON_CEILING_TRUNCATED: &str = "ceiling_truncated";

enum CortexCandidateHit {
    Memory(rightkit_memory_core::MemoryEntry, f32),
    Temporal(rightkit_memory_store::TemporalFact, f32),
}

impl CortexCandidateHit {
    fn omission_id(&self) -> String {
        match self {
            Self::Memory(entry, _) => format!("memory:role:{}", entry.id),
            Self::Temporal(fact, _) => format!("memory:temporal:{}", fact.fact_id),
        }
    }
}

#[derive(Clone)]
pub struct CandidateMode {
    pub temporal: Option<rightkit_memory_store::TemporalFactQuery>,
    pub lexical_only: bool,
    pub explicit_pull: bool,
}

#[cfg(test)]
mod request_root_tests {
    use super::*;

    /// The network refusal has its own text: a look at the disk would answer "must be an
    /// existing directory".
    #[cfg(windows)]
    #[test]
    fn a_network_or_device_repo_is_refused_before_the_disk_is_asked() {
        for raw in [
            r"\\name.invalid\share",
            "//name.invalid/share",
            r"\/name.invalid\share",
            r"/\name.invalid\share",
            r"\\?\UNC\name.invalid\share",
            "//?/UNC/name.invalid/share",
            r"\??\UNC\name.invalid\share",
            r"\\.\C:\",
        ] {
            let body = serde_json::json!({"task": "t", "repo": raw}).to_string();
            let (status, answer) = native_route_response(&body);
            assert_eq!(status, 400, "{raw}");
            assert!(answer.contains("network or device path"), "{raw}: {answer}");
        }
    }

    #[test]
    fn a_local_folder_is_accepted_plain_and_in_its_long_form() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let plain = request_root(folder.to_str().expect("utf-8")).expect("local folder");
        // On Windows the canonical path is the `\\?\C:\..` form.
        let long = request_root(plain.to_str().expect("utf-8")).expect("canonical folder");
        assert_eq!(long, plain);
    }
}

#[cfg(test)]
mod overlay_identity_tests {
    use super::*;

    #[test]
    fn the_envelope_says_an_overlay_identity_was_unreadable() {
        let set = serde_json::json!({
            "schemaVersion": 1, "traceId": "t", "indexedAt": "i", "task": "task", "mode": "m",
            "provider": "p",
            "freshness": {"revision": "r", "indexedAt": "i", "stale": false, "overlayIdentity": {"sessionId": "s"}},
            "providerCeiling": {"maxCandidates": 8, "maxEstimatedTokens": 1000},
            "candidates": [], "omissions": [],
        });
        let input = EnvelopeInput {
            max_tokens: 1000,
            packet_char_budget_override: None,
            packet_char_budget_model: None,
            accepted_receipt_versions: vec![2],
            scope_grant_present: false,
            consumer_resolvers: Vec::new(),
            scope_grant_fence: None,
            gateway_process_ms: 0.0,
        };
        let payload = envelope_from_ccs(&set.to_string(), input).expect("envelope");
        assert_eq!(payload["overlayIdentityDiagnostic"], "unreadable");
    }
}
