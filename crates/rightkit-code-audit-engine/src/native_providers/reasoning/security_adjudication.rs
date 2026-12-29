//! Port of `src/adapters/security-adjudication.mjs`.
//!
//! Enforces the independence rule for the security lens: no generator may
//! close its own finding.  A candidate raised by provider P and context C
//! must be adjudicated by a different provider in a different context, and
//! a surviving verdict (`TRUE_POSITIVE` / `LIKELY_TRUE_POSITIVE`) must carry
//! the same evidentiary bar the JS adapter required: threat model,
//! reachability, impact, attacker control above `unproven`, proof, evidence
//! strength above `possible`, and a devil's-advocate false-positive
//! challenge.  Digests are computed the same way the rest of the reasoning
//! protocol computes them: canonical JSON over the object with the digest
//! field itself excluded.
//!
//! ## Isolation and content integrity
//!
//! Presence of a field is not an assessment. A batch of scanner candidates is
//! exposed as one work item per candidate ([`adjudication_work_items`]): each
//! child packet carries only that candidate's evidence and is bound to a
//! deterministic batch/candidate digest. Its `contextId` is a requested label,
//! not evidence that a host actually created a fresh context. Verdicts that
//! name a context are checked against the issued label; that check does not
//! attest context isolation. The batch entry point only fans out to those
//! per-candidate items.
//!
//! Verdict text must be meaningful ([`SecurityAdjudicationError`] variants
//! `EmptyField`, `PlaceholderContent`, `ThinContent`, `DuplicateContent`), and a
//! surviving verdict must reference the candidate's path or sink and cite an
//! evidence location inside the candidate's file.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path},
};

use rightkit_evidence_contracts::{canonical_digest, canonical_json_bytes, ProviderResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

mod security_adjudication_part1;
pub use security_adjudication_part1::{
    adjudicate_scanner_candidates, adjudicate_scanner_candidates_scoped, adjudication_batches,
    build_adjudication_plan, cluster_candidates, confirmed_findings, confirmed_paths,
    evaluate_adjudication, location_fingerprint, stage_observation, stage_work_item,
    triage_candidates, validate_stage_observations, AdjudicationLedger, AdjudicationOutcome,
    AdjudicationPlan, AutoTriaged, Batch, Cluster, StageCount, StageItem, TriageContext,
    TriageOutcome, DETERMINISTIC_BASIS, MAX_BATCH_TOKENS, MAX_CLUSTERS_PER_BATCH,
    SPOT_CHECK_PERCENT, STAGE_BATCH, STAGE_CONFIRMATION, STAGE_INDIVIDUAL, STAGE_SPOT_CHECK,
    TRIAGE_RULE_NATIVE_RESOLVED, TRIAGE_RULE_PATH_EXCLUDED, TRIAGE_RULE_PLACEHOLDER,
};
use security_adjudication_part1::{
    check_binding, chrono_now_rfc3339, digest_of, individual_reason, lower_path,
    spot_check_selection, stage_item, validate_stage, Requirement,
};
pub(crate) use security_adjudication_part1::{
    outstanding_batch, outstanding_contested, outstanding_individual, outstanding_stage,
};
mod security_adjudication_part2;
use security_adjudication_part2::evaluate_internal;
pub use security_adjudication_part2::{
    confirmation_items, individual_review_items, required_items, spot_check_items,
};

/// The provider that adjudicates scanner candidates. It is never a candidate
/// generator, so adjudication is independent of generation by construction.
pub const ADJUDICATOR_PROVIDER_ID: &str = "legacy.security.adjudication";

/// Verdicts a security adjudication may reach. Mirrors the JS `VERDICTS` set.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SecurityVerdictKind {
    TruePositive,
    LikelyTruePositive,
    LikelyFalsePositive,
    FalsePositive,
    OutOfScope,
    HardeningGap,
    MisuseHazard,
}

impl SecurityVerdictKind {
    /// Verdicts that keep the finding alive and require variant analysis.
    pub fn is_surviving(self) -> bool {
        matches!(
            self,
            SecurityVerdictKind::TruePositive | SecurityVerdictKind::LikelyTruePositive
        )
    }

    /// Verdicts that keep a candidate alive in any form: every one of them
    /// needs a second, single-candidate fresh-context confirmation before it
    /// counts (scaled adjudication, D1).
    pub fn needs_confirmation(self) -> bool {
        matches!(
            self,
            SecurityVerdictKind::TruePositive
                | SecurityVerdictKind::LikelyTruePositive
                | SecurityVerdictKind::HardeningGap
                | SecurityVerdictKind::MisuseHazard
        )
    }

    /// Verdicts that dismiss a candidate.
    pub fn is_dismissal(self) -> bool {
        matches!(
            self,
            SecurityVerdictKind::FalsePositive
                | SecurityVerdictKind::LikelyFalsePositive
                | SecurityVerdictKind::OutOfScope
        )
    }
}

/// One canonical vocabulary, owned by `legion-contracts`: possible,
/// strong-inference, verified. Legacy `observed` and `candidate` spellings are
/// accepted on read and re-emitted canonically.
pub use rightkit_evidence_contracts::enums::EvidenceStrength;

/// Typed negative control (SEC 5.7, 9.4): the check that would have made the
/// claimed behavior disappear, and what happened when it was run or reasoned.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NegativeControl {
    /// What should differ or vanish in the control case.
    pub hypothesis: String,
    /// How the control was exercised (clean config, unprivileged principal,
    /// dangerous branch disabled, canonicalized path, ...).
    pub method: String,
    /// What was observed.
    pub outcome: String,
}

impl NegativeControl {
    pub fn is_complete(&self) -> bool {
        [&self.hypothesis, &self.method, &self.outcome]
            .iter()
            .all(|text| !text.trim().is_empty())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityCandidate {
    pub schema_version: u32,
    pub kind: String,
    pub id: String,
    pub provider: String,
    pub context_id: String,
    pub claim: String,
    #[serde(default)]
    pub alleged_root_cause: Option<String>,
    #[serde(default)]
    pub alleged_trigger: Option<String>,
    #[serde(default)]
    pub alleged_impact: Option<String>,
    pub evidence: Vec<Value>,
    pub generated_at: String,
}

/// Chain roles a candidate may declare (SEC 9.2). Unknown roles are rejected,
/// never silently dropped, so synthesis cannot lean on free-text roles.
pub const CANDIDATE_CHAIN_ROLES: &[&str] = &[
    "starter",
    "enabler",
    "amplifier",
    "pivot",
    "privilege-escalation",
    "terminal",
];

/// Security candidate v2 (SEC 9.2): a security primitive, not just a message.
/// Every typed field is optional on read so v1 generator output upgrades via
/// [`SecurityCandidateV2::from_value`]; absence means "not asserted", never
/// "none exist". A candidate never carries a verdict other than UNADJUDICATED.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityCandidateV2 {
    pub schema_version: u32,
    pub kind: String,
    pub id: String,
    pub provider: String,
    #[serde(default)]
    pub rule_id: String,
    pub claim: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_class: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sinks: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attacker_capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preconditions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trust_boundary_crossings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_controls: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub observed_controls: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chain_roles: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entrypoint_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asset_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncertainty: Vec<String>,
    /// Always `possible` or `strong-inference` at generation; a generator can
    /// never assert `verified`.
    #[serde(default)]
    pub evidence_strength: EvidenceStrength,
    pub verdict: String,
}

impl SecurityCandidateV2 {
    /// Read a v1 or v2 candidate object. Legacy `evidenceStrength` spellings
    /// (`candidate`, `observed`) map to the canonical enum; v1 objects get the
    /// typed fields defaulted empty and are re-emitted as schemaVersion 2.
    pub fn from_value(value: &Value) -> Result<Self, SecurityAdjudicationError> {
        let mut object = value
            .as_object()
            .cloned()
            .ok_or(SecurityAdjudicationError::IncompleteCandidate)?;
        object.insert("schemaVersion".into(), json!(2));
        object.insert("kind".into(), json!("security-candidate"));
        object
            .entry("verdict")
            .or_insert_with(|| json!("UNADJUDICATED"));
        if !object.contains_key("claim") {
            return Err(SecurityAdjudicationError::IncompleteCandidate);
        }
        let candidate: SecurityCandidateV2 = serde_json::from_value(Value::Object(object))
            .map_err(|error| SecurityAdjudicationError::MalformedVerdict {
                id: value
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("<unknown>")
                    .to_owned(),
                reason: error.to_string(),
            })?;
        candidate.validate()?;
        Ok(candidate)
    }

