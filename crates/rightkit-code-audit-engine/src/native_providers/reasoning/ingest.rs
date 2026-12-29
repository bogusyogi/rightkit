//! Trusted ingest of reasoning-lens results produced by session subagents.
//!
//! `legion audit --out <dir>` freezes a run, writes one `pending-host` lens
//! packet per applicable reasoning provider, and generates a random per-run
//! epoch key. The CLI process is the trusted reasoning host: a subagent runs a
//! packet and hands back a result file, and `ingest_lens_result` validates it
//! against the frozen run, checks that every finding (and every withdrawal)
//! carries a verbatim code anchor that matches the file bytes at the frozen
//! revision, and only then MACs a receipt with the epoch key. `recompute_run`
//! rebuilds the verdict from the original execution plus the ingested
//! receipts, so a reasoning lens counts as having run only through an ingested,
//! MAC-verified receipt.
//!
//! The MAC proves the receipt was minted by the CLI during validation of this
//! run; the anchor check is what makes the result content falsifiable.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use hmac::{Hmac, KeyInit, Mac};
use rightkit_evidence_contracts::{
    canonical_digest, canonical_json_bytes, Coverage, FindingId, FindingRef, ProviderId,
    ProviderResult, ProviderStatus, ReportStatus, ReportV1,
};
use serde::Serialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::{
    authenticate_receipt, coverage_plan, followup, lens_plan, lens_schemas, promotion_digest_of,
    promotion_file_name,
    security_adjudication::{
        adjudicate_scanner_candidates, adjudication_parent_packet_digest, adjudication_work_items,
        build_adjudication_plan, confirmed_findings, confirmed_paths, evaluate_adjudication,
        ConfirmedSecurityFinding, ScannerCandidate, TriageContext, ADJUDICATOR_PROVIDER_ID,
    },
    verify_authenticated_receipt, verify_response, LensPartRef, PendingLensWork,
    ReasoningHostResponse, ReasoningInvocation, ReasoningReceipt, REASONING_PROVIDER_IDS,
    REASONING_RECEIPT_KIND, REASONING_RECEIPT_SCHEMA_VERSION,
};
use crate::plan::{AuditPlan, FrozenPlan, PROVIDER_UNIVERSE_BOUND};

mod ingest_part1;
pub(super) use ingest_part1::expected_request_id;
use ingest_part1::{
    array_field, parse_packet, part_packet_files, string_field, string_list, verify_review_binding,
};
#[cfg(test)]
use ingest_part1::{ensure_variant_anchor_in_scope, packet_coverage};
pub use ingest_part1::{ingest_lens_result, IngestedLens};
mod ingest_part2;
#[cfg(test)]
use ingest_part2::merge_parts;
use ingest_part2::{
    breadth_drafts, bundle_share_bp, draft_readiness_gap, load_receipts, part_index,
    stage_readiness_gap, tier_rank, work_readiness_gap, SeatDraft,
};
pub use ingest_part2::{
    compact_shared_packet, estimate_tokens, ingest_adjudication_result_files,
    ingest_lens_result_file, lens_dispatch_plan, lens_dispatch_plan_checked, lens_packet_items,
    lens_size_report, merge_adjudication_results, shared_seat_payload, DispatchLimits,
    LensSizeLimits, PartsProgress, Recomputed, DEFAULT_MAX_SEATS, DEFAULT_MAX_TOTAL_SEATS,
    DEFAULT_RUN_TOKEN_BUDGET, DEFAULT_SEAT_TOKEN_BUDGET, LENS_INDEX_KIND, SHARED_PACKET_FIELDS,
};
pub(crate) use ingest_part2::{
    dispatch_output_tokens, fitting_output_tokens, minimum_output_tokens,
    physical_planning_input_bytes, physical_planning_limit,
};
mod ingest_part3;
pub(crate) use ingest_part3::validate_runtime_prerequisites;
#[cfg(test)]
use ingest_part3::{
    derive_provider_scope, provider_ids_in_plan_order, reject_provider_universe_execution_plan,
    set_derived_provider_coverage, unique_visual_result_index,
    verify_precompile_provider_selection, verify_provider_universe_binding,
    visual_result_index_for_unbound_plan,
};
pub use ingest_part3::{
    frozen_reasoning_basis, lens_coverage_claims, recompute_run, write_lens_dispatch,
    write_lens_packets,
};
use ingest_part3::{lens_dispatch_plan_with_sizer, verify_persisted_native_plan};

const VISUAL_PROVIDER_ID: &str = "legacy.visual.core";
const VISUAL_PLAN_BINDING_UNAVAILABLE: &str = "visual-plan-binding-unavailable";
use crate::{
    error::AuditError,
    execution::ExecutionReport,
    inventory::{
        FilesystemInventorySource, InventoryDenominator, InventoryEnvelope, InventorySource,
    },
    report::canonical_report,
};

/// Legacy run-directory epoch key file. New runs never write it (see
/// [`create_epoch`]); it is only read for runs that predate host custody.
pub const EPOCH_KEY_FILE: &str = "epoch.key";
/// Non-secret pointer `<run>/epoch.ref` naming the host-custody epoch key
/// (its digest) for callers that read an epoch before `plan.json` exists.
pub const EPOCH_REF_FILE: &str = "epoch.ref";
/// Directory name, beside the plan-key directory in host state, holding lens
/// epoch keys by epoch digest (mode 0600).
pub const EPOCH_KEY_DIR: &str = "audit-lens-epoch-keys";
/// Who can mint valid receipts: the invoking OS user (and so any agent running as
/// that user) until an out-of-process signer exists.
pub const SIGNING_AUTHORITY: &str = "same-user";
pub const LENS_PACKET_DIR: &str = "lens-packets";
pub const LENS_RECEIPT_DIR: &str = "lens-receipts";
pub const INGEST_HOST: &str = "legion-cli-ingest";
pub const LENS_RESULT_KIND: &str = "legion-lens-result";
const EPOCH_DOMAIN: &[u8] = b"legion-audit-epoch:v1";
/// Prominent label of a risk-sampled run (Astra D2).
pub const SAMPLED_AUDIT_LABEL: &str = "whole-repository risk-sampled audit";
const NOT_COMPLETE_GAP: &str = "selected reasoning lenses did not complete";

const RUNTIME_DELIVERY_DIR: &str = "runtime-delivery";
const RUNTIME_DELIVERY_DOMAIN: &str = "legion-audit-runtime-delivery:v1";
const RUNTIME_CALL_DOMAIN: &str = "legion-audit-runtime-call:v1";

