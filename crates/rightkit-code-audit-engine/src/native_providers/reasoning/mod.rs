//! Host-backed execution for the frozen `reasoning-contract` providers.
//!
//! The audit crate owns the portable request/result boundary, while the host
//! owns model selection, credentials, context isolation, and receipt signing.
//! No model, process, shell, or network implementation lives here.  A host
//! implementation must return a signed terminal receipt for every invocation.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use hmac::{Hmac, KeyInit, Mac};
use rightkit_evidence_contracts::{
    canonical_digest, canonical_json_bytes, ProviderId, ProviderResult, ProviderStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;

use crate::{
    error::AuditError,
    execution::{ExecutionReport, ProviderExecutor},
    inventory::{InventoryDenominator, InventoryEnvelope},
    plan::{AuditProvider, FrozenPlan, ProviderKind},
};

pub mod candidate_routing;
pub mod coverage_plan;
#[cfg(test)]
mod coverage_regressions;
pub mod excerpts;
pub mod followup;
pub mod ingest;
pub mod lens_plan;
pub mod lens_schemas;
mod packet_context;
pub mod pattern_cards;
pub mod security_adjudication;
pub mod triggers;

pub use candidate_routing::pending_review_gaps as pending_candidate_review_gaps;
pub use security_adjudication::{ScannerCandidate, ADJUDICATOR_PROVIDER_ID};

mod reasoning_part1;
pub(crate) use reasoning_part1::{authenticate_receipt, verify_response, ReviewBinding};
use reasoning_part1::{build_invocations_with_docs, failure_result, pending_host_result};
#[cfg(test)]
use reasoning_part1::{
    excerpt_coverage_value, mode_strength, pending_lens_work_from_source, receipt_mac_message,
    sampled_review, trigger_evidence_for, SampledReview,
};
pub use reasoning_part1::{
    pending_lens_work, pending_lens_work_with_candidates, scanner_candidates_from_execution,
    verify_authenticated_receipt, LensPartRef, PendingLensWork,
};

/// Run-relative path of the inventory artifact that lens packets reference
/// (`inventoryRef.snapshotRef`); the CLI writes it next to `lens-packets/`.
pub const INVENTORY_SNAPSHOT_FILE: &str = "inventory.json";

/// Run-relative file that holds one lens's findings-promotion lists
/// (`promotionRef`). Packets carry only counts and the digest, never the lists:
/// the lists would otherwise be paid once per packet part by the dispatch
/// estimator. `write_lens_packets` writes it next to `lens-packets/`.
pub fn promotion_file_name(provider_id: &str) -> String {
    format!("promotion.{provider_id}.json")
}

/// Digest binding a promotion to the scanner candidates it came from.
fn promotion_digest_of(
    promoted: &[String],
    displaced: &[String],
    unpromoted: &[String],
    findings: &Value,
) -> Option<String> {
    canonical_digest(&json!({
        "promoted": promoted,
        "displaced": displaced,
        "unpromoted": unpromoted,
        "findings": findings,
    }))
    .ok()
}

pub const REASONING_RECEIPT_SCHEMA_VERSION: u32 = 1;
pub const REASONING_RECEIPT_KIND: &str = "legion-reasoning-receipt";
pub const REASONING_INVOCATION_KIND: &str = "legion-reasoning-invocation";
pub const REASONING_MAC_DOMAIN: &str = "legion-reasoning-receipt:v1";

/// The reasoning providers shipped by the native registry.  Keeping the
/// allowlist explicit prevents a future host-service provider from silently
/// inheriting this protocol without an integration decision.
pub const REASONING_PROVIDER_IDS: [&str; 17] = [
    "reasoning.doc-drift",
    "reasoning.architecture",
    "reasoning.correctness",
    "reasoning.ai-slop",
    "reasoning.naming",
    "reasoning.dead-file",
    "reasoning.schema",
    "reasoning.security",
    "reasoning.minimize",
    "reasoning.performance",
    "reasoning.a11y",
    "reasoning.data-safety",
    "reasoning.resilience",
    "reasoning.platform-parity",
    "reasoning.release-readiness",
    "legacy.security.adjudication",
    "legacy.security.variant-analysis",
];

/// Fields covered by the host MAC.  The list is part of the protocol: changing
/// it without changing the MAC domain would make old receipts ambiguous.
pub const REASONING_RECEIPT_BOUND_FIELDS: [&str; 17] = [
    "schemaVersion",
    "kind",
    "receiptId",
    "requestId",
    "providerId",
    "contract",
    "planDigest",
    "planSignature",
    "repositoryId",
    "inventoryGeneration",
    "inventoryDigest",
    "denominatorDigest",
    "denominatorCount",
    "resultDigest",
    "status",
    "complete",
    "gaps",
];

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReasoningInvocation {
    pub schema_version: u32,
    pub kind: String,
    pub request_id: String,
    pub provider_id: String,
    pub contract: String,
    pub plan_digest: String,
    pub plan_signature: String,
    pub repository_id: String,
    pub inventory_generation: String,
    pub inventory_digest: String,
    pub denominator_digest: String,
    pub denominator_count: u64,
    pub denominator_paths: Vec<String>,
    /// This is deliberately data-only.  The host may use it as reviewer
    /// context, but it cannot use it as an authority or completion claim.
    pub packet: Value,
}

impl ReasoningInvocation {
    pub(crate) fn part(&self) -> Option<LensPartRef> {
        let part = self.packet.get("part").filter(|part| !part.is_null())?;
        Some(LensPartRef {
            number: u32::try_from(part.get("number")?.as_u64()?).ok()?,
            total: u32::try_from(part.get("total")?.as_u64()?).ok()?,
        })
    }

    /// Canonical run artifact holding this complete logical invocation.
    pub(crate) fn packet_file_name(&self) -> String {
        match self.part() {
            Some(part) => format!("{}.part-{:04}.json", self.provider_id, part.number),
            None => format!("{}.json", self.provider_id),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != REASONING_RECEIPT_SCHEMA_VERSION
            || self.kind != REASONING_INVOCATION_KIND
            || self.request_id.trim().is_empty()
            || self.provider_id.trim().is_empty()
            || self.contract.trim().is_empty()
            || self.plan_digest.trim().is_empty()
            || self.plan_signature.trim().is_empty()
            || self.repository_id.trim().is_empty()
            || self.inventory_generation.trim().is_empty()
            || self.inventory_digest.trim().is_empty()
            || self.denominator_digest.trim().is_empty()
            || self.packet.is_null()
        {
            return Err("malformed reasoning invocation envelope".into());
        }
        if self
            .denominator_paths
            .windows(2)
            .any(|pair| pair[0] >= pair[1])
        {
            return Err("reasoning denominator paths must be sorted and unique".into());
        }
        if self.denominator_count != self.denominator_paths.len() as u64 {
            return Err("reasoning denominator count does not match paths".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReasoningReceipt {
    pub schema_version: u32,
    pub kind: String,
    pub receipt_id: String,
    pub request_id: String,
    pub provider_id: String,
    pub contract: String,
    pub plan_digest: String,
    pub plan_signature: String,
    pub repository_id: String,
    pub inventory_generation: String,
    pub inventory_digest: String,
    pub denominator_digest: String,
    pub denominator_count: u64,
    pub result_digest: String,
    pub status: ProviderStatus,
    pub complete: bool,
    pub gaps: Vec<String>,
    pub authentication: Value,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReasoningHostResponse {
    pub result: ProviderResult,
    pub receipt: ReasoningReceipt,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReasoningHostError {
    Unavailable,
    Degraded(String),
    Invocation(String),
}

impl std::fmt::Display for ReasoningHostError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => formatter.write_str("reasoning host is unavailable"),
            Self::Degraded(reason) => write!(formatter, "reasoning host is degraded: {reason}"),
            Self::Invocation(reason) => {
                write!(formatter, "reasoning host invocation failed: {reason}")
            }
        }
    }
}

impl std::error::Error for ReasoningHostError {}

/// Native host service seam.  Implementations belong to the host/application
/// composition and must not return an unsigned or locally self-certified
/// response.
pub trait ReasoningHost: Send + Sync {
    fn invoke(
        &self,
        request: &ReasoningInvocation,
    ) -> Result<ReasoningHostResponse, ReasoningHostError>;
}

#[derive(Clone)]
pub struct ReasoningProviderExecutor {
    root: PathBuf,
    host: Option<Arc<dyn ReasoningHost>>,
    verification_key: Option<Vec<u8>>,
    used_requests: Arc<Mutex<BTreeSet<String>>>,
    invocation_epoch: String,
}

// Each executor lifetime is a fresh review attempt. Clones intentionally share
// its epoch and replay guard. A new process/executor cannot reuse a previously
// signed receipt for an otherwise identical frozen plan.
fn invocation_epoch() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "{}:{}:{}",
        std::process::id(),
        now.as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

impl std::fmt::Debug for ReasoningProviderExecutor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ReasoningProviderExecutor")
            .field("root", &self.root)
            .field("host_configured", &self.host.is_some())
            .field(
                "verification_key_configured",
                &self.verification_key.is_some(),
            )
            .finish_non_exhaustive()
    }
}

impl ReasoningProviderExecutor {
    pub fn new(
        root: impl Into<PathBuf>,
        host: Arc<dyn ReasoningHost>,
        verification_key: Vec<u8>,
    ) -> Self {
        Self {
            root: root.into(),
            host: Some(host),
            verification_key: (!verification_key.is_empty()).then_some(verification_key),
            used_requests: Arc::new(Mutex::new(BTreeSet::new())),
            invocation_epoch: invocation_epoch(),
        }
    }

    pub fn unavailable(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            host: None,
            verification_key: None,
            used_requests: Arc::new(Mutex::new(BTreeSet::new())),
            invocation_epoch: invocation_epoch(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn execute_reasoning(
        &self,
        plan: &FrozenPlan,
        provider: &AuditProvider,
        inventory: &InventoryEnvelope,
    ) -> Result<ProviderResult, AuditError> {
        if provider.kind != ProviderKind::HostService {
            return Err(AuditError::Provider(format!(
                "provider {} is not a host-service reasoning provider",
                provider.id
            )));
        }
        if !REASONING_PROVIDER_IDS.contains(&provider.id.as_str()) {
            return Err(AuditError::Provider(format!(
                "provider {} is not in the frozen reasoning provider registry",
                provider.id
            )));
        }
        let denominator = reasoning_denominator(plan, provider, inventory)?;
        // No in-process reasoning host: the lens is `pending-host` work for the
        // invoking session (see `pending_lens_work`). This is decided before the
        // signed-invocation envelope is built, because an unsigned plan cannot
        // form one and must still report the work as pending, not as an error.
        if self.host.is_none() {
            return pending_host_result(provider, &denominator);
        }
        let source = excerpts::SourceReader::new(&self.root)?;
        let mut sizer = crate::review_runtime::InitialRequestSizer::default();
        let materialized = sizer.with_operation(|sizer| {
            if let Some(admission) = source.admission() {
                sizer.use_admission(admission)?;
            }
            build_invocations(
                InvocationInputs {
                    plan,
                    provider,
                    inventory,
                    denominator: &denominator,
                    invocation_epoch: &self.invocation_epoch,
                    source: &source,
                },
                sizer,
                None,
                false,
            )
        });
        source.revalidate()?;
        let (mut requests, _) = materialized?;
        // One in-process host invocation yields one receipt, which cannot
        // prove a partitioned denominator. Multi-part work is only ever
        // `pending-host` work for the invoking session.
        if requests.len() != 1
            || requests[0]
                .packet
                .get("part")
                .is_some_and(|part| !part.is_null())
        {
            return failure_result(
                provider,
                &denominator,
                format!(
                    "reasoning-parts-unsupported-in-process:{}:{} parts",
                    provider.id,
                    requests.len()
                ),
                "host-multipart-unsupported",
            );
        }
        let request = requests.remove(0);
        request
            .validate()
            .map_err(|error| AuditError::Invalid(error.to_owned()))?;
        {
            let mut used = self.used_requests.lock().map_err(|_| {
                AuditError::Provider("reasoning replay guard is unavailable".into())
            })?;
            if !used.insert(request.request_id.clone()) {
                return failure_result(
                    provider,
                    &denominator,
                    "reasoning-replay-detected",
                    "replay-detected",
                );
            }
        }
        let Some(host) = &self.host else {
            return failure_result(
                provider,
                &denominator,
                "reasoning-host-unavailable",
                "host-unavailable",
            );
        };
        // Never spend a host invocation whose response cannot be authenticated.
        let key = self.verification_key.as_deref().ok_or_else(|| {
            AuditError::Provider("reasoning receipt verification key is unavailable".into())
        })?;
        let response = match host.invoke(&request) {
            Ok(response) => response,
            Err(error) => {
                let (gap, degradation) = match error {
                    ReasoningHostError::Unavailable => {
                        ("reasoning-host-unavailable", "host-unavailable")
                    }
                    ReasoningHostError::Degraded(reason) => {
                        return failure_result(
                            provider,
                            &denominator,
                            format!("reasoning-host-degraded:{reason}"),
                            "host-degraded",
                        );
                    }
                    ReasoningHostError::Invocation(reason) => {
                        return failure_result(
                            provider,
                            &denominator,
                            format!("reasoning-host-invocation-failed:{reason}"),
                            "host-invocation-failed",
                        );
                    }
                };
                return failure_result(provider, &denominator, gap, degradation);
            }
        };
        verify_response(&request, &denominator, &response, key)
            .map_err(|error| AuditError::Provider(format!("reasoning receipt rejected: {error}")))
    }
}

impl ProviderExecutor for ReasoningProviderExecutor {
    fn execute(
        &self,
        _provider: &AuditProvider,
        _inventory: &InventoryEnvelope,
    ) -> Result<ProviderResult, AuditError> {
        Err(AuditError::Provider(
            "reasoning provider requires frozen plan binding".into(),
        ))
    }

    fn execute_bound(
        &self,
        plan: &FrozenPlan,
        provider: &AuditProvider,
        inventory: &InventoryEnvelope,
    ) -> Result<ProviderResult, AuditError> {
        self.execute_reasoning(plan, provider, inventory)
    }
}

fn reasoning_denominator(
    plan: &FrozenPlan,
    provider: &AuditProvider,
    inventory: &InventoryEnvelope,
) -> Result<InventoryDenominator, AuditError> {
    let selector = provider.configuration.get("selector").ok_or_else(|| {
        AuditError::Invalid(format!("provider {} is missing selector", provider.id))
    })?;
    let candidates = plan
        .providers()
        .iter()
        .filter(|candidate| candidate.role == "candidate-generator")
        .filter_map(|candidate| candidate.configuration.get("selector"))
        .map(|selector| inventory.denominator_entries(selector))
        .collect::<Result<Vec<_>, _>>()?;
    let denominator = inventory.denominator_entries_with_candidates(selector, &candidates)?;
    let expected_digest = provider
        .configuration
        .get("denominatorDigest")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            AuditError::Invalid(format!(
                "provider {} is missing denominator digest",
                provider.id
            ))
        })?;
    let expected_count = provider
        .configuration
        .get("denominatorCount")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            AuditError::Invalid(format!(
                "provider {} is missing denominator count",
                provider.id
            ))
        })?;
    if denominator.digest != expected_digest || denominator.entries.len() as u64 != expected_count {
        return Err(AuditError::SourceDrift(format!(
            "provider {} denominator changed after plan freeze",
            provider.id
        )));
    }
    Ok(denominator)
}

/// `reviewContext.changedHunks` of a diff-scoped audit
/// (`{path: [[start, end], ...]}`), empty for a whole-repository audit.
fn changed_hunks_from_review_context(provider: &AuditProvider) -> excerpts::ChangedHunks {
    let mut hunks = excerpts::ChangedHunks::new();
    let context = provider
        .configuration
        .get("reasoning")
        .and_then(Value::as_object)
        .and_then(|reasoning| reasoning.get("reviewContext"));
    if context
        .and_then(|value| value.get("mode"))
        .and_then(Value::as_str)
        != Some("diff")
    {
        return hunks;
    }
    let Some(map) = context
        .and_then(|value| value.get("changedHunks"))
        .and_then(Value::as_object)
    else {
        return hunks;
    };
    for (path, ranges) in map {
        let parsed = ranges
            .as_array()
            .map(|ranges| {
                ranges
                    .iter()
                    .filter_map(|range| {
                        let pair = range.as_array()?;
                        Some((
                            pair.first()?.as_u64()? as usize,
                            pair.get(1)?.as_u64()? as usize,
                        ))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if !parsed.is_empty() {
            hunks.insert(path.clone(), parsed);
        }
    }
    hunks
}

/// Provider-level ceiling on packet parts: `bounds.maxReasoningParts` from the
/// frozen provider, else `excerpts::DEFAULT_MAX_PARTS`.
fn part_ceiling(provider: &AuditProvider) -> usize {
    provider
        .bounds
        .get("maxReasoningParts")
        .and_then(Value::as_u64)
        .map(|value| value.clamp(1, 100_000) as usize)
        .unwrap_or(excerpts::DEFAULT_MAX_PARTS)
}

/// Per-part byte budget derived from the frozen seat budget: every lens of the
/// provider's bundle reads the same part in one seat, so the seat carries the
/// part's excerpts once plus each lens's own packet overhead. The cap is a
/// function of the frozen coverage config and review context only, so every
/// lens of a bundle derives the same cap and the same parts (and keeps sharing
/// seats). `None` without a frozen coverage config (legacy plans).
fn seat_part_budget(provider: &AuditProvider) -> Option<excerpts::PartBudget> {
    let coverage = provider.configuration.get("coverage")?;
    let seat_tokens = coverage.get("seatTokenBudget").and_then(Value::as_u64)?;
    let lenses = coverage
        .get("bundleLensCount")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 16) as usize;
    let context_bytes = provider
        .configuration
        .get("reasoning")
        .and_then(|reasoning| reasoning.get("reviewContext"))
        .and_then(|context| serde_json::to_vec(context).ok())
        .map_or(0, |bytes| bytes.len());
    Some(excerpts::PartBudget {
        cap_bytes: coverage_plan::seat_part_cap_bytes(seat_tokens, lenses, context_bytes),
        listing_copies: 3 * lenses,
    })
}

fn trigger_evidence_with_source(
    source: &excerpts::SourceReader<'_>,
    provider: &AuditProvider,
    inventory: &InventoryEnvelope,
    denominator_paths: &[String],
) -> Result<Option<Value>, AuditError> {
    let Some(lens) = lens_plan::lens_id_for_provider(&provider.id) else {
        return Ok(None);
    };
    if !lens_plan::is_conditional_lens_provider(&provider.id) {
        return Ok(None);
    }
    let evidence = match provider.configuration.get("triggerEvidence") {
        Some(evidence) => evidence.clone(),
        None => {
            let paths = inventory.paths().map(str::to_owned).collect::<Vec<_>>();
            let Some(evaluation) =
                triggers::evaluate_with_head(lens, &paths, &|path| source.head(path))
            else {
                return Ok(None);
            };
            let source_sides = source.source_sides();
            let source_sides = source_sides
                .into_iter()
                .filter(|(path, _)| paths.contains(path))
                .collect();
            let mut evidence =
                evaluation.snapshot_with_source_sides(&inventory.digest, &paths, &source_sides)?;
            evidence["binding"] = json!("unfrozen");
            evidence
        }
    };
    if provider.configuration.contains_key("triggerEvidence") {
        let mut unsigned = evidence.clone();
        let digest = unsigned
            .as_object_mut()
            .and_then(|object| object.remove("digest"));
        let expected =
            canonical_digest(&unsigned).map_err(|error| AuditError::Invalid(error.to_string()))?;
        let checked: BTreeSet<&str> = inventory.paths().collect();
        let actual_sides = source.source_sides();
        let actual_sides: BTreeMap<_, _> = actual_sides
            .into_iter()
            .filter(|(path, _)| checked.contains(path.as_str()))
            .collect();
        let checked_digest =
            canonical_digest(&checked).map_err(|error| AuditError::Invalid(error.to_string()))?;
        if digest.as_ref().and_then(Value::as_str) != Some(expected.as_str())
            || evidence.get("checkedPathsDigest").and_then(Value::as_str)
                != Some(checked_digest.as_str())
            || evidence
                .get("sourceSides")
                .cloned()
                .unwrap_or_else(|| json!({}))
                != json!(actual_sides)
            || evidence.get("lens").and_then(Value::as_str) != Some(lens)
        {
            return Err(AuditError::Invalid(format!(
                "provider {} trigger snapshot binding mismatch",
                provider.id
            )));
        }
    }
    let witnesses = evidence
        .get("mandatoryWitnessPaths")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            AuditError::Invalid(format!(
                "provider {} missing trigger witnesses",
                provider.id
            ))
        })?;
    let denominator: BTreeSet<&str> = denominator_paths.iter().map(String::as_str).collect();
    let frozen = provider
        .configuration
        .get("coverage")
        .and_then(coverage_plan::FrozenCoverage::from_value);
    for witness in witnesses {
        let path = witness
            .as_str()
            .ok_or_else(|| AuditError::Invalid("invalid trigger witness path".into()))?;
        if !denominator.contains(path)
            || frozen.as_ref().is_some_and(|coverage| {
                !coverage.review_set.contains(path)
                    && !(coverage.bounded && coverage.mandatory_deferred.contains(path))
            })
        {
            return Err(AuditError::Invalid(format!(
                "provider {} omits mandatory trigger witness {path}",
                provider.id
            )));
        }
    }
    if evidence.get("inventoryDigest").and_then(Value::as_str) != Some(inventory.digest.as_str()) {
        return Err(AuditError::SourceDrift(format!(
            "provider {} trigger inventory changed",
            provider.id
        )));
    }
    if evidence.get("fired").and_then(Value::as_bool) == Some(true) && witnesses.is_empty() {
        return Err(AuditError::Invalid(format!(
            "provider {} fired trigger has no witness",
            provider.id
        )));
    }
    Ok(Some(evidence))
}

/// Every scanner candidate belongs to one domain partition. Only security
/// uses threat adjudication; other domains use their existing lens contracts.
pub fn candidate_domain_partitions(candidates: &[ScannerCandidate]) -> Value {
    let mut partitions: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for candidate in candidates {
        let actual_domain = security_adjudication::effective_candidate_domain(candidate);
        let domain = if candidate_routing::target_lens(actual_domain).is_some() {
            actual_domain
        } else {
            "unknown"
        };
        partitions
            .entry(domain)
            .or_default()
            .push(candidate.finding_id.as_str());
    }
    let partitions = partitions.into_iter().map(|(domain, mut ids)| {
        ids.sort_unstable();
        let lens = candidate_routing::target_lens(domain);
        json!({
            "domain": domain,
            "candidateIds": ids,
            "targetLens": lens,
            "semanticReviewContract": lens.and_then(lens_plan::semantic_review_contract),
            "status": if domain == "security" { "candidate-adjudication" } else if lens.is_some() { "pending-lens-review" } else { "domain-review-unavailable" },
            "adjudicationDomainContract": if domain == "security" { json!(["threatModel", "attackerControl", "reachability", "impact", "proof", "evidence", "devilsAdvocate"]) } else { Value::Null },
        })
    }).collect::<Vec<_>>();
    json!({"schemaVersion": 1, "candidateCount": candidates.len(), "partitions": partitions})
}

/// Gaps packet construction can establish without claiming host delivery.
/// Ingest & direct host execution must carry these into terminal state.
pub fn required_packet_gaps(request: &ReasoningInvocation) -> Vec<String> {
    let mut gaps = Vec::new();
    if request.provider_id == ADJUDICATOR_PROVIDER_ID
        && request
            .packet
            .get("scannerCandidates")
            .is_none_or(Value::is_null)
    {
        gaps.push("scanner-candidates-unavailable".into());
    }
    if let Some(trigger) = request
        .packet
        .get("triggerEvidence")
        .filter(|value| !value.is_null())
    {
        if trigger.get("binding").and_then(Value::as_str) == Some("unfrozen") {
            gaps.push("trigger-evidence-unfrozen".into());
        }
        for path in trigger
            .get("unavailablePaths")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            gaps.push(format!("trigger-check-unavailable:{path}"));
        }
    }
    for omission in request
        .packet
        .pointer("/excerptCoverage/omittedPaths")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        gaps.push(format!(
            "reasoning-materialization-omitted:{}:{}",
            omission
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("unknown"),
            omission
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
        ));
    }
    for path in request
        .packet
        .pointer("/excerptCoverage/truncatedPaths")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        gaps.push(format!("reasoning-materialization-truncated:{path}"));
    }
    if request
        .packet
        .pointer("/part/overCeiling")
        .is_some_and(|value| !value.is_null())
    {
        gaps.push("reasoning-materialization-part-ceiling".into());
    }
    for partition in request
        .packet
        .pointer("/candidateRouting/partitions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if partition.get("status").and_then(Value::as_str) == Some("domain-review-unavailable") {
            gaps.push(format!(
                "candidate-domain-review-unavailable:{}",
                partition
                    .get("domain")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
            ));
        }
    }
    for route in request
        .packet
        .pointer("/candidateRouting/routes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if route.get("status").and_then(Value::as_str) == Some("domain-review-unavailable") {
            gaps.push(format!(
                "candidate-route-unavailable:{}:{}",
                route
                    .get("provider")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown"),
                route
                    .get("candidateId")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
            ));
        }
    }
    gaps
}