    /// Structural validation. Never infers: only rejects what is asserted
    /// wrongly.
    pub fn validate(&self) -> Result<(), SecurityAdjudicationError> {
        if self.id.trim().is_empty()
            || self.provider.trim().is_empty()
            || self.claim.trim().is_empty()
        {
            return Err(SecurityAdjudicationError::IncompleteCandidate);
        }
        if self.verdict != "UNADJUDICATED" || self.evidence_strength == EvidenceStrength::Verified {
            return Err(SecurityAdjudicationError::SelfAdjudication(
                self.provider.clone(),
                self.id.clone(),
            ));
        }
        for role in &self.chain_roles {
            if !CANDIDATE_CHAIN_ROLES.contains(&role.as_str()) {
                return Err(SecurityAdjudicationError::CandidateSetup {
                    id: self.id.clone(),
                    reason: format!("unknown chainRole {role:?}"),
                });
            }
        }
        for (field, items) in [
            ("sources", &self.sources),
            ("sinks", &self.sinks),
            ("effects", &self.effects),
            ("preconditions", &self.preconditions),
            ("requiredControls", &self.required_controls),
            ("observedControls", &self.observed_controls),
            ("entrypointRefs", &self.entrypoint_refs),
            ("assetRefs", &self.asset_refs),
        ] {
            if items.iter().any(|item| item.trim().is_empty()) {
                return Err(SecurityAdjudicationError::EmptyField {
                    candidate: self.id.clone(),
                    field,
                });
            }
        }
        Ok(())
    }

    /// Required controls with no observed counterpart: the unproven
    /// control surface a chain adjudicator must still evaluate.
    pub fn unobserved_controls(&self) -> Vec<&str> {
        self.required_controls
            .iter()
            .filter(|control| !self.observed_controls.contains(control))
            .map(String::as_str)
            .collect()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SecurityAdjudicationError {
    #[error("security candidate requires id, provider, contextId, and exact claim")]
    IncompleteCandidate,
    #[error("security candidate {0} requires evidence")]
    MissingEvidence(String),
    #[error("adjudication requires a security candidate")]
    NotACandidate,
    #[error("adjudication provider is required")]
    MissingAdjudicator,
    #[error("provider {0} may not adjudicate its own candidate {1}")]
    SelfAdjudication(String, String),
    #[error("candidate {0} must be adjudicated in a fresh context")]
    SameContext(String),
    #[error("invalid or self-adjudicated security packet")]
    InvalidPacket,
    #[error("unsupported security verdict {0:?}")]
    UnsupportedVerdict(String),
    #[error("security verdict requires threatModel, reachability, and impact")]
    IncompleteVerdict,
    #[error("surviving security verdict {0:?} requires severity")]
    MissingSeverity(SecurityVerdictKind),
    #[error("non-surviving security verdict {0:?} must not carry vulnerability severity")]
    UnexpectedSeverity(SecurityVerdictKind),
    #[error("surviving security verdict {0:?} requires attackerControl above unproven")]
    WeakAttackerControl(SecurityVerdictKind),
    #[error(
        "surviving security verdict {0:?} requires proof (reproduction, trace, PoC, or mathematical proof)"
    )]
    MissingProof(SecurityVerdictKind),
    #[error("surviving security verdict {0:?} requires evidenceStrength above possible")]
    WeakEvidenceStrength(SecurityVerdictKind),
    #[error("security verdict {0:?} claims evidence above possible and cannot be verified without a complete negativeControl {{hypothesis, method, outcome}}")]
    MissingNegativeControl(SecurityVerdictKind),
    #[error("surviving security verdict {0:?} requires devilsAdvocate false-positive challenge")]
    MissingDevilsAdvocate(SecurityVerdictKind),
    #[error("digest computation failed: {0}")]
    Digest(String),
    #[error("candidate {candidate}: `{field}` is empty")]
    EmptyField {
        candidate: String,
        field: &'static str,
    },
    #[error("candidate {candidate}: `{field}` is placeholder content ({text:?})")]
    PlaceholderContent {
        candidate: String,
        field: &'static str,
        text: String,
    },
    #[error(
        "candidate {candidate}: `{field}` is too thin to be an assessment (needs at least 12 characters and 2 words)"
    )]
    ThinContent {
        candidate: String,
        field: &'static str,
    },
    #[error("candidate {candidate}: `{field}` repeats candidate {other}'s text verbatim")]
    DuplicateContent {
        candidate: String,
        other: String,
        field: &'static str,
    },
    #[error(
        "surviving verdict for {candidate} does not reference the candidate's path ({path}) or sink"
    )]
    MissingCandidateReference { candidate: String, path: String },
    #[error("surviving verdict for {0} must cite at least one evidence location (file and line)")]
    MissingEvidenceCitation(String),
    #[error(
        "surviving verdict for {candidate} cites no evidence inside the candidate's file {expected} (cited {cited})"
    )]
    EvidenceOutsideCandidateFile {
        candidate: String,
        expected: String,
        cited: String,
    },
    #[error(
        "verdict for {candidate}: adjudicator context {context} is shared with candidate {other}"
    )]
    SharedContext {
        candidate: String,
        other: String,
        context: String,
    },
    #[error("verdict for {0}: adjudicator context equals the generator's context")]
    GeneratorContext(String),
    #[error(
        "verdict for {candidate}: context {actual} is not the isolated context {expected} issued for this candidate"
    )]
    UnexpectedContext {
        candidate: String,
        expected: String,
        actual: String,
    },
    #[error("verdict for {0}: the adjudicator context attestation (`contextId`) is required")]
    MissingContextAttestation(String),
    #[error("verdict {0}: `candidateId` is required")]
    MissingCandidateId(usize),
    #[error("verdict {index}: {id} is not a candidate in this packet")]
    UnknownCandidate { index: usize, id: String },
    #[error("verdict {index}: duplicate verdict for {id}")]
    DuplicateVerdict { index: usize, id: String },
    #[error("verdict for {id}: {reason}")]
    MalformedVerdict { id: String, reason: String },
    #[error("candidate {id}: {reason}")]
    CandidateSetup { id: String, reason: String },
    #[error("every scanner candidate needs exactly one verdict; missing: {0}")]
    MissingVerdicts(String),
    #[error("verdict for {id}: {source}")]
    Verdict {
        id: String,
        source: Box<SecurityAdjudicationError>,
    },
}