fn redact_call_diagnostic(value: &Value) -> Value {
    match value {
        Value::String(text) => json!(super::excerpts::redact_lines(text)
            .into_iter()
            .map(|line| line.text)
            .collect::<Vec<_>>()
            .join("\n")),
        Value::Array(items) => Value::Array(items.iter().map(redact_call_diagnostic).collect()),
        Value::Object(items) => Value::Object(
            items
                .iter()
                .map(|(key, value)| {
                    let normalized = key.to_ascii_lowercase().replace(['-', '_'], "");
                    let sensitive = [
                        "password",
                        "secret",
                        "apikey",
                        "accesstoken",
                        "refreshtoken",
                        "authorization",
                        "credential",
                        "privatekey",
                    ]
                    .iter()
                    .any(|part| normalized.contains(part));
                    let value = if sensitive && value.is_string() {
                        json!("[REDACTED]")
                    } else {
                        redact_call_diagnostic(value)
                    };
                    (key.clone(), value)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

fn bounded_call_action(action: Option<&Value>) -> Value {
    let Some(action) = action else {
        return json!({"kind":"unavailable"});
    };
    let kind = action
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("unavailable");
    let diagnostic = match kind {
        "toolRequest" => {
            let tool = action.get("toolRequest");
            json!({"kind":"toolRequest","toolRequest":{
                "tool":tool.and_then(|value|value.get("tool")).and_then(Value::as_str).filter(|name|["audit.read_file","audit.search_code","audit.list_files","audit.read_diff","audit.find_callers"].contains(name)),
                "arguments":redact_call_diagnostic(&tool.and_then(|value|value.get("arguments")).cloned().unwrap_or(Value::Null))
            },"truncated":action.get("truncated").and_then(Value::as_bool).unwrap_or(false)})
        }
        "finalResult" => {
            json!({"kind":"finalResult","complete":action.get("complete").and_then(Value::as_bool),"findingCount":action.get("findingCount").and_then(Value::as_u64)})
        }
        "other-structured-result" => json!({"kind":"other-structured-result"}),
        _ => json!({"kind":"unavailable"}),
    };
    if diagnostic.to_string().len() <= 8192 {
        diagnostic
    } else {
        json!({"kind":"toolRequest","toolRequest":{"tool":null,"arguments":null},"truncated":true})
    }
}

fn runtime_call_message(run_dir: &Path, receipt: &Value, epoch: &str) -> Result<Value, AuditError> {
    let sha256 = |value: Option<&Value>| {
        value.and_then(Value::as_str).is_some_and(|text| {
            text.strip_prefix("sha256:").is_some_and(|hex| {
                hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        })
    };
    let call_id = receipt
        .get("callId")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty() && id.len() <= 512)
        .ok_or_else(|| invalid("runtime call ID missing/invalid"))?;
    let allowed = [
        "schemaVersion",
        "kind",
        "callId",
        "seatId",
        "requestDigest",
        "snapshotKey",
        "requestBytes",
        "requestAccounting",
        "initialContext",
        "authorization",
        "observation",
        "modelAction",
        "budget",
        "execution",
        "repairOfCallId",
        "strictNoRetry",
    ];
    if receipt.get("schemaVersion").and_then(Value::as_u64) != Some(1)
        || receipt.get("kind").and_then(Value::as_str) != Some("legion-runtime-call")
        || !receipt
            .as_object()
            .is_some_and(|object| object.keys().all(|key| allowed.contains(&key.as_str())))
        || !sha256(receipt.get("requestDigest"))
        || !sha256(receipt.get("snapshotKey"))
        || receipt
            .get("requestBytes")
            .and_then(Value::as_u64)
            .is_none_or(|bytes| bytes == 0)
        || receipt.pointer("/observation/physicalRequestDigest") != receipt.get("requestDigest")
        || receipt.pointer("/observation/physicalRequestBytes") != receipt.get("requestBytes")
        || receipt.pointer("/authorization/authorized") != Some(&json!(true))
        || receipt
            .pointer("/authorization/callId")
            .and_then(Value::as_str)
            != Some(call_id)
    {
        return Err(invalid("runtime call identity/accounting binding invalid"));
    }
    if receipt.get("repairOfCallId").is_some_and(|link| {
        !link
            .as_str()
            .is_some_and(|id| !id.trim().is_empty() && id.len() <= 512 && id != call_id)
    }) {
        return Err(invalid("runtime schema repair call link invalid"));
    }
    if receipt
        .get("strictNoRetry")
        .is_some_and(|enabled| enabled.as_bool().is_none())
    {
        return Err(invalid("runtime strict no-retry policy must be boolean"));
    }
    let observation = receipt
        .get("observation")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("runtime call observation missing"))?;
    if let Some(execution) = receipt.get("execution") {
        crate::review_runtime::validate_execution_metadata(execution)?;
    } else if receipt.get("strictNoRetry") == Some(&json!(true)) {
        return Err(invalid(
            "strict runtime call requires execution stage metadata",
        ));
    }
    let observation_fields = [
        "contextId",
        "processId",
        "processCreated",
        "processCreationTicks",
        "processCreationTime",
        "responseDigest",
        "sent",
        "error",
        "usage",
        "rawUsage",
        "reportedApiEquivalentCostUsd",
        "invoiceChargeUsd",
        "physicalRequestDigest",
        "physicalRequestBytes",
        "observedModels",
        "modelPolicyViolation",
        "schemaRejection",
    ];
    if observation
        .keys()
        .any(|key| !observation_fields.contains(&key.as_str()))
    {
        return Err(invalid(
            "runtime call contains unbounded observation fields",
        ));
    }
    if observation
        .get("schemaRejection")
        .is_some_and(|diagnostic| {
            !diagnostic.is_null()
                && !diagnostic.as_object().is_some_and(|fields| {
                    fields.len() == 2
                        && fields
                            .keys()
                            .all(|key| matches!(key.as_str(), "keyword" | "path"))
                        && matches!(
                            diagnostic["keyword"].as_str(),
                            Some("type" | "enum" | "oneOf" | "required" | "additionalProperties")
                        )
                        && diagnostic["path"].as_str().is_some_and(|path| {
                            path.len() <= 256
                                && (path.is_empty() || path.starts_with('/'))
                                && !path.chars().any(char::is_control)
                        })
                })
        })
    {
        return Err(invalid("runtime schema rejection diagnostic invalid"));
    }
    if observation.get("observedModels").is_some_and(|models| {
        !models.as_array().is_some_and(|models| {
            models.len() <= 16
                && models.iter().all(|model| {
                    model
                        .as_str()
                        .is_some_and(|model| !model.is_empty() && model.len() <= 256)
                })
        })
    }) {
        return Err(invalid("runtime observed models exceed bounded metadata"));
    }
    if observation
        .get("modelPolicyViolation")
        .is_some_and(|violation| {
            !violation.is_null()
                && !matches!(
                    violation.as_str(),
                    Some("missing-observation" | "unauthorized-model")
                )
        })
    {
        return Err(invalid("runtime model policy classification invalid"));
    }
    if observation
        .get("reportedApiEquivalentCostUsd")
        .is_some_and(|cost| {
            !cost.is_null()
                && !cost.as_str().is_some_and(|value| {
                    crate::review_runtime::cost::normalize(value).as_deref() == Some(value)
                })
        })
        || observation
            .get("invoiceChargeUsd")
            .is_some_and(|cost| !cost.is_null())
    {
        return Err(invalid(
            "runtime call cost must be bounded canonical USD or unknown",
        ));
    }
    if receipt
        .get("initialContext")
        .is_some_and(|context| context.to_string().len() > 32 * 1024)
    {
        return Err(invalid("runtime call initial context exceeds byte cap"));
    }
    let plan = read_json(&run_dir.join("plan.json"))?;
    if plan.pointer("/epoch/digest").and_then(Value::as_str) != Some(epoch)
        || plan.pointer("/reviewContext/snapshotKey") != receipt.get("snapshotKey")
    {
        return Err(invalid(
            "runtime call does not bind this run epoch/snapshot",
        ));
    }
    let mut evidence = redact_call_diagnostic(receipt);
    evidence["modelAction"] = bounded_call_action(receipt.get("modelAction"));
    if canonical_json_bytes(&evidence)
        .map_err(|error| invalid(error.to_string()))?
        .len()
        > 256 * 1024
    {
        return Err(invalid("runtime call diagnostic exceeds byte cap"));
    }
    Ok(
        json!({"schemaVersion":1,"kind":"legion-audit-runtime-call","macDomain":RUNTIME_CALL_DOMAIN,
        "epochDigest":epoch,"callId":call_id,"requestDigest":receipt.get("requestDigest"),
        "snapshotKey":receipt.get("snapshotKey"),"evidence":evidence}),
    )
}

/// Host-only diagnostic receipt. The MAC authenticates host observations;
/// modelAction remains redacted diagnostic data, never delivery/review proof.
/// Caller persists this returned envelope beside the existing call trace.
pub fn mint_runtime_call(run_dir: &Path, receipt: &Value) -> Result<Value, AuditError> {
    let (key, epoch) = load_epoch(run_dir)?;
    let message = runtime_call_message(run_dir, receipt, &epoch)?;
    let mut mac =
        Hmac::<Sha256>::new_from_slice(&key).map_err(|error| invalid(error.to_string()))?;
    mac.update(&canonical_json_bytes(&message).map_err(|error| invalid(error.to_string()))?);
    let mut envelope = message["evidence"].clone();
    envelope["authentication"] = json!({"alg":"HMAC-SHA256","mac":hex::encode(mac.finalize().into_bytes()),"epochDigest":epoch,"macDomain":RUNTIME_CALL_DOMAIN});
    Ok(envelope)
}

/// Authenticate a persisted host call diagnostic against its run and snapshot.
pub fn verify_runtime_call(run_dir: &Path, envelope: &Value) -> Result<Value, AuditError> {
    let (key, epoch) = load_epoch(run_dir)?;
    let mut evidence = envelope.clone();
    evidence
        .as_object_mut()
        .ok_or_else(|| invalid("runtime call evidence missing"))?
        .remove("authentication");
    let expected = runtime_call_message(run_dir, &evidence, &epoch)?;
    if expected.get("evidence") != Some(&evidence)
        || envelope
            .pointer("/authentication/alg")
            .and_then(Value::as_str)
            != Some("HMAC-SHA256")
        || envelope
            .pointer("/authentication/epochDigest")
            .and_then(Value::as_str)
            != Some(epoch.as_str())
        || envelope
            .pointer("/authentication/macDomain")
            .and_then(Value::as_str)
            != Some(RUNTIME_CALL_DOMAIN)
    {
        return Err(invalid("runtime call binding mismatch"));
    }
    let presented = envelope
        .pointer("/authentication/mac")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("runtime call MAC missing"))?;
    let presented = hex::decode(presented).map_err(|_| invalid("runtime call MAC malformed"))?;
    let mut mac =
        Hmac::<Sha256>::new_from_slice(&key).map_err(|error| invalid(error.to_string()))?;
    mac.update(&canonical_json_bytes(&expected).map_err(|error| invalid(error.to_string()))?);
    mac.verify_slice(&presented)
        .map_err(|_| invalid("runtime call MAC invalid"))?;
    Ok(evidence)
}

fn runtime_delivery_name(request: &ReasoningInvocation) -> String {
    format!(
        "{}.json",
        hex::encode(Sha256::digest(request.request_id.as_bytes()))
    )
}

fn runtime_delivery_message(
    request: &ReasoningInvocation,
    evidence: &Value,
    epoch: &str,
) -> Result<Value, AuditError> {
    Ok(json!({
        "schemaVersion":1, "kind":"legion-audit-runtime-delivery", "macDomain":RUNTIME_DELIVERY_DOMAIN,
        "requestId":request.request_id, "planDigest":request.plan_digest,
        "inventoryDigest":request.inventory_digest, "inventoryGeneration":request.inventory_generation,
        "packetDigest":canonical_digest(&request.packet).map_err(|error| invalid(error.to_string()))?,
        "epochDigest":epoch, "evidence":evidence,
    }))
}

/// Trusted runtime only: mint AFTER actual transport delivers complete packet.
/// The epoch key remains in this host process; model output is never evidence.
pub fn mint_runtime_delivery(
    run_dir: &Path,
    request: &ReasoningInvocation,
    evidence: &Value,
) -> Result<Value, AuditError> {
    super::validate_delivery_evidence(request, evidence).map_err(invalid)?;
    request.validate().map_err(invalid)?;
    let (key, epoch) = load_epoch(run_dir)?;
    let message = runtime_delivery_message(request, evidence, &epoch)?;
    let mut mac =
        Hmac::<Sha256>::new_from_slice(&key).map_err(|error| invalid(error.to_string()))?;
    mac.update(&canonical_json_bytes(&message).map_err(|error| invalid(error.to_string()))?);
    let envelope = json!({"message":message,"authentication":{"alg":"HMAC-SHA256","mac":hex::encode(mac.finalize().into_bytes())}});
    let path = write_atomic(
        &run_dir.join(RUNTIME_DELIVERY_DIR),
        &runtime_delivery_name(request),
        &serde_json::to_vec_pretty(&envelope).map_err(|error| invalid(error.to_string()))?,
    )?;
    Ok(json!({"path":path,"receiptId":evidence.get("receiptId"),"requestId":request.request_id}))
}

fn runtime_delivery(
    run_dir: &Path,
    request: &ReasoningInvocation,
    key: &[u8],
    epoch: &str,
) -> Result<Option<Value>, AuditError> {
    let path = run_dir
        .join(RUNTIME_DELIVERY_DIR)
        .join(runtime_delivery_name(request));
    if !path.exists() {
        return Ok(None);
    }
    let envelope = read_json(&path)?;
    let evidence = envelope
        .pointer("/message/evidence")
        .ok_or_else(|| invalid("runtime delivery evidence missing"))?;
    let expected = runtime_delivery_message(request, evidence, epoch)?;
    if envelope.get("message") != Some(&expected)
        || envelope
            .pointer("/authentication/alg")
            .and_then(Value::as_str)
            != Some("HMAC-SHA256")
    {
        return Err(invalid("runtime delivery binding mismatch"));
    }
    let presented = envelope
        .pointer("/authentication/mac")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("runtime delivery MAC missing"))?;
    let presented =
        hex::decode(presented).map_err(|_| invalid("runtime delivery MAC malformed"))?;
    let mut mac =
        Hmac::<Sha256>::new_from_slice(key).map_err(|error| invalid(error.to_string()))?;
    mac.update(&canonical_json_bytes(&expected).map_err(|error| invalid(error.to_string()))?);
    mac.verify_slice(&presented)
        .map_err(|_| invalid("runtime delivery MAC invalid"))?;
    super::validate_delivery_evidence(request, evidence).map_err(invalid)?;
    Ok(Some(evidence.clone()))
}

const RUNTIME_VERIFICATION_DIR: &str = "runtime-verification";
const RUNTIME_VERIFICATION_DOMAIN: &str = "legion-audit-runtime-verification:v1";

pub(super) fn validate_runtime_verification(
    request: &ReasoningInvocation,
    evidence: &Value,
) -> Result<(), AuditError> {
    let digest = canonical_digest(&request.packet).map_err(|error| invalid(error.to_string()))?;
    if evidence.get("schemaVersion").and_then(Value::as_u64) != Some(1)
        || evidence.get("kind").and_then(Value::as_str) != Some("legion-runtime-verification")
        || evidence.get("requestId").and_then(Value::as_str) != Some(request.request_id.as_str())
        || evidence.get("packetDigest").and_then(Value::as_str) != Some(digest.as_str())
    {
        return Err(invalid("runtime verification binding malformed"));
    }
    let rows = evidence
        .get("findings")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("runtime verification finding ledger missing"))?;
    let mut ids = BTreeSet::new();
    let actor = |value: &Value| -> Result<(String, u64), AuditError> {
        let context = value
            .get("contextId")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| invalid("verification context ID missing"))?;
        let pid = value
            .get("processId")
            .and_then(Value::as_u64)
            .filter(|pid| *pid > 0)
            .ok_or_else(|| invalid("verification process ID missing"))?;
        if value.get("processCreated").and_then(Value::as_bool) != Some(true)
            || value
                .get("responseDigest")
                .and_then(Value::as_str)
                .is_none_or(|value| value.is_empty())
        {
            return Err(invalid(
                "verification host process/response observation missing",
            ));
        }
        Ok((context.to_owned(), pid))
    };
    for row in rows {
        let id = row
            .get("findingId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| invalid("verification finding ID missing"))?;
        if !ids.insert(id) {
            return Err(invalid("duplicate verification finding ID"));
        }
        let original = row
            .get("authorFinding")
            .ok_or_else(|| invalid("verification author finding missing"))?;
        let original_digest =
            canonical_digest(original).map_err(|error| invalid(error.to_string()))?;
        if original.get("id").and_then(Value::as_str) != Some(id)
            || row.get("findingDigest").and_then(Value::as_str) != Some(original_digest.as_str())
        {
            return Err(invalid(
                "verification author finding identity/digest mismatch",
            ));
        }
        if row
            .get("reason")
            .and_then(Value::as_str)
            .is_none_or(|reason| reason.trim().is_empty())
        {
            return Err(invalid("verification disposition reason missing"));
        }
        let author = actor(row.get("author").unwrap_or(&Value::Null))?;
        let verdict = row.get("verdict").and_then(Value::as_str).unwrap_or("");
        if !matches!(verdict, "upheld" | "contradicted" | "unresolved") {
            return Err(invalid("unknown host verification verdict"));
        }
        match row.get("reviewer").filter(|value| !value.is_null()) {
            Some(reviewer) => {
                let reviewer = actor(reviewer)?;
                if author.0 == reviewer.0 || author.1 == reviewer.1 {
                    return Err(invalid(
                        "verification requires distinct host-observed process & context",
                    ));
                }
            }
            None if verdict == "unresolved" => {}
            None => {
                return Err(invalid(
                    "verified disposition has no independent reviewer process",
                ))
            }
        }
        if verdict == "contradicted"
            && row
                .get("contradictionAnchorsVerified")
                .and_then(Value::as_bool)
                != Some(true)
        {
            return Err(invalid(
                "contradicted finding has no verified source contradiction",
            ));
        }
    }
    if rows.is_empty() {
        let review = evidence
            .get("negativeReview")
            .ok_or_else(|| invalid("empty verification requires authenticated negative review"))?;
        let original = &review["authorResult"];
        let original_digest =
            canonical_digest(original).map_err(|error| invalid(error.to_string()))?;
        if review["scope"] != "supplied-frozen-packet"
            || review["authorResultDigest"].as_str() != Some(original_digest.as_str())
            || original["packetDigest"].as_str() != Some(digest.as_str())
            || original["complete"] != true
            || !original["findings"].as_array().is_some_and(Vec::is_empty)
            || !original["withdrawn"].as_array().is_some_and(Vec::is_empty)
        {
            return Err(invalid(
                "negative review author result/scope binding malformed",
            ));
        }
        let author = actor(&review["author"])?;
        let verdict = review["verdict"].as_str().unwrap_or("");
        if !matches!(verdict, "scoped_clean" | "challenged" | "unresolved")
            || review["reason"]
                .as_str()
                .is_none_or(|reason| reason.trim().is_empty())
        {
            return Err(invalid("negative review disposition malformed"));
        }
        match review.get("reviewer").filter(|value| !value.is_null()) {
            Some(reviewer) => {
                let reviewer = actor(reviewer)?;
                if author.0 == reviewer.0 || author.1 == reviewer.1 {
                    return Err(invalid(
                        "negative review requires distinct host-observed process & context",
                    ));
                }
            }
            None if verdict == "unresolved" => {}
            None => return Err(invalid("negative conclusion has no independent reviewer")),
        }
        if verdict != "unresolved"
            && (review["anchorsVerified"] != true
                || review["evidence"].as_array().is_none_or(Vec::is_empty)
                || review["concreteCase"]
                    .as_str()
                    .is_none_or(|case| case.trim().is_empty()))
        {
            return Err(invalid(
                "negative conclusion requires anchored source challenge",
            ));
        }
        if verdict == "scoped_clean" && review["contextComplete"] != true {
            return Err(invalid(
                "partial source challenge cannot establish scoped clean claim",
            ));
        }
        if verdict != "unresolved"
            && review["evidence"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|anchor| {
                    !request.packet["excerpts"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|excerpt| {
                            excerpt["path"]
                                .as_str()
                                .is_some_and(|path| anchor["path"] == path)
                        })
                })
        {
            return Err(invalid(
                "negative review anchor outside supplied frozen packet",
            ));
        }
    } else if evidence.get("negativeReview").is_some() {
        return Err(invalid(
            "negative review cannot replace candidate dispositions",
        ));
    }
    Ok(())
}

/// Host-only independent verification receipt, isolated from model output.
pub fn mint_runtime_verification(
    run_dir: &Path,
    request: &ReasoningInvocation,
    evidence: &Value,
) -> Result<Value, AuditError> {
    validate_runtime_verification(request, evidence)?;
    request.validate().map_err(invalid)?;
    let (key, epoch) = load_epoch(run_dir)?;
    let mut message = runtime_delivery_message(request, evidence, &epoch)?;
    message["kind"] = json!("legion-audit-runtime-verification");
    message["macDomain"] = json!(RUNTIME_VERIFICATION_DOMAIN);
    let mut mac =
        Hmac::<Sha256>::new_from_slice(&key).map_err(|error| invalid(error.to_string()))?;
    mac.update(&canonical_json_bytes(&message).map_err(|error| invalid(error.to_string()))?);
    let envelope = json!({"message":message,"authentication":{"alg":"HMAC-SHA256","mac":hex::encode(mac.finalize().into_bytes())}});
    let path = write_atomic(
        &run_dir.join(RUNTIME_VERIFICATION_DIR),
        &runtime_delivery_name(request),
        &serde_json::to_vec_pretty(&envelope).map_err(|error| invalid(error.to_string()))?,
    )?;
    Ok(json!({"path":path,"requestId":request.request_id}))
}

/// Read-only admission of existing host delivery & independent verification.
/// The supplied invocation must be exactly the persisted native packet; this
/// accessor never issues receipts, changes trust or exposes epoch key material.
pub fn authenticated_runtime_evidence(
    run_dir: &Path,
    request: &ReasoningInvocation,
) -> Result<Value, AuditError> {
    request.validate().map_err(invalid)?;
    let saved: PendingLensWork = serde_json::from_value(read_json(
        &run_dir
            .join(LENS_PACKET_DIR)
            .join(request.packet_file_name()),
    )?)
    .map_err(|error| invalid(error.to_string()))?;
    if saved.provider_id != request.provider_id || saved.request != *request {
        return Err(invalid(
            "runtime evidence invocation differs from persisted packet",
        ));
    }
    let (key, epoch) = load_epoch(run_dir)?;
    let mut evidence = json!({
        "delivery": runtime_delivery(run_dir, request, &key, &epoch)?,
        "verification": runtime_verification(run_dir, request, &key, &epoch)?,
    });
    if request.provider_id == ADJUDICATOR_PROVIDER_ID {
        evidence["adjudication"] = json!(runtime_adjudication(run_dir, request, &key, &epoch)?);
    }
    Ok(evidence)
}

fn runtime_verification(
    run_dir: &Path,
    request: &ReasoningInvocation,
    key: &[u8],
    epoch: &str,
) -> Result<Option<Value>, AuditError> {
    let path = run_dir
        .join(RUNTIME_VERIFICATION_DIR)
        .join(runtime_delivery_name(request));
    if !path.exists() {
        return Ok(None);
    }
    let envelope = read_json(&path)?;
    let evidence = envelope
        .pointer("/message/evidence")
        .ok_or_else(|| invalid("runtime verification evidence missing"))?;
    let mut expected = runtime_delivery_message(request, evidence, epoch)?;
    expected["kind"] = json!("legion-audit-runtime-verification");
    expected["macDomain"] = json!(RUNTIME_VERIFICATION_DOMAIN);
    if envelope.get("message") != Some(&expected)
        || envelope
            .pointer("/authentication/alg")
            .and_then(Value::as_str)
            != Some("HMAC-SHA256")
    {
        return Err(invalid("runtime verification binding mismatch"));
    }
    let presented = envelope
        .pointer("/authentication/mac")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("runtime verification MAC missing"))?;
    let presented =
        hex::decode(presented).map_err(|_| invalid("runtime verification MAC malformed"))?;
    let mut mac =
        Hmac::<Sha256>::new_from_slice(key).map_err(|error| invalid(error.to_string()))?;
    mac.update(&canonical_json_bytes(&expected).map_err(|error| invalid(error.to_string()))?);
    mac.verify_slice(&presented)
        .map_err(|_| invalid("runtime verification MAC invalid"))?;
    validate_runtime_verification(request, evidence)?;
    Ok(Some(evidence.clone()))
}

pub(super) fn verification_projection_gaps(
    provider_id: &str,
    proof: Option<&Value>,
    findings: &[Value],
    withdrawn: &[Value],
) -> Result<Vec<String>, AuditError> {
    let Some(proof) = proof else {
        return Ok(vec![format!("verification-unverified:{provider_id}:missing authenticated independent verification receipt")]);
    };
    let rows = proof["findings"]
        .as_array()
        .ok_or_else(|| invalid("verification ledger malformed"))?;
    let mut accounted = BTreeSet::new();
    let mut gaps = Vec::new();
    if rows.is_empty() {
        let review = proof
            .get("negativeReview")
            .ok_or_else(|| invalid("empty verification has no negative review"))?;
        match review["verdict"].as_str() {
            Some("scoped_clean")
                if review["scope"] == "supplied-frozen-packet"
                    && review["anchorsVerified"] == true
                    && review["contextComplete"] == true => {}
            Some("challenged" | "unresolved") => gaps.push(format!(
                "verification-negative-{}:{provider_id}:{}",
                review["verdict"].as_str().unwrap(),
                review["reason"]
                    .as_str()
                    .unwrap_or("missing independent conclusion")
            )),
            _ => return Err(invalid("negative verification disposition malformed")),
        }
    }
    for row in rows {
        let id = row["findingId"]
            .as_str()
            .ok_or_else(|| invalid("verification ID missing"))?;
        let verdict = row["verdict"].as_str().unwrap_or("");
        let original = &row["authorFinding"];
        let live = findings
            .iter()
            .find(|finding| finding.get("id").and_then(Value::as_str) == Some(id));
        let dropped = withdrawn
            .iter()
            .find(|finding| finding.get("id").and_then(Value::as_str) == Some(id));
        match verdict {
            "upheld" | "unresolved" => {
                let finding =
                    live.ok_or_else(|| invalid(format!("verification lost live finding {id}")))?;
                if dropped.is_some() {
                    return Err(invalid("finding both live & withdrawn"));
                }
                let correctness = provider_id == "reasoning.correctness"
                    || original.get("lens").and_then(Value::as_str) == Some("correctness");
                let clean = |finding: &Value| {
                    let mut value = finding.clone();
                    if let Some(object) = value.as_object_mut() {
                        object.remove("verifyStatus");
                        if correctness {
                            object.remove("verificationMethod");
                        }
                    }
                    value
                };
                if clean(finding) != clean(original) {
                    return Err(invalid(format!(
                        "verification changed finding {id} beyond allowed status fields"
                    )));
                }
                let expected = if verdict == "upheld" {
                    "verified"
                } else {
                    "unverified"
                };
                if finding.get("verifyStatus").and_then(Value::as_str) != Some(expected)
                    || (correctness
                        && finding.get("verificationMethod").and_then(Value::as_str)
                            != Some("adversarial-skeptic-pass"))
                {
                    return Err(invalid(
                        "finding verification fields disagree with host receipt",
                    ));
                }
                if verdict == "unresolved" {
                    gaps.push(format!("verification-unresolved:{provider_id}:{id}"));
                }
            }
            "contradicted" => {
                if live.is_some() {
                    return Err(invalid("contradicted finding still marked live"));
                }
                let withdrawal = dropped.ok_or_else(|| {
                    invalid(format!("verified contradiction lost withdrawal {id}"))
                })?;
                let disproof = withdrawal
                    .get("disproof")
                    .ok_or_else(|| invalid("withdrawal disproof missing"))?;
                let anchors = row
                    .get("evidence")
                    .and_then(Value::as_array)
                    .ok_or_else(|| invalid("contradiction anchor evidence missing"))?;
                if !anchors.contains(disproof) {
                    return Err(invalid(
                        "withdrawal disproof differs from host contradiction evidence",
                    ));
                }
            }
            _ => return Err(invalid("unknown verification disposition")),
        }
        accounted.insert(id);
    }
    for finding in findings.iter().chain(withdrawn) {
        if finding
            .get("id")
            .and_then(Value::as_str)
            .is_none_or(|id| !accounted.contains(id))
        {
            return Err(invalid(
                "finding/withdrawal missing host verification disposition",
            ));
        }
    }
    Ok(gaps)
}

fn verification_result_gaps(
    provider_id: &str,
    proof: Option<&Value>,
    findings: &[Value],
    withdrawn: &[Value],
    frozen: &FrozenFiles<'_>,
) -> Result<Vec<String>, AuditError> {
    let gaps = verification_projection_gaps(provider_id, proof, findings, withdrawn)?;
    for row in proof
        .and_then(|proof| proof.get("findings"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if row.get("verdict").and_then(Value::as_str) == Some("contradicted") {
            for anchor in row
                .get("evidence")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                frozen.check("host verification contradiction", Some(anchor))?;
            }
        }
    }
    if let Some(review) = proof.and_then(|proof| proof.get("negativeReview")) {
        if matches!(
            review["verdict"].as_str(),
            Some("scoped_clean" | "challenged")
        ) {
            for anchor in review["evidence"].as_array().into_iter().flatten() {
                frozen.check("host negative review", Some(anchor))?;
            }
        }
    }
    Ok(gaps)
}

const RUNTIME_ADJUDICATION_DIR: &str = "runtime-adjudication";
const RUNTIME_ADJUDICATION_DOMAIN: &str = "legion-audit-runtime-adjudication:v1";

fn validate_runtime_adjudication(
    request: &ReasoningInvocation,
    packet: &Value,
    observation: &Value,
) -> Result<(), AuditError> {
    if request.provider_id != ADJUDICATOR_PROVIDER_ID
        || observation.get("schemaVersion").and_then(Value::as_u64) != Some(1)
        || observation.get("kind").and_then(Value::as_str)
            != Some("legion-adjudication-stage-observation")
        || observation
            .get("workItemId")
            .and_then(Value::as_str)
            .is_none_or(|id| id.is_empty())
        || observation
            .get("observedContextId")
            .and_then(Value::as_str)
            .is_none_or(|id| id.is_empty())
        || observation
            .get("processId")
            .and_then(Value::as_u64)
            .is_none_or(|pid| pid == 0)
        || observation.get("processCreated").and_then(Value::as_bool) != Some(true)
        || observation
            .get("responseDigest")
            .and_then(Value::as_str)
            .is_none_or(|id| id.is_empty())
        || observation.get("complete").and_then(Value::as_bool) != Some(true)
        || observation.get("truncated").and_then(Value::as_bool) != Some(false)
    {
        return Err(invalid(
            "runtime adjudication observation malformed/incomplete",
        ));
    }
    let child =
        if packet.get("kind").and_then(Value::as_str) == Some("legion-audit-adjudication-seat") {
            packet
                .get("packet")
                .ok_or_else(|| invalid("runtime stage wrapper has no child packet"))?
        } else {
            packet
        };
    let packet_digest = canonical_digest(child).map_err(|error| invalid(error.to_string()))?;
    let bytes = canonical_json_bytes(child)
        .map_err(|error| invalid(error.to_string()))?
        .len() as u64;
    if observation.get("workPacketDigest").and_then(Value::as_str) != Some(packet_digest.as_str())
        || observation
            .get("deliveredPacketBytes")
            .and_then(Value::as_u64)
            != Some(bytes)
    {
        return Err(invalid(
            "runtime adjudication delivery does not bind exact child packet",
        ));
    }
    Ok(())
}

/// Authenticated observation of exactly the child packet actually sent. This
/// never claims delivery of the parent packet or of another stage's evidence.
pub fn mint_runtime_adjudication(
    run_dir: &Path,
    request: &ReasoningInvocation,
    stage_packet: &Value,
    observation: &Value,
) -> Result<Value, AuditError> {
    request.validate().map_err(invalid)?;
    validate_runtime_adjudication(request, stage_packet, observation)?;
    let (key, epoch) = load_epoch(run_dir)?;
    let payload = json!({"stagePacket":stage_packet,"observation":observation});
    let mut message = runtime_delivery_message(request, &payload, &epoch)?;
    message["kind"] = json!("legion-audit-runtime-adjudication");
    message["macDomain"] = json!(RUNTIME_ADJUDICATION_DOMAIN);
    let mut mac =
        Hmac::<Sha256>::new_from_slice(&key).map_err(|error| invalid(error.to_string()))?;
    mac.update(&canonical_json_bytes(&message).map_err(|error| invalid(error.to_string()))?);
    let envelope = json!({"message":message,"authentication":{"alg":"HMAC-SHA256","mac":hex::encode(mac.finalize().into_bytes())}});
    let identity = json!([
        request.request_id,
        observation.get("workItemId"),
        observation.get("observedContextId")
    ]);
    let name = format!(
        "{}.json",
        hex::encode(Sha256::digest(
            canonical_json_bytes(&identity).map_err(|error| invalid(error.to_string()))?
        ))
    );
    let path = write_atomic(
        &run_dir.join(RUNTIME_ADJUDICATION_DIR),
        &name,
        &serde_json::to_vec_pretty(&envelope).map_err(|error| invalid(error.to_string()))?,
    )?;
    Ok(json!({"path":path,"workItemId":observation.get("workItemId")}))
}

fn runtime_adjudication(
    run_dir: &Path,
    request: &ReasoningInvocation,
    key: &[u8],
    epoch: &str,
) -> Result<Vec<Value>, AuditError> {
    let directory = run_dir.join(RUNTIME_ADJUDICATION_DIR);
    if !directory.exists() {
        return Ok(Vec::new());
    }
    let mut paths = fs::read_dir(&directory)
        .map_err(|error| invalid(error.to_string()))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| invalid(error.to_string()))?;
    paths.sort();
    let mut observations = Vec::new();
    for path in paths.into_iter().filter(|path| {
        path.extension()
            .is_some_and(|extension| extension == "json")
    }) {
        let envelope = read_json(&path)?;
        if envelope
            .pointer("/message/requestId")
            .and_then(Value::as_str)
            != Some(request.request_id.as_str())
        {
            continue;
        }
        let payload = envelope
            .pointer("/message/evidence")
            .ok_or_else(|| invalid("runtime stage payload missing"))?;
        let packet = payload
            .get("stagePacket")
            .ok_or_else(|| invalid("runtime stage packet missing"))?;
        let observation = payload
            .get("observation")
            .ok_or_else(|| invalid("runtime stage observation missing"))?;
        let mut expected = runtime_delivery_message(request, payload, epoch)?;
        expected["kind"] = json!("legion-audit-runtime-adjudication");
        expected["macDomain"] = json!(RUNTIME_ADJUDICATION_DOMAIN);
        if envelope.get("message") != Some(&expected)
            || envelope
                .pointer("/authentication/alg")
                .and_then(Value::as_str)
                != Some("HMAC-SHA256")
        {
            return Err(invalid("runtime stage parent binding mismatch"));
        }
        let presented = envelope
            .pointer("/authentication/mac")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("runtime stage MAC missing"))?;
        let presented =
            hex::decode(presented).map_err(|_| invalid("runtime stage MAC malformed"))?;
        let mut mac =
            Hmac::<Sha256>::new_from_slice(key).map_err(|error| invalid(error.to_string()))?;
        mac.update(&canonical_json_bytes(&expected).map_err(|error| invalid(error.to_string()))?);
        mac.verify_slice(&presented)
            .map_err(|_| invalid("runtime stage MAC invalid"))?;
        validate_runtime_adjudication(request, packet, observation)?;
        observations.push(observation.clone());
    }
    Ok(observations)
}