/// Expected excerpt identities for a transport delivery receipt. This records
/// exact materialized chunk bytes/ranges; it makes no claim about reading.
pub fn delivery_chunk_manifest(request: &ReasoningInvocation) -> Result<Vec<Value>, String> {
    let mut chunks = Vec::new();
    for excerpt in request
        .packet
        .get("excerpts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        chunks.push(json!({
            "path": excerpt.get("path"),
            "sourceSide": excerpt.get("sourceSide").and_then(Value::as_str).unwrap_or("selected"),
            "chunk": excerpt.get("chunk"),
            "chunks": excerpt.get("chunks"),
            "startLine": excerpt.get("startLine"),
            "endLine": excerpt.get("endLine"),
            "excerptDigest": canonical_digest(excerpt).map_err(|error| error.to_string())?,
        }));
    }
    Ok(chunks)
}

/// Validate host-reported delivery bindings. Caller must authenticate this
/// record through trusted host transport before using it; model-authored
/// metadata is never a transport receipt. Delivery still does not prove review.
pub fn validate_delivery_evidence(
    request: &ReasoningInvocation,
    evidence: &Value,
) -> Result<(), String> {
    if evidence.get("schemaVersion").and_then(Value::as_u64) != Some(1)
        || evidence.get("kind").and_then(Value::as_str) != Some("legion-evidence-delivery")
        || evidence.get("source").and_then(Value::as_str) != Some("host-transport")
        || evidence
            .get("receiptId")
            .and_then(Value::as_str)
            .is_none_or(|id| id.trim().is_empty())
        || evidence.get("requestId").and_then(Value::as_str) != Some(request.request_id.as_str())
        || evidence.get("complete").and_then(Value::as_bool) != Some(true)
        || evidence.get("truncated").and_then(Value::as_bool) != Some(false)
    {
        return Err("missing or incomplete host delivery evidence".into());
    }
    let digest = canonical_digest(&request.packet).map_err(|error| error.to_string())?;
    let bytes = canonical_json_bytes(&request.packet)
        .map_err(|error| error.to_string())?
        .len() as u64;
    if evidence.get("packetDigest").and_then(Value::as_str) != Some(digest.as_str()) {
        return Err("delivery evidence does not bind exact packet digest".into());
    }
    let encoding = evidence
        .get("transportEncoding")
        .and_then(Value::as_str)
        .unwrap_or("literal-packet-v1");
    let projected_packet;
    let expected_packet = if matches!(
        encoding,
        "audit-packet-reference-v1" | "shared-audit-packet-reference-v1"
    ) {
        crate::review_runtime::projection::validate(request, &evidence["projection"])?;
        if evidence.get("deliveredPacketBytes").is_some()
            || evidence
                .get("physicalRequestBytes")
                .and_then(Value::as_u64)
                .is_none_or(|bytes| bytes == 0)
            || evidence
                .get("physicalRequestDigest")
                .and_then(Value::as_str)
                .is_none_or(|digest| {
                    digest.strip_prefix("sha256:").is_none_or(|hex| {
                        hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
                })
            || evidence.get("physicalRequestDigest")
                != evidence.pointer("/host/physicalRequestDigest")
            || evidence.get("physicalRequestBytes")
                != evidence.pointer("/host/physicalRequestBytes")
        {
            return Err("projected delivery must bind actual physical transport separately from logical reconstruction".into());
        }
        projected_packet = crate::review_runtime::projection::packet(request)
            .map_err(|error| error.to_string())?
            .0;
        &projected_packet
    } else {
        &request.packet
    };
    match encoding {
        "audit-packet-reference-v1" => {}
        "literal-packet-v1" => {
            if evidence.get("deliveredPacketBytes").and_then(Value::as_u64) != Some(bytes) {
                return Err("literal delivery evidence does not bind exact packet bytes".into());
            }
        }
        "shared-context-v1" | "shared-audit-packet-reference-v1" => {
            let reconstruction = evidence
                .get("reconstruction")
                .ok_or_else(|| "shared delivery reconstruction missing".to_owned())?;
            let shared = reconstruction
                .get("sharedContext")
                .and_then(Value::as_object)
                .ok_or_else(|| "shared delivery context missing".to_owned())?;
            let compact = reconstruction
                .get("compactPacket")
                .and_then(Value::as_object)
                .ok_or_else(|| "shared delivery compact packet missing".to_owned())?;
            if !shared.contains_key("excerpts")
                || shared.iter().any(|(field, value)| {
                    !ingest::SHARED_PACKET_FIELDS.contains(&field.as_str())
                        || expected_packet.get(field) != Some(value)
                })
            {
                return Err("shared delivery must preserve exact whitelisted packet fields".into());
            }
            let shared_digest = canonical_digest(shared).map_err(|error| error.to_string())?;
            if evidence.get("sharedContextDigest").and_then(Value::as_str)
                != Some(shared_digest.as_str())
                || evidence
                    .get("reconstructedPacketBytes")
                    .and_then(Value::as_u64)
                    != Some(
                        canonical_json_bytes(expected_packet)
                            .map_err(|error| error.to_string())?
                            .len() as u64,
                    )
                || evidence.get("deliveredPacketBytes").is_some()
                || evidence
                    .get("physicalRequestBytes")
                    .and_then(Value::as_u64)
                    .is_none_or(|count| count == 0)
                || evidence
                    .get("physicalRequestDigest")
                    .and_then(Value::as_str)
                    .is_none_or(|digest| {
                        digest.strip_prefix("sha256:").is_none_or(|hex| {
                            hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit())
                        })
                    })
            {
                return Err("shared delivery physical/logical byte binding invalid".into());
            }
            let mut restored = compact.clone();
            for (field, value) in compact {
                if let Some(reference) = value.get("$sharedContext") {
                    if !ingest::SHARED_PACKET_FIELDS.contains(&field.as_str())
                        || value.as_object().is_none_or(|object| object.len() != 1)
                        || reference.as_str() != Some(field.as_str())
                    {
                        return Err(
                            "shared delivery reference must name its exact top-level field".into(),
                        );
                    }
                    restored.insert(
                        field.clone(),
                        shared
                            .get(field)
                            .cloned()
                            .ok_or_else(|| "shared delivery reference is unavailable".to_owned())?,
                    );
                }
            }
            if Value::Object(restored) != *expected_packet {
                return Err("shared delivery cannot reconstruct exact original packet".into());
            }
        }
        _ => return Err("unsupported delivery transport encoding".into()),
    }
    let chunks = evidence
        .get("chunks")
        .and_then(Value::as_array)
        .ok_or_else(|| "delivery evidence missing chunk manifest".to_owned())?;
    let expected = delivery_chunk_manifest(request)?;
    let identities = |items: &[Value]| -> Result<BTreeSet<String>, String> {
        items
            .iter()
            .map(|item| canonical_digest(item).map_err(|error| error.to_string()))
            .collect()
    };
    let delivered = identities(chunks)?;
    let required = identities(&expected)?;
    if delivered.len() != chunks.len() || required.len() != expected.len() || delivered != required
    {
        return Err("delivery evidence omits, duplicates or changes excerpt chunks".into());
    }
    Ok(())
}

/// Borrowed inputs shared by every packet-building step for one provider.
#[derive(Clone, Copy)]
struct InvocationInputs<'a, 'b> {
    plan: &'a FrozenPlan,
    provider: &'a AuditProvider,
    inventory: &'a InventoryEnvelope,
    denominator: &'a InventoryDenominator,
    invocation_epoch: &'a str,
    source: &'a excerpts::SourceReader<'b>,
}

/// Builds every packet part for one provider. The frozen denominator is
/// partitioned deterministically (stable path order) so each denominator path
/// is homed in exactly one part; a provider whose denominator fits one part
/// yields exactly one invocation with the pre-continuation packet shape (no
/// `part` key). Every part carries the full frozen denominator in its
/// envelope, so the plan digest binding and receipt denominator checks are
/// identical for every part.
fn build_invocations(
    inputs: InvocationInputs<'_, '_>,
    sizer: &mut crate::review_runtime::InitialRequestSizer,
    scanner_candidates: Option<&[ScannerCandidate]>,
    allow_deferred: bool,
) -> Result<(Vec<ReasoningInvocation>, Option<Value>), AuditError> {
    let InvocationInputs {
        plan,
        provider,
        invocation_epoch,
        ..
    } = inputs;
    if let Some(candidates) = scanner_candidates {
        candidate_routing::validate_identities(candidates).map_err(AuditError::Invalid)?;
    }
    // Pending sampled work may exceed one physical call: retain its exact
    // logical packets so dispatch can defer them explicitly & admit other
    // lenses. In-process invocation & exhaustive requests still refuse.
    let allow_deferred = allow_deferred
        && provider
            .configuration
            .get("coverage")
            .and_then(coverage_plan::FrozenCoverage::from_value)
            .is_some_and(|coverage| coverage.is_sampled());
    let budget = seat_part_budget(provider);
    let target = provider
        .configuration
        .get("coverage")
        .and_then(|coverage| coverage.get("seatTokenBudget"))
        .and_then(Value::as_u64)
        .map(ingest::physical_planning_input_bytes);
    let (Some(target), Some(budget)) = (target, budget) else {
        return build_invocations_with_budget(inputs, scanner_candidates, budget);
    };
    let mut build_uncached = |budget, source_only, docs| {
        let mut built = build_invocations_with_docs(inputs, scanner_candidates, budget, docs)?;
        if source_only {
            for (index, request) in built.0.iter_mut().enumerate() {
                request.packet["candidateContext"] = json!([]);
                number_continuation(request, index + 1, part_ceiling(provider), false)?;
                refresh_request_identity(request, invocation_epoch)?;
            }
        }
        let (largest, fits) = measure_invocations_required(&built.0, provider, sizer)?;
        // A non-fit reports its real byte requirement, floored just above the
        // target so every `<= target` comparison still reads it as a non-fit.
        let largest = if fits {
            largest
        } else {
            largest.max(target.saturating_add(1))
        };
        Ok((built, largest))
    };
    // Sizing probes repeat identical (budget, source_only, docs) materializations
    // across the normalized and exact searches; build each distinct one once.
    let mut memo = Vec::new();
    let mut build = |budget: Option<excerpts::PartBudget>,
                     source_only: bool,
                     docs: packet_context::DocBudget| {
        memoized(&mut memo, (budget, source_only, docs), || {
            build_uncached(budget, source_only, docs)
        })
    };
    // Lenses of one bundle must derive the same excerpt parts so they keep
    // sharing seats. Their own pattern-card overhead differs by lens, so first
    // search the cap with every lens charged the largest possible card
    // overhead (only when the exact original packet does not already fit).
    // That measure never underestimates the real request, so any fit
    // it finds is a real fit; when it cannot fit, fall back to exact sizing.
    let first = build(Some(budget), false, packet_context::DocBudget::Full)?;
    if first.1 <= target {
        return Ok(first.0);
    }
    // Lens documentation is the first thing to give: shrink, then omit it
    // (with a recorded status) before any source excerpt budget is reduced.
    // Architecture keeps its own unchanged documentation set.
    let mut docs = packet_context::DocBudget::Full;
    if provider.id != "reasoning.architecture"
        && first
            .0
             .0
            .iter()
            .any(|request| request.packet.get("docContext").is_some())
    {
        for level in [
            packet_context::DocBudget::Half,
            packet_context::DocBudget::Omitted,
        ] {
            let attempt = build(Some(budget), false, level)?;
            if attempt.1 <= target {
                return Ok(attempt.0);
            }
            docs = level;
        }
    }
    let card_reserve =
        pattern_cards::max_card_bytes_bound(Some(pattern_cards::packet_card_budget_bytes(target)));
    let (normalized_built, normalized_largest) =
        refine_packet_materialization(budget, target, |budget| {
            let (built, largest) = build(Some(budget), false, docs)?;
            let own_cards = built
                .0
                .iter()
                .map(|request| pattern_cards::bound_card_bytes(&request.packet["lensPlan"]))
                .min()
                .unwrap_or(0);
            let normalized = largest.saturating_add(card_reserve.saturating_sub(own_cards));
            Ok((built, normalized))
        })?;
    if normalized_largest <= target {
        return Ok(normalized_built);
    }
    let mut full_attempts = 0;
    let (built, largest) = refine_packet_materialization(budget, target, |budget| {
        full_attempts += 1;
        build(Some(budget), false, docs)
    })?;
    if largest <= target {
        return Ok(built);
    }
    // Refine only source once candidates make their original ownership
    // physically impossible. Promotion still sees the complete scanner set.
    let separate_candidates = provider.id != ADJUDICATOR_PROVIDER_ID
        && scanner_candidates.is_some_and(|candidates| {
            !candidate_routing::routed_candidates(&provider.id, candidates).is_empty()
        });
    let (built, largest) = if separate_candidates {
        // A failed full-context search consumes its original & minimum
        // probes. Reuse the remaining eight-probe allowance for source only.
        refine_packet_materialization_with_limit(
            budget,
            target,
            8usize.saturating_sub(full_attempts),
            |budget| build(Some(budget), true, docs),
        )?
    } else {
        (built, largest)
    };
    if largest > target && !allow_deferred {
        return Err(AuditError::BoundExceeded(format!(
            "audit packet for {} cannot fit: initial model-visible input estimate needs at least {largest} bytes; seat allows {target} input bytes while retaining minimum meaningful output & planning headroom. Increase seatTokenBudget or narrow scope; selected coverage was not truncated",
            provider.id
        )));
    }
    if separate_candidates {
        append_candidate_parts(
            built,
            plan,
            provider,
            invocation_epoch,
            scanner_candidates.unwrap(),
            sizer,
            allow_deferred,
        )
    } else {
        Ok(built)
    }
}

fn invocation_work(request: &ReasoningInvocation, provider: &AuditProvider) -> PendingLensWork {
    PendingLensWork {
        provider_id: provider.id.clone(),
        lens_ids: provider.lens_ids.clone(),
        status: "pending-host".into(),
        request: request.clone(),
        promotion: None,
    }
}

/// An over-host-ceiling or output-starved packet is also an input non-fit.
fn measure_invocations(
    requests: &[ReasoningInvocation],
    provider: &AuditProvider,
    sizer: &mut crate::review_runtime::InitialRequestSizer,
) -> Result<u64, AuditError> {
    let (largest, fits) = measure_invocations_required(requests, provider, sizer)?;
    Ok(if fits { largest } else { u64::MAX })
}

/// Largest measured byte requirement across `requests` and whether every
/// request fits the physical bounds. A non-fit reports the real requirement
/// (host envelope bytes when that bound is the one exceeded, else model input).
fn measure_invocations_required(
    requests: &[ReasoningInvocation],
    provider: &AuditProvider,
    sizer: &mut crate::review_runtime::InitialRequestSizer,
) -> Result<(u64, bool), AuditError> {
    let per_call = provider
        .configuration
        .get("coverage")
        .and_then(|coverage| coverage.get("seatTokenBudget"))
        .and_then(Value::as_u64)
        .unwrap_or(u64::MAX);
    let ceiling = ingest::dispatch_output_tokens(per_call);
    let mut largest = 0;
    let mut all_fit = true;
    for request in requests {
        let sizes = sizer.request_sizes(&[invocation_work(request, provider)])?;
        let minimum = ingest::minimum_output_tokens(ceiling, 1)
            .max(candidate_routing::disposition_output_tokens(request));
        let envelope_over =
            sizes.host_envelope_bytes > crate::review_runtime::MAX_REQUEST_BYTES as u64;
        if envelope_over
            || ingest::fitting_output_tokens(
                per_call,
                ceiling,
                sizes.model_visible_input_bytes,
                minimum,
            )
            .is_none()
        {
            all_fit = false;
        }
        largest = largest.max(if envelope_over {
            sizes
                .host_envelope_bytes
                .max(sizes.model_visible_input_bytes)
        } else {
            sizes.model_visible_input_bytes
        });
    }
    Ok((largest, all_fit))
}

fn refresh_request_identity(
    request: &mut ReasoningInvocation,
    epoch: &str,
) -> Result<(), AuditError> {
    let signature = if request.plan_signature.is_empty() {
        Value::Null
    } else {
        json!(request.plan_signature)
    };
    request.request_id = canonical_digest(&json!({
        "invocationEpoch": epoch, "packetDigest": canonical_digest(&request.packet)
            .map_err(|error| AuditError::Invalid(error.to_string()))?,
        "providerId": request.provider_id, "contract": request.contract,
        "planDigest": request.plan_digest, "planSignature": signature,
        "repositoryId": request.repository_id, "inventoryGeneration": request.inventory_generation,
        "inventoryDigest": request.inventory_digest, "denominatorDigest": request.denominator_digest,
        "denominatorCount": request.denominator_count, "denominatorPaths": request.denominator_paths,
    })).map_err(|error| AuditError::Invalid(error.to_string()))?;
    Ok(())
}

fn number_continuation(
    request: &mut ReasoningInvocation,
    number: usize,
    total: usize,
    candidate: bool,
) -> Result<(), AuditError> {
    if request.packet.get("part").is_none_or(Value::is_null) {
        let paths = request
            .packet
            .pointer("/excerptCoverage/selectedPaths")
            .cloned()
            .unwrap_or(json!([]));
        request.packet["part"] = json!({"pathsDigest": canonical_digest(&paths)
            .map_err(|error| AuditError::Invalid(error.to_string()))?, "paths": paths,
            "continuedPaths": [], "overCeiling": null,
            "indexFile": format!("{}.index.json", request.provider_id)});
    }
    let part = &mut request.packet["part"];
    part["number"] = json!(number);
    part["total"] = json!(total);
    part["requiredParts"] = json!(total);
    part["findingIdPrefix"] = json!(format!("p{number:04}-"));
    if candidate {
        part["kind"] = json!("candidate-context");
    }
    Ok(())
}

fn append_candidate_parts(
    mut built: (Vec<ReasoningInvocation>, Option<Value>),
    plan: &FrozenPlan,
    provider: &AuditProvider,
    epoch: &str,
    candidates: &[ScannerCandidate],
    sizer: &mut crate::review_runtime::InitialRequestSizer,
    allow_deferred: bool,
) -> Result<(Vec<ReasoningInvocation>, Option<Value>), AuditError> {
    let routed = candidate_routing::routed_candidates(&provider.id, candidates);
    let max_parts = part_ceiling(provider);
    let source_part_count = built.0.len();
    let mut template =
        built.0.first().cloned().ok_or_else(|| {
            AuditError::Invalid("candidate continuation has no source packet".into())
        })?;
    let domain_contract = template.packet.pointer("/lensPlan/domainContract").cloned();
    template.packet["excerpts"] = json!([]);
    template.packet["lensPlan"] = lens_plan_for_part_budgeted(
        lens_plan::lens_plan_packet_value(&provider.id).as_ref(),
        &[],
        provider_card_budget(provider),
    )
    .unwrap_or(Value::Null);
    if let (Some(domain_contract), Some(plan)) =
        (domain_contract, template.packet["lensPlan"].as_object_mut())
    {
        plan.insert("domainContract".into(), domain_contract);
    }
    template.packet["reviewContext"] = packet_context::review_context(plan, provider, &[])?;
    for field in [
        "selectedPaths",
        "materializedPaths",
        "examinedPaths",
        "chunkedPaths",
        "omittedPaths",
        "truncatedPaths",
        "aliasedPaths",
    ] {
        template.packet["excerptCoverage"][field] = json!([]);
    }
    template.packet["excerptCoverage"]["basis"] = json!("candidate-context");
    template.packet["part"] = Value::Null;
    number_continuation(&mut template, max_parts, max_parts, true)?;
    let mut offset = 0;
    while offset < routed.len() {
        if built.0.len() >= max_parts {
            return Err(AuditError::BoundExceeded(format!("candidate context for {} requires more than maxReasoningParts {max_parts}; first unscheduled identity {}:{}", provider.id, routed[offset].provider, routed[offset].finding_id)));
        }
        // Longest fitting prefix, preserving frozen records & order exactly.
        let mut low = 0;
        let mut high = routed.len() - offset;
        while low < high {
            let count = low + (high - low).div_ceil(2);
            template.packet["candidateContext"] = json!(&routed[offset..offset + count]);
            refresh_request_identity(&mut template, epoch)?;
            if measure_invocations(std::slice::from_ref(&template), provider, sizer)? != u64::MAX {
                low = count;
            } else {
                high = count - 1;
            }
        }
        if low == 0 {
            template.packet["candidateContext"] = json!(&routed[offset..offset + 1]);
            refresh_request_identity(&mut template, epoch)?;
            let sizes = sizer.request_sizes(&[invocation_work(&template, provider)])?;
            return Err(AuditError::BoundExceeded(format!("candidate {}:{} for {} requires model input {} bytes, host envelope {} bytes & mandatory disposition {} tokens; frozen seat/output/host bounds refuse this indivisible record", routed[offset].provider, routed[offset].finding_id, provider.id, sizes.model_visible_input_bytes, sizes.host_envelope_bytes, candidate_routing::disposition_output_tokens(&template))));
        }
        template.packet["candidateContext"] = json!(&routed[offset..offset + low]);
        built.0.push(template.clone());
        offset += low;
    }
    let total = built.0.len();
    for (index, request) in built.0.iter_mut().enumerate() {
        let candidate = request.packet.pointer("/part/kind").and_then(Value::as_str)
            == Some("candidate-context");
        number_continuation(request, index + 1, total, candidate)?;
        refresh_request_identity(request, epoch)?;
        if candidate && !candidate_routing::is_candidate_part(request) {
            return Err(AuditError::Invalid("candidate continuation requires complete evidence-bound records for its target provider".into()));
        }
    }
    for (index, request) in built.0.iter().enumerate() {
        // Sampled source work may remain explicitly deferred. Appended
        // candidate continuations always satisfy every physical bound.
        if allow_deferred && index < source_part_count {
            continue;
        }
        if measure_invocations(std::slice::from_ref(request), provider, sizer)? == u64::MAX {
            return Err(AuditError::BoundExceeded(format!(
                "final candidate continuations for {} exceed frozen physical request bounds",
                provider.id
            )));
        }
    }
    Ok(built)
}

/// Return the cached value for `key`, computing & storing it on first use.
/// Errors are never cached. Lookup is by `PartialEq`, so keys need no `Hash`.
fn memoized<K: PartialEq, V: Clone>(
    cache: &mut Vec<(K, V)>,
    key: K,
    compute: impl FnOnce() -> Result<V, AuditError>,
) -> Result<V, AuditError> {
    if let Some((_, value)) = cache.iter().find(|(cached, _)| *cached == key) {
        return Ok(value.clone());
    }
    let value = compute()?;
    cache.push((key, value.clone()));
    Ok(value)
}

/// At most eight measured materializations: original, minimum, then six
/// bracket probes. Keep the fullest measured fit; a minimum-sized probe is
/// never the final choice merely because an iteration limit was reached.
/// No monotonicity assumption can admit an unmeasured or oversized packet.
fn refine_packet_materialization<T>(
    budget: excerpts::PartBudget,
    target: u64,
    measure: impl FnMut(excerpts::PartBudget) -> Result<(T, u64), AuditError>,
) -> Result<(T, u64), AuditError> {
    refine_packet_materialization_with_limit(budget, target, 8, measure)
}

fn refine_packet_materialization_with_limit<T>(
    budget: excerpts::PartBudget,
    target: u64,
    attempts: usize,
    mut measure: impl FnMut(excerpts::PartBudget) -> Result<(T, u64), AuditError>,
) -> Result<(T, u64), AuditError> {
    let original = measure(budget)?;
    if original.1 <= target || budget.cap_bytes <= 1 || attempts <= 1 {
        return Ok(original);
    }
    let minimum = measure(excerpts::PartBudget {
        cap_bytes: 1,
        ..budget
    })?;
    if minimum.1 > target {
        return Ok(minimum);
    }
    let mut best = minimum;
    let mut fit_cap = 1;
    let mut over_cap = budget.cap_bytes;
    for _ in 0..attempts.saturating_sub(2) {
        if over_cap - fit_cap <= 1 {
            break;
        }
        let cap_bytes = fit_cap + (over_cap - fit_cap) / 2;
        let candidate = measure(excerpts::PartBudget {
            cap_bytes,
            ..budget
        })?;
        if candidate.1 <= target {
            fit_cap = cap_bytes;
            best = candidate;
        } else {
            over_cap = cap_bytes;
        }
    }
    Ok(best)
}

fn selected_part_source_paths(part: Option<&excerpts::ExcerptPart>) -> Vec<String> {
    // A continuation still carries selected source even though another part
    // owns its denominator path. Include omissions homed in this part, too.
    part.into_iter()
        .flat_map(|part| {
            part.paths
                .iter()
                .chain(part.excerpts.iter().map(|excerpt| &excerpt.path))
        })
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Build the frozen domain-contract set from `.legion/domain-contracts/*`
/// (see `domain_contract::DOMAIN_CONTRACT_DIR`). `None` only when no contract
/// file is declared and none is required; a declared-but-unreadable file or a
/// required-but-missing set is an unresolved boundary inside the set.
fn domain_contract_set(
    source: &excerpts::SourceReader<'_>,
    inventory: &InventoryEnvelope,
    provider: &AuditProvider,
) -> Option<crate::domain_contract::DomainContractSet> {
    use crate::domain_contract as dc;
    let required = dc::contracts_required(inventory)
        || provider
            .configuration
            .get("domainContractsRequired")
            .and_then(Value::as_bool)
            == Some(true);
    let inputs = dc::contract_inputs_from_inventory(inventory, |path| {
        source
            .read(path, dc::DOMAIN_CONTRACT_MAX_BYTES)
            .ok()
            .map(|(bytes, _)| bytes)
    });
    if inputs.is_empty() && !required {
        return None;
    }
    Some(dc::DomainContractSet::build(
        &inputs,
        &[dc::inventory_snapshot(inventory)],
        required,
    ))
}

/// As `lens_plan_for_part`, spending at most `card_budget` bytes on pattern
/// cards when the provider's seat is frozen (see `provider_card_budget`).
fn lens_plan_for_part_budgeted(
    lens_plan: Option<&Value>,
    source_paths: &[String],
    card_budget: Option<u64>,
) -> Option<Value> {
    lens_plan.map(|lens_plan| {
        let mut bound = lens_plan.clone();
        pattern_cards::bind_packet_cards_to_paths_budgeted(&mut bound, source_paths, card_budget);
        bound
    })
}

/// Per-packet pattern-card byte budget derived from the provider's frozen seat
/// input target; `None` when the provider freezes no seat budget.
fn provider_card_budget(provider: &AuditProvider) -> Option<u64> {
    provider
        .configuration
        .get("coverage")
        .and_then(|coverage| coverage.get("seatTokenBudget"))
        .and_then(Value::as_u64)
        .map(|seat| {
            pattern_cards::packet_card_budget_bytes(ingest::physical_planning_input_bytes(seat))
        })
}

fn build_invocations_with_budget(
    inputs: InvocationInputs<'_, '_>,
    scanner_candidates: Option<&[ScannerCandidate]>,
    part_budget: Option<excerpts::PartBudget>,
) -> Result<(Vec<ReasoningInvocation>, Option<Value>), AuditError> {
    build_invocations_with_docs(
        inputs,
        scanner_candidates,
        part_budget,
        packet_context::DocBudget::Full,
    )
}

#[cfg(test)]
mod tests;