/// Shortest verdict text that can be an assessment rather than a stub.
pub const MIN_CONTENT_CHARS: usize = 12;
/// Fewest words in such a text.
pub const MIN_CONTENT_WORDS: usize = 2;

pub struct NewSecurityCandidate<'a> {
    pub id: &'a str,
    pub provider: &'a str,
    pub context_id: &'a str,
    pub claim: &'a str,
    pub alleged_root_cause: Option<String>,
    pub alleged_trigger: Option<String>,
    pub alleged_impact: Option<String>,
    pub evidence: Vec<Value>,
    pub generated_at: Option<String>,
}

pub fn create_security_candidate(
    input: NewSecurityCandidate<'_>,
) -> Result<SecurityCandidate, SecurityAdjudicationError> {
    if input.id.trim().is_empty()
        || input.provider.trim().is_empty()
        || input.context_id.trim().is_empty()
        || input.claim.trim().is_empty()
    {
        return Err(SecurityAdjudicationError::IncompleteCandidate);
    }
    if input.evidence.is_empty() {
        return Err(SecurityAdjudicationError::MissingEvidence(
            input.id.to_string(),
        ));
    }
    Ok(SecurityCandidate {
        schema_version: 1,
        kind: "security-candidate".into(),
        id: input.id.to_string(),
        provider: input.provider.to_string(),
        context_id: input.context_id.to_string(),
        claim: input.claim.to_string(),
        alleged_root_cause: input.alleged_root_cause,
        alleged_trigger: input.alleged_trigger,
        alleged_impact: input.alleged_impact,
        evidence: input.evidence,
        generated_at: input.generated_at.unwrap_or_else(chrono_now_rfc3339),
    })
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Adjudicator {
    pub provider: String,
    pub context_id: String,
    pub context_started_at: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityAdjudicationPacket {
    pub schema_version: u32,
    pub kind: String,
    pub candidate: SecurityCandidate,
    pub adjudicator: Adjudicator,
    pub required_evidence: Vec<String>,
    pub packet_digest: String,
}

const REQUIRED_EVIDENCE: [&str; 9] = [
    "threat model and attacker capability",
    "attacker-controlled source",
    "trust-boundary trace",
    "validation and authorization between source and sink",
    "reachability",
    "primary controls and environmental mitigations",
    "real security impact",
    "reproduction, trace, PoC sketch, or mathematical proof",
    "devils-advocate false-positive challenge",
];

/// Bind a candidate to an independent adjudicator. Rejects self-adjudication
/// (same provider) and context reuse (same contextId) at construction time,
/// exactly as the JS adapter does — no generator may close its own finding.
pub fn create_adjudication_packet(
    candidate: SecurityCandidate,
    adjudicator_provider: &str,
    adjudicator_context_id: &str,
    context_started_at: Option<String>,
) -> Result<SecurityAdjudicationPacket, SecurityAdjudicationError> {
    if candidate.kind != "security-candidate" {
        return Err(SecurityAdjudicationError::NotACandidate);
    }
    if adjudicator_provider.trim().is_empty() {
        return Err(SecurityAdjudicationError::MissingAdjudicator);
    }
    if adjudicator_provider == candidate.provider {
        return Err(SecurityAdjudicationError::SelfAdjudication(
            adjudicator_provider.to_string(),
            candidate.id.clone(),
        ));
    }
    if adjudicator_context_id == candidate.context_id {
        return Err(SecurityAdjudicationError::SameContext(candidate.id.clone()));
    }
    let adjudicator = Adjudicator {
        provider: adjudicator_provider.to_string(),
        context_id: adjudicator_context_id.to_string(),
        context_started_at: context_started_at.unwrap_or_else(chrono_now_rfc3339),
    };
    let required_evidence = domain_required_evidence(
        candidate
            .evidence
            .first()
            .and_then(|item| item.get("domain"))
            .and_then(Value::as_str)
            .filter(|domain| !domain.is_empty())
            .unwrap_or("security"),
    );
    let unsigned = SecurityAdjudicationPacket {
        schema_version: 1,
        kind: "security-adjudication-packet".into(),
        candidate,
        adjudicator,
        required_evidence,
        packet_digest: String::new(),
    };
    let digest = canonical_digest(&unsigned)
        .map_err(|error| SecurityAdjudicationError::Digest(error.to_string()))?;
    Ok(SecurityAdjudicationPacket {
        packet_digest: digest,
        ..unsigned
    })
}

/// Recompute the packet digest with `packetDigest` cleared, exactly the way
/// `verifyAdjudicationPacket` in the JS adapter does, then check independence.
pub fn verify_adjudication_packet(packet: &SecurityAdjudicationPacket) -> bool {
    if packet.kind != "security-adjudication-packet" {
        return false;
    }
    let unsigned = SecurityAdjudicationPacket {
        packet_digest: String::new(),
        ..packet.clone()
    };
    let recomputed = match canonical_digest(&unsigned) {
        Ok(digest) => digest,
        Err(_) => return false,
    };
    recomputed == packet.packet_digest
        && packet.candidate.provider != packet.adjudicator.provider
        && packet.candidate.context_id != packet.adjudicator.context_id
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityVerdictInput {
    pub verdict: SecurityVerdictKind,
    #[serde(default)]
    pub evidence_strength: Option<EvidenceStrength>,
    #[serde(default)]
    pub severity: Option<String>,
    #[serde(default)]
    pub exploitability: Option<String>,
    pub threat_model: Option<String>,
    #[serde(default)]
    pub attacker_control: Option<String>,
    pub reachability: Option<String>,
    #[serde(default)]
    pub trust_boundaries: Vec<String>,
    #[serde(default)]
    pub sink: Option<String>,
    #[serde(default)]
    pub primary_controls: Vec<String>,
    #[serde(default)]
    pub mitigations: Vec<String>,
    #[serde(default)]
    pub proof: Option<String>,
    pub impact: Option<String>,
    #[serde(default)]
    pub rationale: Option<String>,
    #[serde(default)]
    pub devils_advocate: Option<String>,
    #[serde(default)]
    pub negative_control: Option<NegativeControl>,
}

/// Nonsecurity findings bind a concrete invariant & trigger to their domain.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CandidateDomainProof {
    pub domain: String,
    pub invariant: String,
    pub trigger: String,
}

fn default_verdict_domain() -> String {
    "security".into()
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityVerdict {
    #[serde(default = "default_verdict_domain")]
    pub domain: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_proof: Option<CandidateDomainProof>,
    pub schema_version: u32,
    pub kind: String,
    pub candidate_id: String,
    pub candidate_provider: String,
    pub adjudicator_provider: String,
    pub adjudicator_context_id: String,
    pub evidence_strength: EvidenceStrength,
    pub verdict: SecurityVerdictKind,
    pub severity: Option<String>,
    pub exploitability: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub threat_model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub attacker_control: String,
    pub reachability: String,
    pub trust_boundaries: Vec<String>,
    pub sink: Option<String>,
    pub primary_controls: Vec<String>,
    pub mitigations: Vec<String>,
    pub proof: Option<String>,
    pub impact: String,
    pub rationale: Option<String>,
    pub devils_advocate: Option<String>,
    /// Required for any security verdict whose strength is above possible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub negative_control: Option<NegativeControl>,
    /// Evidence locations the adjudicator cited (`{file, line}`); a surviving
    /// verdict from the batch path always carries at least one in the
    /// candidate's file.
    #[serde(default)]
    pub cited_evidence: Vec<Value>,
    /// The cluster this row was expanded from, when it was adjudicated through
    /// a cluster representative. Absent for single-candidate verdicts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster_id: Option<String>,
    pub variant_analysis_required: bool,
    pub verdict_digest: String,
}

/// Close a candidate. Requires an independently-verified packet
/// (`verify_adjudication_packet`) and enforces the same evidentiary bar the
/// JS `finalizeSecurityVerdict` enforced for a surviving verdict.
pub fn finalize_security_verdict(
    packet: &SecurityAdjudicationPacket,
    result: SecurityVerdictInput,
) -> Result<SecurityVerdict, SecurityAdjudicationError> {
    finalize_with_evidence(packet, result, Vec::new())
}

fn non_blank(text: &Option<String>) -> bool {
    text.as_deref().is_some_and(|text| !text.trim().is_empty())
}

fn finalize_with_evidence(
    packet: &SecurityAdjudicationPacket,
    result: SecurityVerdictInput,
    cited_evidence: Vec<Value>,
) -> Result<SecurityVerdict, SecurityAdjudicationError> {
    finalize_for_domain(packet, result, cited_evidence, None)
}

fn finalize_for_domain(
    packet: &SecurityAdjudicationPacket,
    result: SecurityVerdictInput,
    cited_evidence: Vec<Value>,
    domain_proof: Option<CandidateDomainProof>,
) -> Result<SecurityVerdict, SecurityAdjudicationError> {
    let domain = packet
        .candidate
        .evidence
        .first()
        .and_then(|item| item.get("domain"))
        .and_then(Value::as_str)
        .filter(|domain| !domain.is_empty())
        .unwrap_or("security");
    if !matches!(domain, "security" | "data" | "reliability" | "release") {
        return Err(SecurityAdjudicationError::CandidateSetup {
            id: packet.candidate.id.clone(),
            reason: "candidate domain is unknown; no applicable proof contract".into(),
        });
    }
    let security = domain == "security";
    if !security {
        let proof = domain_proof
            .as_ref()
            .filter(|proof| proof.domain == domain)
            .ok_or_else(|| SecurityAdjudicationError::CandidateSetup {
                id: packet.candidate.id.clone(),
                reason: format!("{domain} verdict requires matching domainProof"),
            })?;
        check_text(&packet.candidate.id, "invariant", &proof.invariant, false)?;
        check_text(&packet.candidate.id, "trigger", &proof.trigger, false)?;
        if !non_blank(&result.proof) {
            return Err(SecurityAdjudicationError::MissingProof(result.verdict));
        }
        if !non_blank(&result.devils_advocate) {
            return Err(SecurityAdjudicationError::MissingDevilsAdvocate(
                result.verdict,
            ));
        }
    } else if domain_proof.is_some() {
        return Err(SecurityAdjudicationError::CandidateSetup { id: packet.candidate.id.clone(), reason: "security verdict uses threatModel and attackerControl, not a nonsecurity domainProof".into() });
    }
    if !verify_adjudication_packet(packet) {
        return Err(SecurityAdjudicationError::InvalidPacket);
    }
    // A blank string is no more an assessment than an absent one.
    if (security && !non_blank(&result.threat_model))
        || !non_blank(&result.reachability)
        || !non_blank(&result.impact)
    {
        return Err(SecurityAdjudicationError::IncompleteVerdict);
    }
    let threat_model = if security {
        result
            .threat_model
            .clone()
            .ok_or(SecurityAdjudicationError::IncompleteVerdict)?
    } else {
        String::new()
    };
    let reachability = result
        .reachability
        .clone()
        .ok_or(SecurityAdjudicationError::IncompleteVerdict)?;
    let impact = result
        .impact
        .clone()
        .ok_or(SecurityAdjudicationError::IncompleteVerdict)?;

    let surviving = result.verdict.is_surviving();
    if surviving && !non_blank(&result.severity) {
        return Err(SecurityAdjudicationError::MissingSeverity(result.verdict));
    }
    if !surviving && result.severity.is_some() {
        return Err(SecurityAdjudicationError::UnexpectedSeverity(
            result.verdict,
        ));
    }
    let attacker_control = if security {
        result
            .attacker_control
            .clone()
            .unwrap_or_else(|| "unproven".to_string())
    } else {
        String::new()
    };
    if surviving {
        if security && (attacker_control.trim().is_empty() || attacker_control == "unproven") {
            return Err(SecurityAdjudicationError::WeakAttackerControl(
                result.verdict,
            ));
        }
        if !non_blank(&result.proof) {
            return Err(SecurityAdjudicationError::MissingProof(result.verdict));
        }
        let strength = result
            .evidence_strength
            .unwrap_or(EvidenceStrength::Possible);
        if strength.rank() == 0 {
            return Err(SecurityAdjudicationError::WeakEvidenceStrength(
                result.verdict,
            ));
        }
        if !non_blank(&result.devils_advocate) {
            return Err(SecurityAdjudicationError::MissingDevilsAdvocate(
                result.verdict,
            ));
        }
    }

    if security
        && result
            .evidence_strength
            .unwrap_or(EvidenceStrength::Possible)
            .rank()
            > 0
        && !result
            .negative_control
            .as_ref()
            .is_some_and(NegativeControl::is_complete)
    {
        return Err(SecurityAdjudicationError::MissingNegativeControl(
            result.verdict,
        ));
    }

    let unsigned = SecurityVerdict {
        domain: domain.into(),
        domain_proof,
        schema_version: 1,
        kind: if security {
            "security-verdict"
        } else {
            "candidate-verdict"
        }
        .into(),
        candidate_id: packet.candidate.id.clone(),
        candidate_provider: packet.candidate.provider.clone(),
        adjudicator_provider: packet.adjudicator.provider.clone(),
        adjudicator_context_id: packet.adjudicator.context_id.clone(),
        evidence_strength: result
            .evidence_strength
            .unwrap_or(EvidenceStrength::Possible),
        verdict: result.verdict,
        severity: result.severity,
        exploitability: result.exploitability,
        threat_model,
        attacker_control,
        reachability,
        trust_boundaries: result.trust_boundaries,
        sink: result.sink,
        primary_controls: result.primary_controls,
        mitigations: result.mitigations,
        proof: result.proof,
        impact,
        rationale: result.rationale,
        devils_advocate: result.devils_advocate,
        negative_control: if security {
            result.negative_control
        } else {
            None
        },
        cited_evidence,
        cluster_id: None,
        variant_analysis_required: surviving && security,
        verdict_digest: String::new(),
    };
    let digest = canonical_digest(&unsigned)
        .map_err(|error| SecurityAdjudicationError::Digest(error.to_string()))?;
    Ok(SecurityVerdict {
        verdict_digest: digest,
        ..unsigned
    })
}

/// One scanner (candidate-generator) result carried into the adjudication
/// packet so a lens can reach a verdict per candidate instead of re-deriving
/// scanner output.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannerCandidate {
    pub finding_id: String,
    pub provider: String,
    pub rule: String,
    pub severity: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub line: Option<u64>,
    pub message: String,
    /// The anchored source line, bounded and redacted.
    #[serde(default)]
    pub evidence_excerpt: Option<String>,
    #[serde(default)]
    pub end_line: Option<u64>,
    /// Known, unknown, invalid, or conflicting. Unknown anchors stay live.
    #[serde(default)]
    pub location_status: String,
    /// Original adapter location/evidence, recursively secret-redacted.
    #[serde(default)]
    pub source_mapping: Value,
    #[serde(default)]
    pub evidence_digest: String,
    #[serde(default)]
    pub domain: String,
}

/// Repository-relative anchors only; never turn traversal into a safe path.
fn normalized_candidate_path(root: &Path, path: &str) -> Option<String> {
    let normalized = path.replace('\\', "/");
    let relative = if Path::new(&normalized).is_absolute() {
        Path::new(&normalized)
            .strip_prefix(root)
            .ok()?
            .to_str()?
            .to_owned()
    } else {
        normalized
    };
    if relative.contains(':') || relative.chars().any(char::is_control) {
        return None;
    }
    let mut parts = Vec::new();
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            _ => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn parse_location(location: &str) -> (String, Option<u64>, Option<u64>) {
    if let Some((path, range)) = location.rsplit_once(':') {
        let (start, end) = range.split_once('-').unwrap_or((range, range));
        if let Ok(line) = start.parse::<u64>() {
            let end = end
                .parse::<u64>()
                .ok()
                .filter(|end| line > 0 && *end >= line);
            return (path.to_owned(), (line > 0).then_some(line), end);
        }
    }
    (location.to_owned(), None, None)
}

fn safe_source_mapping(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(super::excerpts::redact_secrets(text).0),
        Value::Array(items) => Value::Array(items.iter().map(safe_source_mapping).collect()),
        Value::Object(items) => Value::Object(
            items
                .iter()
                .map(|(key, value)| {
                    let safe = match value {
                        Value::String(text)
                            if super::excerpts::redact_secrets(&format!("{key}={text}")).1 =>
                        {
                            Value::String("[REDACTED]".into())
                        }
                        _ => safe_source_mapping(value),
                    };
                    (key.clone(), safe)
                })
                .collect(),
        ),
        _ => value.clone(),
    }
}

fn candidate_anchor(
    root: &Path,
    raw: &Value,
) -> (Option<String>, Option<u64>, Option<u64>, String) {
    let path = raw
        .get("file")
        .or_else(|| raw.get("path"))
        .and_then(Value::as_str);
    let line = raw
        .get("line")
        .or_else(|| raw.get("startLine"))
        .and_then(Value::as_u64)
        .filter(|line| *line > 0);
    let end = raw.get("endLine").and_then(Value::as_u64).or(line);
    let normalized = path.and_then(|path| normalized_candidate_path(root, path));
    let status = if path.is_some() && normalized.is_none()
        || raw
            .get("line")
            .or_else(|| raw.get("startLine"))
            .is_some_and(|value| !value.is_null())
            && line.is_none()
        || raw
            .get("endLine")
            .is_some_and(|value| !value.is_null() && value.as_u64().is_none())
        || end.zip(line).is_some_and(|(end, start)| end < start)
    {
        "invalid"
    } else if normalized.is_some() && line.is_some() {
        "known"
    } else {
        "unknown"
    };
    if status == "invalid" {
        (None, None, None, status.into())
    } else {
        (normalized, line, end, status.into())
    }
}

fn excerpt_line(root: &Path, path: &str, line: u64) -> Option<String> {
    let relative = Path::new(path);
    if relative.is_absolute()
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return None;
    }
    let canonical_root = root.canonicalize().ok()?;
    let canonical_file = root.join(relative).canonicalize().ok()?;
    if !canonical_file.starts_with(&canonical_root) {
        return None;
    }
    let bytes = std::fs::read(canonical_file).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let index = usize::try_from(line.checked_sub(1)?).ok()?;
    let source = text.lines().nth(index)?;
    let (redacted, _) = super::excerpts::redact_secrets(source.trim());
    Some(redacted.chars().take(240).collect())
}

/// Routing remains explicit: unknown families do not become security claims.
pub fn candidate_domain(provider: &str, rule: &str) -> &'static str {
    // Current framework rules are mixed-domain despite security-candidates in
    // their legacy output contract. Do not infer future rules from that label.
    if provider == "legacy.framework.major-suite" {
        match rule {
            "nuxt-ssr-disabled" => return "architecture",
            "fastify-schema-missing"
            | "nest-validation-missing-transform"
            | "fastapi-no-response-model" => return "schema",
            "go-http-no-timeouts" | "rust-web-unbounded-body" => return "reliability",
            "next-public-secret"
            | "next-unsafe-html"
            | "next-unvalidated-redirect"
            | "vue-v-html"
            | "nuxt-public-secret"
            | "angular-trust-bypass"
            | "angular-inner-html"
            | "svelte-raw-html"
            | "sveltekit-public-env-secret"
            | "sveltekit-unvalidated-redirect"
            | "express-trust-proxy-all"
            | "express-open-cors"
            | "express-error-leak"
            | "fastify-open-cors"
            | "nest-open-cors"
            | "electron-node-integration"
            | "electron-context-isolation"
            | "electron-web-security"
            | "electron-shell-open-external"
            | "django-debug"
            | "django-hosts-all"
            | "django-csrf-exempt"
            | "django-mark-safe"
            | "fastapi-open-cors"
            | "flask-debug"
            | "flask-secret-fallback"
            | "flask-render-template-string"
            | "spring-csrf-disabled"
            | "spring-sensitive-permit-all"
            | "spring-spel-input"
            | "ktor-any-host"
            | "ktor-forwarded-headers"
            | "rails-forgery-skip"
            | "rails-html-safe"
            | "rails-constantize-input"
            | "phoenix-check-origin-disabled"
            | "phoenix-raw-html"
            | "flutter-bad-cert-callback"
            | "flutter-webview-js-unrestricted"
            | "go-template-html"
            | "rust-web-command-input" => return "security",
            _ => {}
        }
    }
    for identity in [rule, provider] {
        let family = identity.to_ascii_lowercase();
        for (prefix, domain) in [
            ("architecture", "architecture"),
            ("documentation", "documentation"),
            ("docs", "documentation"),
            ("doc-drift", "documentation"),
            ("quality", "quality"),
            ("correctness", "correctness"),
            ("schema", "schema"),
            ("performance", "performance"),
        ] {
            if family == prefix
                || family.starts_with(&format!("{prefix}."))
                || family.contains(&format!(".{prefix}."))
            {
                return domain;
            }
        }
        if family.starts_with("data.") || family.contains(".data.") {
            return "data";
        }
        if family.starts_with("release.") || family.contains(".release.") {
            return "release";
        }
        if ["reliability", "resilience"]
            .iter()
            .any(|prefix| family.starts_with(prefix) || family.contains(&format!(".{prefix}.")))
        {
            return "reliability";
        }
        if ["security", "secrets", "credentials"]
            .iter()
            .any(|prefix| family.starts_with(prefix) || family.contains(&format!(".{prefix}.")))
        {
            return "security";
        }
    }
    "unknown"
}