/// Lens-schema finding fields (`lens_schemas.rs`: the shared shape plus the
/// per-lens extras `verificationMethod`, `ponytailTag`, `parentFindingId`)
/// that the consolidated finding projection carries in `evidence`.
/// `reviewAxis`/`sourceQuote`/`sourceLocation`/`disposition`/
/// `changeAttribution` are projected by `report.rs` from `lensFindings`.
const LENS_TRIAGE_FIELDS: &[&str] = &[
    "lens",
    "confidence",
    "verifyStatus",
    "verificationMethod",
    "ponytailTag",
    "parentFindingId",
    "action",
    "failureScenario",
];

pub(super) fn invalid(message: impl Into<String>) -> AuditError {
    AuditError::Invalid(message.into())
}

pub(super) fn io(error: std::io::Error, what: &str) -> AuditError {
    AuditError::Invalid(format!("{what}: {error}"))
}

pub(super) fn read_json(path: &Path) -> Result<Value, AuditError> {
    let bytes =
        fs::read(path).map_err(|error| io(error, &format!("could not read {}", path.display())))?;
    serde_json::from_slice(&bytes)
        .map_err(|error| invalid(format!("{} is not valid JSON: {error}", path.display())))
}

pub(super) fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, AuditError> {
    fs::create_dir_all(dir).map_err(|error| io(error, "could not create run directory"))?;
    let destination = dir.join(name);
    let temporary = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    fs::write(&temporary, bytes).map_err(|error| io(error, "could not write run artifact"))?;
    fs::rename(&temporary, &destination)
        .map_err(|error| io(error, "could not publish run artifact"))?;
    Ok(destination)
}

// ---------------------------------------------------------------------------
// Epoch key
// ---------------------------------------------------------------------------

/// Digest recorded in the plan and report for an epoch key. It identifies the
/// key without revealing it.
pub fn epoch_digest(key: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(EPOCH_DOMAIN);
    hasher.update(key);
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

/// A fresh 32-byte key for one audit run (plan signing or receipt MACs).
pub fn ephemeral_key() -> Vec<u8> {
    // No key is ever derived from weaker state: without OS entropy the run stops.
    random_key().expect("operating-system entropy is required for key material")
}

fn random_key() -> Result<Vec<u8>, AuditError> {
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|error| invalid(format!("entropy unavailable: {error}")))?;
    Ok(key.to_vec())
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), AuditError> {
    use std::io::Write;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|error| io(error, "could not create epoch key"))?;
    file.write_all(bytes)
        .map_err(|error| io(error, "could not write epoch key"))
}

/// Where a run's lens epoch key was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpochKeySource {
    /// Per-user host state directory (the only custody new runs use).
    HostState,
    /// Legacy `<run>/epoch.key`: weak custody (key sits beside the receipts it
    /// MACs).
    LegacyRunDir,
}

fn host_epoch_key_dir() -> Result<PathBuf, AuditError> {
    crate::integrity::host_plan_key_dir()?
        .parent()
        .map(|state| state.join(EPOCH_KEY_DIR))
        .ok_or_else(|| invalid("user state root unavailable"))
}