pub fn effective_candidate_domain(candidate: &ScannerCandidate) -> &str {
    if candidate.domain.is_empty() {
        candidate_domain(&candidate.provider, &candidate.rule)
    } else {
        &candidate.domain
    }
}

fn domain_required_evidence(domain: &str) -> Vec<String> {
    if domain == "security" {
        return REQUIRED_EVIDENCE
            .iter()
            .map(|text| (*text).into())
            .collect();
    }
    vec![
        format!("domainProof.domain must equal {domain}"),
        "domainProof.invariant: concrete data, reliability, or release invariant".into(),
        "domainProof.trigger: executable trigger that violates or falsifies that invariant".into(),
        "reachability and impact supported by source anchors".into(),
        "proof: source trace or reproduction; uncertainty remains unresolved".into(),
        "devilsAdvocate: counterevidence and false-positive challenge".into(),
    ]
}

/// Contract gap for a candidate generator that emitted `findings`. Candidates
/// come only from the declared channel (`details.candidates`); findings are
/// reserved for independently survived results, so a generator that emits any
/// is a contract error and its findings are never promoted to candidates.
pub fn candidate_generator_contract_gap(provider: &str, result: &ProviderResult) -> Option<String> {
    if result.findings.is_empty() {
        return None;
    }
    let ids = result
        .findings
        .iter()
        .map(|finding| finding.id.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "candidate generator {provider} emitted {} finding(s) ({ids}) instead of details.candidates; findings are not candidates and were not adjudicated",
        result.findings.len()
    ))
}

/// Candidates a candidate-generator `result` raised, in candidate-id order.
/// Only the declared `details.candidates` channel is read; stray `findings`
/// are a contract gap reported by [`candidate_generator_contract_gap`].
pub fn scanner_candidates(
    root: &Path,
    provider: &str,
    result: &ProviderResult,
) -> Vec<ScannerCandidate> {
    let raw: Vec<Value> = result
        .details
        .get("candidates")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    let mut candidates = raw
        .into_iter()
        .enumerate()
        .map(|(index, candidate)| {
            let evidence = candidate
                .get("evidence")
                .and_then(Value::as_array)
                .and_then(|items| items.first());
            let top_present = ["file", "path", "line", "startLine"]
                .iter()
                .any(|key| candidate.get(*key).is_some_and(|value| !value.is_null()));
            let mut top = candidate_anchor(root, &candidate);
            let nested = evidence.map(|item| candidate_anchor(root, item));
            if candidate.get("endLine").is_none_or(Value::is_null) {
                if let Some(nested) = nested
                    .as_ref()
                    .filter(|nested| nested.0 == top.0 && nested.1 == top.1)
                {
                    top.2 = nested.2;
                }
            }
            let (path, line, end_line, location_status) = match (top_present, nested) {
                (true, Some(nested))
                    if top.3 == "known" && nested.3 == "known" && top != nested =>
                {
                    (None, None, None, "conflicting".into())
                }
                (true, Some(nested)) if top.3 == "unknown" && nested.3 == "known" => {
                    if top
                        .0
                        .as_ref()
                        .zip(nested.0.as_ref())
                        .is_some_and(|(left, right)| left != right)
                        || top
                            .1
                            .zip(nested.1)
                            .is_some_and(|(left, right)| left != right)
                    {
                        (None, None, None, "conflicting".into())
                    } else {
                        nested
                    }
                }
                (true, _) => top,
                (false, Some(nested)) => nested,
                (false, None) => top,
            };
            let source_mapping = safe_source_mapping(&candidate);
            let evidence_digest = canonical_digest(&candidate).unwrap_or_default();
            let id = candidate
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("unknown-id:{provider}:{index}:{evidence_digest}"));
            let evidence_excerpt = candidate
                .get("redactedExcerpt")
                .and_then(Value::as_str)
                .filter(|excerpt| !excerpt.is_empty())
                .map(|excerpt| super::excerpts::redact_secrets(excerpt).0)
                .or_else(|| {
                    path.as_deref()
                        .zip(line)
                        .and_then(|(path, line)| excerpt_line(root, path, line))
                });
            ScannerCandidate {
                finding_id: id,
                provider: provider.to_owned(),
                rule: candidate
                    .get("ruleId")
                    .and_then(Value::as_str)
                    .unwrap_or(provider)
                    .to_owned(),
                severity: candidate
                    .get("severityHint")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_owned(),
                path,
                line,
                end_line,
                location_status,
                source_mapping,
                evidence_digest,
                message: super::excerpts::redact_secrets(
                    candidate
                        .get("claim")
                        .or_else(|| candidate.get("title"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                )
                .0,
                domain: candidate
                    .get("domain")
                    .and_then(Value::as_str)
                    .filter(|domain| !domain.trim().is_empty())
                    .unwrap_or_else(|| {
                        candidate_domain(
                            provider,
                            candidate
                                .get("ruleId")
                                .and_then(Value::as_str)
                                .unwrap_or(provider),
                        )
                    })
                    .into(),
                evidence_excerpt,
            }
        })
        .collect::<Vec<_>>();
    candidates.sort_by(|left, right| left.finding_id.cmp(&right.finding_id));
    candidates
}

fn validate_candidate_ids(
    candidates: &[ScannerCandidate],
) -> Result<(), SecurityAdjudicationError> {
    let mut seen = BTreeSet::new();
    for candidate in candidates {
        if candidate.finding_id.trim().is_empty() || !seen.insert(candidate.finding_id.as_str()) {
            return Err(SecurityAdjudicationError::CandidateSetup {
                id: candidate.finding_id.clone(),
                reason: "candidate IDs must be nonempty and unique".into(),
            });
        }
    }
    Ok(())
}

/// A confirmed (surviving) verdict reduced to what variant analysis needs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmedSecurityFinding {
    pub candidate_id: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub line: Option<u64>,
    pub verdict: SecurityVerdictKind,
    #[serde(default)]
    pub severity: Option<String>,
    pub verdict_digest: String,
}