fn host_epoch_key_path(directory: &Path, digest: &str) -> Result<PathBuf, AuditError> {
    let hex_digest = digest
        .strip_prefix("sha256:")
        .filter(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| invalid("epoch digest is not canonical sha256"))?;
    Ok(directory.join(format!("{hex_digest}.key")))
}

fn read_epoch_key_file(path: &Path) -> Result<Vec<u8>, AuditError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path)
            .map_err(|error| io(error, "run has no epoch key; rerun `legion audit --out`"))?
            .permissions()
            .mode();
        if mode & 0o077 != 0 {
            return Err(invalid(
                "epoch key is readable by group or others; refusing to use it",
            ));
        }
    }
    let text = fs::read_to_string(path)
        .map_err(|error| io(error, "run has no epoch key; rerun `legion audit --out`"))?;
    let key = hex::decode(text.trim()).map_err(|_| invalid("epoch key is not hex"))?;
    if key.len() < 16 {
        return Err(invalid("epoch key is too short"));
    }
    Ok(key)
}

/// Generates a fresh per-run epoch key in host custody (per-user state
/// directory, mode 0600, create-new; never inside `run_dir`), discarding any
/// receipts and any legacy run-directory key a previous run left there, and
/// returns its digest. The run records only the digest.
pub fn create_epoch(run_dir: &Path) -> Result<String, AuditError> {
    use std::io::Write;
    fs::create_dir_all(run_dir).map_err(|error| io(error, "could not create run directory"))?;
    let key = random_key()?;
    let digest = epoch_digest(&key);
    let directory = host_epoch_key_dir()?;
    let path = host_epoch_key_path(&directory, &digest)?;
    fs::create_dir_all(&directory)
        .map_err(|error| io(error, "could not create lens epoch key directory"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
            .map_err(|error| io(error, "could not restrict lens epoch key directory"))?;
    }
    if let (Ok(resolved), Ok(run)) = (directory.canonicalize(), run_dir.canonicalize()) {
        if resolved.starts_with(&run) {
            return Err(invalid(
                "epoch key custody must be outside the run directory",
            ));
        }
    }
    let _ = fs::remove_file(run_dir.join(EPOCH_KEY_FILE));
    let _ = fs::remove_dir_all(run_dir.join(LENS_RECEIPT_DIR));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&path)
        .map_err(|error| io(error, "could not store epoch key"))?;
    file.write_all(hex::encode(&key).as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|error| io(error, "could not write epoch key"))?;
    let reference = serde_json::to_vec(&json!({"digest": digest}))
        .map_err(|error| invalid(error.to_string()))?;
    let _ = fs::remove_file(run_dir.join(EPOCH_REF_FILE));
    fs::write(run_dir.join(EPOCH_REF_FILE), reference)
        .map_err(|error| io(error, "could not write epoch reference"))?;
    Ok(digest)
}

/// Installs a caller-supplied epoch key (>= 16 bytes) as the run's epoch key,
/// clearing stale lens receipts like `create_epoch`. Used by a follow-up of a
/// legacy run whose plan key and epoch key are one run-directory key, so the
/// follow-up inherits the parent's key instead of minting a fresh one. This is
/// the legacy weak-custody layout and is reported as such on verification.
pub(crate) fn install_epoch_key(run_dir: &Path, key: &[u8]) -> Result<String, AuditError> {
    if key.len() < 16 {
        return Err(invalid("epoch key is too short"));
    }
    fs::create_dir_all(run_dir).map_err(|error| io(error, "could not create run directory"))?;
    let path = run_dir.join(EPOCH_KEY_FILE);
    let _ = fs::remove_file(&path);
    let _ = fs::remove_file(run_dir.join(EPOCH_REF_FILE));
    let _ = fs::remove_dir_all(run_dir.join(LENS_RECEIPT_DIR));
    write_private(&path, hex::encode(key).as_bytes())?;
    Ok(epoch_digest(key))
}

/// Epoch digest a run names: `plan.json` `/epoch/digest`, else `epoch.ref`.
/// Both are unsigned selectors; the key found for the digest must hash back
/// to it, and the plan seal and receipts are checked against that key.
fn recorded_epoch_digest(run_dir: &Path) -> (Option<String>, bool) {
    let plan: Option<Value> = fs::read(run_dir.join("plan.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let host_custody = plan
        .as_ref()
        .and_then(|plan| plan.get("planKey"))
        .is_some_and(|value| !value.is_null());
    let digest = plan
        .as_ref()
        .and_then(|plan| plan.pointer("/epoch/digest"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .or_else(|| {
            fs::read(run_dir.join(EPOCH_REF_FILE))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .and_then(|value| {
                    value
                        .get("digest")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                })
        });
    (digest, host_custody)
}

/// Host-custody epoch key for a run whose `plan` carries no `planKey`: the
/// digest is taken from `plan.epoch.digest`, else `<run>/epoch.ref` (both
/// unsigned selectors); the key found in host custody must hash back to it.
/// `None` when the run names no digest or no host key exists for it (the
/// caller may then consider the legacy layout); `Some(Err)` when a host key
/// exists but is unusable or mismatched. Never reads `<run>/epoch.key`.
pub(crate) fn host_epoch_key_for_plan(
    run_dir: &Path,
    plan: &Value,
) -> Option<Result<Vec<u8>, AuditError>> {
    let recorded = plan
        .pointer("/epoch/digest")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .or_else(|| {
            fs::read(run_dir.join(EPOCH_REF_FILE))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .and_then(|value| {
                    value
                        .get("digest")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                })
        })?;
    let path = host_epoch_key_dir()
        .and_then(|dir| host_epoch_key_path(&dir, &recorded))
        .ok()?;
    if !path.is_file() {
        return None;
    }
    Some(read_epoch_key_file(&path).and_then(|key| {
        if epoch_digest(&key) == recorded {
            Ok(key)
        } else {
            Err(invalid("host epoch key does not match the recorded epoch"))
        }
    }))
}

/// Loads the epoch key of a run, its digest and where it was found. A host
/// key matching the run's recorded epoch digest always wins; the legacy
/// `<run>/epoch.key` is consulted only when no host key exists for the run and
/// the run records no host plan-key binding, so a planted run-dir key never
/// replaces or supplements a new run's custody.
pub fn load_epoch_with_source(
    run_dir: &Path,
) -> Result<(Vec<u8>, String, EpochKeySource), AuditError> {
    let (recorded, host_custody_run) = recorded_epoch_digest(run_dir);
    if let Some(recorded) = &recorded {
        if let Ok(path) = host_epoch_key_dir().and_then(|dir| host_epoch_key_path(&dir, recorded)) {
            if path.is_file() {
                let key = read_epoch_key_file(&path)?;
                let digest = epoch_digest(&key);
                if &digest != recorded {
                    return Err(invalid("host epoch key does not match the recorded epoch"));
                }
                return Ok((key, digest, EpochKeySource::HostState));
            }
        }
    }
    if host_custody_run || (recorded.is_some() && !run_dir.join(EPOCH_KEY_FILE).is_file()) {
        return Err(invalid(
            "run has no epoch key in host custody; rerun `legion audit --out`",
        ));
    }
    let key = read_epoch_key_file(&run_dir.join(EPOCH_KEY_FILE))?;
    let digest = epoch_digest(&key);
    Ok((key, digest, EpochKeySource::LegacyRunDir))
}

/// Loads the epoch key of a run and its digest.
pub fn load_epoch(run_dir: &Path) -> Result<(Vec<u8>, String), AuditError> {
    load_epoch_with_source(run_dir).map(|(key, digest, _)| (key, digest))
}

/// After the report of a finalized run is rewritten (lens ingest, follow-up
/// reconciliation), bind the new report bytes into the journal: appends
/// `report_updated` and re-signs the anchor under the run plan key. A run with
/// no finalized journal is left alone (`Ok(false)`); `legion verify` fails a
/// schema-2 run whose report matches neither the finalized nor the last
/// updated digest. Call after `report.json` is durably written.
pub fn record_report_update(run_dir: &Path, report_bytes: &[u8]) -> Result<bool, AuditError> {
    if !run_dir.join(crate::journal::EVENTS_FILE).exists() {
        return Ok(false);
    }
    let plan = read_json(&run_dir.join("plan.json"))?;
    let plan_digest = plan
        .pointer("/seal/digest")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("plan.json has no seal digest"))?;
    let key = crate::integrity::plan_signing_key_for_run(run_dir)?;
    crate::journal::record_report_update(
        run_dir,
        plan_digest,
        &key,
        &crate::journal::bytes_digest(report_bytes),
    )
}

// ---------------------------------------------------------------------------
// Anchors
// ---------------------------------------------------------------------------

fn safe_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains(':')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

struct FrozenFiles<'a> {
    root: &'a Path,
    digests: BTreeMap<String, String>,
    snapshot: Option<&'a crate::snapshot::FrozenSnapshot>,
    source_sides: BTreeMap<String, String>,
}

#[cfg(test)]
mod provider_universe_binding_tests {
    use super::{
        derive_provider_scope, provider_ids_in_plan_order, reject_provider_universe_execution_plan,
        verify_provider_universe_binding,
    };
    use crate::plan::{AuditPlan, AuditProvider, ProviderKind, PROVIDER_UNIVERSE_BOUND};
    use serde_json::{json, Value};
    use std::collections::{BTreeMap, BTreeSet};

    const KEY: &[u8] = b"provider-universe-test-key";

    fn plan(mut bounds: BTreeMap<String, Value>) -> AuditPlan {
        bounds.extend(
            crate::execution_policy::binding()
                .as_object()
                .unwrap()
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        AuditPlan {
            schema_version: 1,
            repository_id: "/repo".into(),
            inventory_generation: "generation-1".into(),
            inventory_digest: format!("sha256:{}", "a".repeat(64)),
            providers: Vec::new(),
            bounds,
            excluded_conditional_providers: Vec::new(),
        }
    }

    fn signed(plan: &AuditPlan) -> (String, String) {
        (
            crate::integrity::plan_digest(plan).unwrap(),
            crate::integrity::sign(plan, KEY).unwrap(),
        )
    }

    fn marked_plan(selected_plan_digest: &str) -> AuditPlan {
        plan(BTreeMap::from([(
            PROVIDER_UNIVERSE_BOUND.into(),
            json!({
                "schemaVersion": 1,
                "purpose": "audit-provider-universe",
                "selectedPlanDigest": selected_plan_digest,
            }),
        )]))
    }

    #[test]
    fn signed_universe_marker_prevents_filtered_plan_substitution() {
        let selected = plan(BTreeMap::new());
        let selected_digest = crate::integrity::plan_digest(&selected).unwrap();
        let substituted = selected.clone();
        let (digest, signature) = signed(&substituted);
        assert!(!verify_provider_universe_binding(
            &substituted,
            &digest,
            &signature,
            KEY,
            &selected_digest,
        )
        .unwrap());

        let universe = marked_plan(&selected_digest);
        let (digest, signature) = signed(&universe);
        assert!(verify_provider_universe_binding(
            &universe,
            &digest,
            &signature,
            KEY,
            &selected_digest,
        )
        .unwrap());
    }

    #[test]
    fn changed_marker_signature_or_selected_plan_binding_is_rejected() {
        let selected = plan(BTreeMap::new());
        let selected_digest = crate::integrity::plan_digest(&selected).unwrap();
        let universe = marked_plan(&selected_digest);
        let (digest, signature) = signed(&universe);

        let mut changed = universe.clone();
        changed.bounds.get_mut(PROVIDER_UNIVERSE_BOUND).unwrap()["purpose"] =
            json!("ordinary-plan");
        assert!(verify_provider_universe_binding(
            &changed,
            &digest,
            &signature,
            KEY,
            &selected_digest,
        )
        .is_err());
        assert!(verify_provider_universe_binding(
            &universe,
            &digest,
            &format!("hmac-sha256:{}", "0".repeat(64)),
            KEY,
            &selected_digest,
        )
        .is_err());

        let unsupported = plan(BTreeMap::from([(
            PROVIDER_UNIVERSE_BOUND.into(),
            json!({
                "schemaVersion": 2,
                "purpose": "audit-provider-universe",
                "selectedPlanDigest": selected_digest,
            }),
        )]));
        let (digest, signature) = signed(&unsupported);
        assert!(verify_provider_universe_binding(
            &unsupported,
            &digest,
            &signature,
            KEY,
            &selected_digest,
        )
        .is_err());

        let wrong_binding = marked_plan(&format!("sha256:{}", "b".repeat(64)));
        let (digest, signature) = signed(&wrong_binding);
        assert!(verify_provider_universe_binding(
            &wrong_binding,
            &digest,
            &signature,
            KEY,
            &selected_digest,
        )
        .is_err());
    }

    #[test]
    fn legacy_scope_is_unknown_and_full_or_narrow_coverage_is_derived_from_signed_sets() {
        let selected = plan(BTreeMap::new());
        let selected_digest = crate::integrity::plan_digest(&selected).unwrap();
        let (digest, signature) = signed(&selected);
        assert!(!verify_provider_universe_binding(
            &selected,
            &digest,
            &signature,
            KEY,
            &selected_digest,
        )
        .unwrap());

        let applicable =
            BTreeSet::from(["security.source".to_owned(), "security.secrets".to_owned()]);
        let full_selected = applicable.clone();
        let (full, omitted) = derive_provider_scope(&applicable, &full_selected);
        assert_eq!(full, vec!["security.secrets", "security.source"]);
        assert!(omitted.is_empty());

        let narrow_selected = BTreeSet::from(["security.source".to_owned()]);
        let (selected, omitted) = derive_provider_scope(&applicable, &narrow_selected);
        assert_eq!(selected, vec!["security.source"]);
        assert_eq!(omitted, vec!["security.secrets"]);
    }

    #[test]
    fn universe_purpose_marker_cannot_be_reused_as_an_execution_plan() {
        let ordinary = plan(BTreeMap::new());
        assert!(reject_provider_universe_execution_plan(&ordinary).is_ok());

        let universe = marked_plan(&format!("sha256:{}", "a".repeat(64)));
        assert!(reject_provider_universe_execution_plan(&universe).is_err());
    }

    #[test]
    fn planned_provider_coverage_keeps_signed_dag_order() {
        let provider = |id: &str, dependencies: &[&str]| AuditProvider {
            id: id.into(),
            version: "1".into(),
            role: "scanner".into(),
            phase: "scan".into(),
            lens_ids: Vec::new(),
            dependencies: dependencies
                .iter()
                .map(|dependency| (*dependency).into())
                .collect(),
            kind: ProviderKind::BuiltIn,
            configuration: BTreeMap::new(),
            bounds: BTreeMap::new(),
            clean_claim: "none".into(),
            benchmark_status: "not-required".into(),
            benchmark_required_for_clean_claim: false,
            qualification_digest: None,
            required: true,
        };
        let mut signed_plan = plan(BTreeMap::new());
        signed_plan.providers = vec![provider("zeta", &[]), provider("alpha", &["zeta"])];

        assert_eq!(
            provider_ids_in_plan_order(&signed_plan),
            vec!["zeta".to_owned(), "alpha".to_owned()]
        );
    }
}

#[cfg(test)]
mod variant_anchor_scope_tests {
    use super::{
        ensure_variant_anchor_in_scope, set_derived_provider_coverage,
        verify_precompile_provider_selection,
    };
    use rightkit_evidence_contracts::ReportV1;
    use serde_json::json;
    use std::collections::BTreeSet;

    #[test]
    fn variant_anchors_must_be_inside_frozen_analysis_paths() {
        let denominator = vec!["src/db.rs".to_owned(), "src/db_sibling.rs".to_owned()];
        assert!(ensure_variant_anchor_in_scope(
            super::followup::VARIANT_PROVIDER_ID,
            &denominator,
            "src/db_sibling.rs",
            "variant finding",
        )
        .is_ok());
        assert!(ensure_variant_anchor_in_scope(
            super::followup::VARIANT_PROVIDER_ID,
            &denominator,
            "src/unrelated.rs",
            "variant finding",
        )
        .is_err());
    }

    #[test]
    fn other_lenses_keep_their_own_anchor_contract() {
        assert!(ensure_variant_anchor_in_scope(
            "reasoning.security",
            &["src/db.rs".to_owned()],
            "src/unrelated.rs",
            "security finding",
        )
        .is_ok());
    }

    #[test]
    fn legacy_ingest_drops_unbound_provider_coverage_claim() {
        let mut report: ReportV1 = serde_json::from_value(json!({
            "schema_version": 1,
            "report_id": "scope-claim-test",
            "status": "incomplete",
            "findings": [],
            "gaps": [],
            "claims": {
                "providerCoverage": {
                    "fullAudit": true,
                    "fullScope": false,
                    "excludedApplicableProviders": ["security.secret-scan"]
                }
            },
            "targets": []
        }))
        .unwrap();

        set_derived_provider_coverage(&mut report, None, true, 1);

        assert!(!report.claims.contains_key("providerCoverage"));
    }

    #[test]
    fn ingest_rebuilds_provider_coverage_from_verified_scope() {
        let mut report: ReportV1 = serde_json::from_value(json!({
            "schema_version": 1,
            "report_id": "scope-claim-test",
            "status": "incomplete",
            "findings": [],
            "gaps": [],
            "claims": {
                "providerCoverage": {"fullAudit": true, "fullScope": true}
            },
            "targets": []
        }))
        .unwrap();

        set_derived_provider_coverage(
            &mut report,
            Some(json!({
                "scope": "frozen-native-provider-plan",
                "fullScope": false,
                "excludedApplicableProviders": ["security.secret-scan"]
            })),
            true,
            2,
        );

        let coverage = &report.claims["providerCoverage"];
        assert_eq!(coverage["planComplete"], json!(true));
        assert_eq!(coverage["fullScope"], json!(false));
        assert_eq!(coverage["executedProviders"], json!(2));
        assert_eq!(
            coverage["excludedApplicableProviders"],
            json!(["security.secret-scan"])
        );
        assert!(coverage.get("fullAudit").is_none());
    }

    #[test]
    fn checked_nonfiring_conditional_is_not_a_scope_omission() {
        let signed_executed = BTreeSet::from(["security.source".to_owned()]);
        let signed_nonfiring = BTreeSet::from(["reasoning.a11y".to_owned()]);
        let full_universe = BTreeSet::from(["security.source".to_owned()]);
        let full_nonfiring = BTreeSet::from(["reasoning.a11y".to_owned()]);
        let expected_precompile =
            BTreeSet::from(["security.source".to_owned(), "reasoning.a11y".to_owned()]);
        let selection = json!({
            "selectedProviderIds": ["reasoning.a11y", "security.source"],
            "fullScope": false,
            "excludedApplicableProviders": ["security.secret-scan"]
        });
        assert_eq!(
            verify_precompile_provider_selection(
                &selection,
                &expected_precompile,
                &signed_executed,
                &signed_nonfiring,
                &full_universe,
                &full_nonfiring,
            )
            .unwrap(),
            signed_executed.clone()
        );
        let applicable = BTreeSet::from(["security.source".to_owned()]);
        assert!(applicable.difference(&signed_executed).next().is_none());
    }

    #[test]
    fn tampered_outer_provider_lists_cannot_expand_signed_selection_scope() {
        let signed_executed = BTreeSet::from(["security.source".to_owned()]);
        let signed_nonfiring = BTreeSet::from(["reasoning.a11y".to_owned()]);
        let full_universe = BTreeSet::from(["security.source".to_owned()]);
        let full_nonfiring = BTreeSet::from(["reasoning.a11y".to_owned()]);
        let mut selection = json!({
            "selectedProviderIds": ["reasoning.a11y", "security.source"],
            "fullScope": false,
            "excludedApplicableProviders": ["security.secret-scan"]
        });
        // An attacker editing both unsigned copies to claim a full run still
        // cannot add a provider absent from the signed execution or checked
        // nonfiring conditional set.
        selection["selectedProviderIds"] =
            json!(["reasoning.a11y", "security.source", "security.secret-scan"]);
        selection["fullScope"] = json!(true);
        selection["excludedApplicableProviders"] = json!([]);
        let tampered_outer_specs = BTreeSet::from([
            "reasoning.a11y".to_owned(),
            "security.source".to_owned(),
            "security.secret-scan".to_owned(),
        ]);
        assert!(verify_precompile_provider_selection(
            &selection,
            &tampered_outer_specs,
            &signed_executed,
            &signed_nonfiring,
            &full_universe,
            &full_nonfiring,
        )
        .is_err());
    }
}

#[cfg(test)]
mod visual_execution_shape_tests {
    use super::*;
    use crate::execution::ProviderExecution;

    fn visual_result() -> ProviderExecution {
        ProviderExecution {
            provider: VISUAL_PROVIDER_ID.into(),
            skipped: false,
            result: ProviderResult {
                schema_version: 1,
                provider: ProviderId::new(VISUAL_PROVIDER_ID).unwrap(),
                applicable: true,
                required: true,
                status: ProviderStatus::Partial,
                complete: false,
                coverage: None,
                findings: Vec::new(),
                coverage_gaps: Vec::new(),
                degradation: Vec::new(),
                details: BTreeMap::new(),
            },
        }
    }

    #[test]
    fn selected_visual_requires_a_unique_execution_row() {
        assert_eq!(unique_visual_result_index(&[]).unwrap(), None);
        assert_eq!(
            unique_visual_result_index(&[visual_result()]).unwrap(),
            Some(0)
        );
        assert!(unique_visual_result_index(&[visual_result(), visual_result()]).is_err());
    }

    #[test]
    fn unbound_plan_selection_survives_deleted_execution_selection() {
        let execution = ExecutionReport::default();
        let outer = json!({"providers":[VISUAL_PROVIDER_ID]});
        assert!(visual_result_index_for_unbound_plan(&execution, &outer).is_err());

        let outer = json!({"providers":["legacy.other"]});
        assert_eq!(
            visual_result_index_for_unbound_plan(&execution, &outer).unwrap(),
            None
        );
    }
}

#[cfg(test)]
mod runtime_evidence_tests;