/// The generator-side context a scanner candidate was raised in.
fn generator_context_id(candidate: &ScannerCandidate) -> String {
    format!("scanner:{}", candidate.provider)
}

/// The isolated adjudicator context issued for one candidate of a batch: a
/// digest of the batch packet digest and the candidate id. Distinct for every
/// candidate, deterministic for a given batch, and never the generator's.
pub fn adjudication_item_id(
    packet_digest: &str,
    candidate_id: &str,
) -> Result<String, SecurityAdjudicationError> {
    canonical_digest(&json!({
        "kind": "security-adjudication-item",
        "packetDigest": packet_digest,
        "candidateId": candidate_id,
    }))
    .map_err(|error| SecurityAdjudicationError::Digest(error.to_string()))
}

/// The adjudicator context id issued for `candidate_id` in the batch.
pub fn adjudication_context_id(
    packet_digest: &str,
    candidate_id: &str,
) -> Result<String, SecurityAdjudicationError> {
    Ok(format!(
        "adjudicator:{}",
        adjudication_item_id(packet_digest, candidate_id)?
    ))
}

/// One candidate's isolated adjudication work item: its own packet, holding
/// only that candidate's evidence, bound to its requested context label.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateAdjudicationItem {
    /// `sha256` of (batch packet digest, candidate id).
    pub item_id: String,
    /// Requested context label. It does not prove a fresh host context exists.
    pub context_id: String,
    pub packet: SecurityAdjudicationPacket,
}

/// Digest the parent adjudication packet before its derived child work items
/// are attached. The child work is itself carried by the parent packet, so
/// excluding that field avoids a circular digest while still binding every
/// child to the complete batch evidence and frozen invocation context.
pub fn adjudication_parent_packet_digest(
    packet: &Value,
) -> Result<String, SecurityAdjudicationError> {
    let mut parent = packet.clone();
    let object = parent
        .as_object_mut()
        .ok_or(SecurityAdjudicationError::InvalidPacket)?;
    object.remove("candidateWorkItems");
    canonical_digest(&parent).map_err(|error| SecurityAdjudicationError::Digest(error.to_string()))
}

fn build_item(
    candidate: &ScannerCandidate,
    packet_digest: &str,
) -> Result<CandidateAdjudicationItem, SecurityAdjudicationError> {
    let item_id = adjudication_item_id(packet_digest, candidate.finding_id.as_str())?;
    let context_id = format!("adjudicator:{item_id}");
    build_item_with(candidate, packet_digest, item_id, context_id)
}

fn build_item_with(
    candidate: &ScannerCandidate,
    packet_digest: &str,
    item_id: String,
    context_id: String,
) -> Result<CandidateAdjudicationItem, SecurityAdjudicationError> {
    let id = candidate.finding_id.as_str();
    let setup = |error: SecurityAdjudicationError| SecurityAdjudicationError::CandidateSetup {
        id: id.to_owned(),
        reason: error.to_string(),
    };
    let claim = if candidate.message.trim().is_empty() {
        candidate.rule.clone()
    } else {
        format!("{}: {}", candidate.rule, candidate.message)
    };
    let stamp = format!("frozen:{packet_digest}");
    let security_candidate = create_security_candidate(NewSecurityCandidate {
        id,
        provider: &candidate.provider,
        context_id: &generator_context_id(candidate),
        claim: &claim,
        alleged_root_cause: None,
        alleged_trigger: None,
        alleged_impact: None,
        evidence: vec![json!({
            "findingId": id,
            "path": candidate.path,
            "line": candidate.line,
            "excerpt": candidate.evidence_excerpt,
            "endLine": candidate.end_line,
            "locationStatus": candidate.location_status,
            "sourceMapping": candidate.source_mapping,
            "evidenceDigest": candidate.evidence_digest,
            "domain": effective_candidate_domain(candidate),
        })],
        generated_at: Some(stamp.clone()),
    })
    .map_err(setup)?;
    let packet = create_adjudication_packet(
        security_candidate,
        ADJUDICATOR_PROVIDER_ID,
        &context_id,
        Some(stamp),
    )
    .map_err(setup)?;
    Ok(CandidateAdjudicationItem {
        item_id,
        context_id,
        packet,
    })
}

/// Fans a batch out into one isolated evidence packet per candidate, in
/// candidate order. A host should dispatch each packet in a fresh context;
/// this helper cannot observe or attest that host behavior.
pub fn adjudication_work_items(
    candidates: &[ScannerCandidate],
    packet_digest: &str,
) -> Result<Vec<CandidateAdjudicationItem>, SecurityAdjudicationError> {
    validate_candidate_ids(candidates)?;
    candidates
        .iter()
        .map(|candidate| build_item(candidate, packet_digest))
        .collect()
}

/// How a verdict's adjudicator context is established.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContextPolicy {
    /// The context is the one issued for the candidate; a verdict that names a
    /// different one (`contextId`) is rejected. A verdict that names none is
    /// accepted, which proves nothing about how it was reached: use only where
    /// the host cannot yet attest.
    Derived,
    /// Every verdict must name the context it claims to have used, and it must
    /// be the one issued for its candidate. This checks labels only; a trusted
    /// host must separately attest actual context identity and freshness.
    Attested,
}

/// A location a verdict cites as evidence.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Citation {
    file: String,
    line: u64,
}

fn normalize_cited_path(path: &str) -> String {
    let path = path.trim().replace('\\', "/");
    path.strip_prefix("./").unwrap_or(&path).to_owned()
}

fn parse_citations(value: &Value) -> Vec<Citation> {
    value
        .get("evidence")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| match item {
            Value::String(location) => {
                let (file, line, end) = parse_location(location);
                end?;
                Some(Citation {
                    file: normalize_cited_path(&file),
                    line: line.filter(|line| *line > 0)?,
                })
            }
            Value::Object(_) => {
                let file = item
                    .get("file")
                    .or_else(|| item.get("path"))
                    .and_then(Value::as_str)?;
                let line = item
                    .get("line")
                    .and_then(Value::as_u64)
                    .filter(|l| *l > 0)?;
                Some(Citation {
                    file: normalize_cited_path(file),
                    line,
                })
            }
            _ => None,
        })
        .filter(|citation| !citation.file.is_empty())
        .collect()
}

/// Lowercased alphanumerics only: the comparison form for placeholder and
/// verbatim-duplicate checks.
fn normal_form(text: &str) -> String {
    text.chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

const PLACEHOLDER_TEXTS: &[&str] = &[
    "none",
    "na",
    "nil",
    "null",
    "undefined",
    "unknown",
    "tbd",
    "todo",
    "wip",
    "placeholder",
    "notapplicable",
    "yes",
    "no",
    "ok",
    "true",
    "false",
    "same",
    "seeabove",
    "asabove",
    "default",
    "test",
    "example",
    "sample",
    "string",
    "text",
    "lorem",
    "loremipsum",
];

/// Rejects empty, field-name, stock-placeholder (and, unless `short_ok`, thin)
/// text. Returns the comparison form on success.
fn check_text(
    candidate: &str,
    field: &'static str,
    text: &str,
    short_ok: bool,
) -> Result<String, SecurityAdjudicationError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(SecurityAdjudicationError::EmptyField {
            candidate: candidate.to_owned(),
            field,
        });
    }
    let form = normal_form(trimmed);
    if form.is_empty() || form == normal_form(field) || PLACEHOLDER_TEXTS.contains(&form.as_str()) {
        return Err(SecurityAdjudicationError::PlaceholderContent {
            candidate: candidate.to_owned(),
            field,
            text: trimmed.chars().take(40).collect(),
        });
    }
    if !short_ok
        && (trimmed.chars().count() < MIN_CONTENT_CHARS
            || trimmed.split_whitespace().count() < MIN_CONTENT_WORDS)
    {
        return Err(SecurityAdjudicationError::ThinContent {
            candidate: candidate.to_owned(),
            field,
        });
    }
    Ok(form)
}

/// The text fields of a verdict that must be meaningful, with whether they
/// are mandatory for this verdict kind. `attackerControl` is an assessment
/// level ("full", "partial") and so is exempt from the length floor.
fn content_fields(
    input: &SecurityVerdictInput,
    surviving: bool,
) -> Vec<(&'static str, Option<&str>, bool, bool)> {
    // (field, text, mandatory, short_ok)
    vec![
        ("threatModel", input.threat_model.as_deref(), true, false),
        ("reachability", input.reachability.as_deref(), true, false),
        ("impact", input.impact.as_deref(), true, false),
        ("proof", input.proof.as_deref(), surviving, false),
        (
            "devilsAdvocate",
            input.devils_advocate.as_deref(),
            surviving,
            false,
        ),
        (
            "attackerControl",
            if surviving {
                input.attacker_control.as_deref()
            } else {
                None
            },
            surviving,
            true,
        ),
        ("rationale", input.rationale.as_deref(), false, false),
    ]
}

/// Content validation that does not depend on the rest of the batch. Returns
/// the comparison forms of the verbatim-comparable fields.
fn validate_content(
    candidate: &ScannerCandidate,
    input: &SecurityVerdictInput,
    citations: &[Citation],
    domain_proof: Option<&CandidateDomainProof>,
) -> Result<Vec<(&'static str, String)>, SecurityAdjudicationError> {
    let id = candidate.finding_id.as_str();
    let surviving = input.verdict.is_surviving();
    let mut forms = Vec::new();
    let security = effective_candidate_domain(candidate) == "security";
    let fields = content_fields(input, surviving || !security)
        .into_iter()
        .filter(|(field, _, _, _)| {
            security || !matches!(*field, "threatModel" | "attackerControl")
        });
    for (field, text, mandatory, short_ok) in fields {
        match text {
            Some(text) => {
                let form = check_text(id, field, text, short_ok)?;
                if !short_ok {
                    forms.push((field, form));
                }
            }
            None if mandatory => {
                return Err(SecurityAdjudicationError::EmptyField {
                    candidate: id.to_owned(),
                    field,
                });
            }
            None => {}
        }
    }
    if security
        && input
            .evidence_strength
            .is_some_and(|strength| strength.rank() > 0)
    {
        let control = input
            .negative_control
            .as_ref()
            .filter(|control| control.is_complete())
            .ok_or(SecurityAdjudicationError::MissingNegativeControl(
                input.verdict,
            ))?;
        check_text(id, "negativeControl.hypothesis", &control.hypothesis, false)?;
        check_text(id, "negativeControl.method", &control.method, false)?;
        check_text(id, "negativeControl.outcome", &control.outcome, true)?;
    }
    if let Some(proof) = domain_proof {
        forms.push((
            "invariant",
            check_text(id, "invariant", &proof.invariant, false)?,
        ));
        forms.push(("trigger", check_text(id, "trigger", &proof.trigger, false)?));
    }
    if !surviving && security {
        return Ok(forms);
    }
    let Some(path) = candidate.path.as_deref().map(normalize_cited_path) else {
        // Nothing to anchor a surviving verdict to.
        return Err(SecurityAdjudicationError::MissingCandidateReference {
            candidate: id.to_owned(),
            path: "<none>".to_owned(),
        });
    };
    // The verdict must talk about this candidate: its path or file name, or a
    // sink that actually appears on the anchored line.
    let discussion = [
        input.threat_model.as_deref(),
        input.reachability.as_deref(),
        input.proof.as_deref(),
        input.rationale.as_deref(),
        input.sink.as_deref(),
    ]
    .into_iter()
    .flatten()
    .chain(input.trust_boundaries.iter().map(String::as_str))
    .chain(input.primary_controls.iter().map(String::as_str))
    .collect::<Vec<_>>()
    .join("\n")
    .to_lowercase();
    let lower_path = path.to_lowercase();
    let file_name = lower_path.rsplit('/').next().unwrap_or(&lower_path);
    let names_path = discussion.contains(&lower_path)
        || (!file_name.is_empty() && discussion.contains(file_name));
    let names_sink = input
        .sink
        .as_deref()
        .map(|sink| sink.trim().to_lowercase())
        .filter(|sink| sink.chars().count() >= 3)
        .is_some_and(|sink| {
            [
                candidate.evidence_excerpt.as_deref(),
                Some(candidate.message.as_str()),
            ]
            .into_iter()
            .flatten()
            .any(|anchored| anchored.to_lowercase().contains(&sink))
        });
    if !names_path && !names_sink {
        return Err(SecurityAdjudicationError::MissingCandidateReference {
            candidate: id.to_owned(),
            path,
        });
    }
    if citations.is_empty() {
        return Err(SecurityAdjudicationError::MissingEvidenceCitation(
            id.to_owned(),
        ));
    }
    if !citations.iter().any(|citation| citation.file == path) {
        return Err(SecurityAdjudicationError::EvidenceOutsideCandidateFile {
            candidate: id.to_owned(),
            expected: path,
            cited: citations
                .iter()
                .map(|citation| format!("{}:{}", citation.file, citation.line))
                .collect::<Vec<_>>()
                .join(", "),
        });
    }
    Ok(forms)
}

fn wrap(id: &str, error: SecurityAdjudicationError) -> SecurityAdjudicationError {
    SecurityAdjudicationError::Verdict {
        id: id.to_owned(),
        source: Box::new(error),
    }
}

/// Closes every scanner candidate with exactly one verdict, each assigned its
/// own isolated work packet and requested context label.
///
/// * Unknown, duplicate and missing candidate ids are rejected.
/// * Each candidate is finalized against its own packet
///   ([`adjudication_work_items`]) holding only its evidence.
/// * A verdict that names a context (`contextId`) must name the one issued
///   for its candidate; one shared with another candidate, or equal to the
///   generator's, is rejected. With [`ContextPolicy::Attested`] naming it is
///   mandatory, but that policy validates only the label and is not trusted
///   host evidence that the context was actually fresh.
/// * Verdict text must be meaningful and not copied between candidates; a
///   surviving verdict must reference the candidate's path or sink and cite
///   an evidence location in the candidate's file (`evidence`: `[{file,line}]`).
///
/// `verdicts` items are `SecurityVerdictInput` objects plus `candidateId`,
/// optional `contextId` and `evidence`.
pub fn adjudicate_scanner_candidates_isolated(
    candidates: &[ScannerCandidate],
    verdicts: &[Value],
    packet_digest: &str,
    policy: ContextPolicy,
) -> Result<Vec<SecurityVerdict>, SecurityAdjudicationError> {
    adjudicate_scanner_candidates_scoped(
        candidates,
        verdicts,
        packet_digest,
        policy,
        &AdjudicationScope::PerCandidate,
    )
}

/// What a set of verdicts is scoped to, and so which adjudicator context each
/// verdict must name.
#[derive(Clone, Copy, Debug)]
pub enum AdjudicationScope<'a> {
    /// One isolated context per candidate (the original contract).
    PerCandidate,
    /// One isolated context per candidate, in a named stage
    /// (`confirmation`, `spotCheck`, `individual`). The stage is part of the
    /// context derivation, so a candidate's contexts differ between stages.
    Stage(&'a str),
    /// One context for the whole batch, shared by its cluster representatives.
    /// Only representatives carry verdicts; each is expanded to every cluster
    /// member, which keeps its own row (with `cluster_id`).
    Batch {
        batch: &'a Batch,
        clusters: &'a [Cluster],
    },
}

fn scoped_item(
    scope: &AdjudicationScope<'_>,
    candidate: &ScannerCandidate,
    packet_digest: &str,
) -> Result<CandidateAdjudicationItem, SecurityAdjudicationError> {
    match scope {
        AdjudicationScope::PerCandidate => build_item(candidate, packet_digest),
        AdjudicationScope::Stage(stage) => {
            let item_id =
                adjudication_item_id(packet_digest, &format!("{stage}:{}", candidate.finding_id))?;
            let context_id = format!("adjudicator:{item_id}");
            build_item_with(candidate, packet_digest, item_id, context_id)
        }
        AdjudicationScope::Batch { batch, .. } => build_item_with(
            candidate,
            packet_digest,
            batch.item_id.clone(),
            batch.context_id.clone(),
        ),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod scaled_tests;
