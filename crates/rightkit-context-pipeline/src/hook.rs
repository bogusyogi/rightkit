//! Hook runtime (C6) and the context pull it shares with `membrane context pull`.
//!
//! A hook always succeeds from the host's point of view: SessionStart and UserPromptSubmit
//! answer with `additionalContext` (at most 10,000 characters, final marker line included) in
//! the harness's schema, every other event answers with nothing, and an internal error is a
//! receipt state, never a failure. Every run leaves a per-session heartbeat; a run that returns
//! context is `emitted`, and records a durable receipt that `membrane receipts confirm` later
//! flips to `delivered` when the marker shows in the host's transcript. `run` is the one implementation: `membrane hook`
//! calls it in-process, and the resident calls it for op `hook` with its warm stores.

use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Instant,
};

use rightkit_context_protocol::{
    normalize_hook_payload, HookInputEnvelopeV1, RemainingContextCeilingV1, HOOK_MODULE_DEADLINE_MS,
};
use serde_json::{json, Value};

use crate::receipt::HookReceipt;

use crate::receipt::HookReceiptState;

/// Schema of the one JSON document `membrane context pull --json` prints.
pub const PULL_DOCUMENT_SCHEMA: &str = "membrane.context.pull.v1";
/// The session a `context pull --wire coderight` receipt is filed under.
pub const PULL_RECEIPT_SESSION: &str = "coderight";

/// How an explicit pull hands its answer to its consumer. Anything not named `text` is the
/// strict JSON document: a missing or unknown mode never selects the smaller representation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PullDelivery {
    /// `membrane context pull`: the context and a newline, or nothing when there is none.
    Text,
    /// `membrane context pull --json`: the whole `membrane.context.pull.v1` document.
    #[default]
    Json,
}

impl PullDelivery {
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("text") => Self::Text,
            _ => Self::Json,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Json => "json",
        }
    }
}

/// What an explicit pull's consumer receives, fixed before selection: the delivery mode and, for
/// `--wire` with `--request-id`, the validated receipt id the JSON document carries. Selection,
/// the resident answer and the CLI all project the same answer through this one value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PullProjectionSpec {
    pub delivery: PullDelivery,
    pub receipt_id: Option<String>,
}

impl PullProjectionSpec {
    /// Read `{delivery?, receiptId?}` from a resident `pull` request. A missing or unknown
    /// delivery is the strict JSON projection; a malformed receipt id is a refusal.
    pub fn from_args(args: &Value) -> Result<Self, String> {
        let receipt_id = match args.get("receiptId") {
            None | Some(Value::Null) => None,
            Some(Value::String(id)) if crate::receipt::valid_receipt_id(id) => Some(id.clone()),
            Some(_) => return Err("pull request carries an invalid receiptId".to_owned()),
        };
        Ok(Self {
            delivery: PullDelivery::parse(args.get("delivery").and_then(Value::as_str)),
            receipt_id,
        })
    }
}

/// Which harness a hook answers. Both accept the same two keys for the events that carry
/// context, and both reject unknown keys, so nothing else is ever emitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wire {
    Claude,
    Codex,
}

impl Wire {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }
}

pub fn receipt(
    wire: Wire,
    event: &str,
    state: HookReceiptState,
    reason: &str,
    chars: usize,
) -> HookReceipt {
    HookReceipt {
        state,
        reason: reason.to_owned(),
        event: event.to_owned(),
        wire: wire.as_str().to_owned(),
        chars,
        id: String::new(),
    }
}

/// The context text in a pull answer: `Some(Some(text))` when it carries context,
/// `Some(None)` when it says there is none, `None` when the answer is not a pull answer (the
/// caller then runs the pull itself). Reads both this crate's own `{context}` shape and a
/// planner packet `{packet: {blocks}}`.
pub fn context_text(data: &Value) -> Option<Option<String>> {
    let text = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
    if let Some(context) = data.get("context") {
        return Some(text(context.as_str().map(str::to_owned)));
    }
    data.get("packet").map(|packet| text(packet_text(packet)))
}

pub fn pull_answer(outcome: &RecallOutcome) -> Value {
    let mut answer = json!({
        "context": outcome.context,
        "reason": outcome.reason,
        "detail": outcome.detail,
    });
    if outcome.context.is_some() {
        answer["contextIdentities"] = Value::Array(outcome.identities.clone());
    }
    answer
}

fn block_texts(packet: &Value) -> Vec<String> {
    packet
        .get("blocks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| block.get("text").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

pub fn context_identities(packet: &Value) -> Vec<Value> {
    packet
        .get("blocks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| {
            block.get("text").and_then(Value::as_str)?;
            let kind = block.get("sourceKind").and_then(Value::as_str);
            let scope = match kind {
                Some("memory") => block.get("sourceRef").cloned().unwrap_or(Value::Null),
                _ => Value::Null,
            };
            Some(json!({
                "id": block.get("id").cloned().unwrap_or(Value::Null),
                "kind": kind,
                "scope": scope,
            }))
        })
        .collect()
}

pub fn project_pull_answer(answer: &Value, spec: &PullProjectionSpec) -> Result<String, String> {
    let context = context_text(answer).flatten();
    match spec.delivery {
        PullDelivery::Text => Ok(context
            .map(|context| format!("{context}\n"))
            .unwrap_or_default()),
        PullDelivery::Json => {
            let receipt = spec
                .receipt_id
                .as_deref()
                .map(|id| pull_receipt_projection(id, context.is_some()));
            let mut fields = match answer {
                Value::Object(fields) => fields.clone(),
                _ => serde_json::Map::new(),
            };
            if let Some(Value::Object(detail)) = fields.get_mut("detail") {
                detail.retain(|key, value| {
                    !value.is_null()
                        || !matches!(
                            key.as_str(),
                            "packetId" | "freshness" | "sufficiency" | "insufficientConfidence"
                        )
                });
                if let Some(Value::Array(omissions)) = detail.get_mut("omissions") {
                    for item in omissions.iter_mut().filter_map(Value::as_object_mut) {
                        item.retain(|key, value| key != "layer" || !value.is_null());
                    }
                }
            }
            let identities = fields.remove("contextIdentities");
            if context.is_some() {
                match identities {
                    Some(identities @ Value::Array(_)) => {
                        fields.insert("contextIdentities".into(), identities);
                    }
                    _ => match answer.get("packet") {
                        Some(packet) if answer.get("context").is_none() => {
                            fields.insert(
                                "contextIdentities".into(),
                                Value::Array(context_identities(packet)),
                            );
                        }
                        _ => {
                            return Err({
 static TEXT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| ["request_time_selection_refused:projection_stale:the answer carries no contextIdentities for the delivered context; restart ", crate::paths::HOST_NAME, " so the resident matches this command"].concat());
 TEXT.as_str()
 }
                            .to_owned());
                        }
                    },
                }
            }
            fields.insert("context".into(), context.map_or(Value::Null, Value::String));
            if let Some(receipt) = receipt {
                fields.insert("receipt".into(), receipt);
            }
            if let Some(inner) = fields.remove("schema") {
                if inner != Value::String(PULL_DOCUMENT_SCHEMA.to_owned()) {
                    fields.insert("payload_schema".into(), inner);
                }
            }
            let mut document = serde_json::Map::new();
            document.insert(
                "schema".into(),
                Value::String(PULL_DOCUMENT_SCHEMA.to_owned()),
            );
            document.extend(fields);
            serde_json::to_string(&Value::Object(document))
                .map(|encoded| format!("{encoded}\n"))
                .map_err(|error| format!("encode answer: {error}"))
        }
    }
}

/// The receipt a `--wire --request-id` pull reports: `emitted` when there was context to
/// deliver, `empty` when there was none.
pub fn pull_receipt_projection(id: &str, emitted: bool) -> Value {
    let state = if emitted {
        HookReceiptState::Emitted
    } else {
        HookReceiptState::Empty
    };
    json!({"id": id, "session": PULL_RECEIPT_SESSION, "state": state.as_str()})
}

fn selection_omissions(base: &serde_json::Map<String, Value>, packet: &Value) -> Vec<Value> {
    let delivered: std::collections::BTreeSet<&str> = packet
        .get("blocks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| block.get("id").and_then(Value::as_str))
        .collect();
    let mut named = std::collections::BTreeSet::new();
    let mut entries = Vec::new();
    for receipt in base
        .get("receipts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(id) = receipt.get("id").and_then(Value::as_str) else {
            continue;
        };
        if delivered.contains(id) || !named.insert(id.to_owned()) {
            continue;
        }
        let reason = if receipt.get("decision").and_then(Value::as_str) == Some("admitted") {
            "response_budget"
        } else {
            receipt
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("not_selected")
        };
        let mut entry = json!({
            "id": id,
            "reason": reason,
            "stage": "selection",
            "contentSha256": receipt.get("contentSha256"),
        });
        if let Some(fetch) = id
            .strip_prefix("memory:")
            .and_then(|rest| rest.split_once(':'))
            .map(|(_, fetch)| fetch)
        {
            entry["fetchId"] = json!(fetch);
        }
        entries.push(entry);
    }
    entries
}

pub fn left_out(base: &serde_json::Map<String, Value>, packet: &Value) -> Value {
    merged_omissions(
        packet,
        &json!({"selectionOmissions": selection_omissions(base, packet)}),
    )
}

pub fn project_pull_view(
    base: &serde_json::Map<String, Value>,
    packet: &Value,
    delivered: &Value,
    spec: &PullProjectionSpec,
) -> Result<String, String> {
    let outcome = projected_pull_outcome(base, packet, delivered);
    project_pull_answer(&pull_answer(&outcome), spec)
}

/// The refusal for an exact count that cannot be made: never a heuristic count.
pub const TOKENIZER_UNAVAILABLE_REASON: &str =
    "request_time_selection_refused:budget_insufficient:tokenizer unavailable";

/// Exact o200k_base/1 token count, or the typed refusal.
pub fn count_o200k(text: &str) -> Result<u64, String> {
    rightkit_memory_core::ContextTokenAccounting::count_exact(text)
        .map(|tokens| tokens as u64)
        .map_err(|_| TOKENIZER_UNAVAILABLE_REASON.to_owned())
}

pub fn projected_pull_outcome(
    base: &serde_json::Map<String, Value>,
    packet: &Value,
    delivered: &Value,
) -> RecallOutcome {
    let mut view = serde_json::Map::new();
    for key in [
        "correctiveRetrieval",
        "insufficientConfidence",
        "freshness",
        "budgetPolicy",
        "cortexRecall",
        "omissionsUnnamed",
        "recovery",
    ] {
        if let Some(value) = base.get(key) {
            view.insert(key.to_owned(), value.clone());
        }
    }
    view.insert(
        "selectionOmissions".to_owned(),
        Value::Array(selection_omissions(base, packet)),
    );
    view.insert("packet".to_owned(), packet.clone());
    view.insert("deliveredResponse".to_owned(), delivered.clone());
    outcome_from_response(&Value::Object(view))
}

pub struct RecallOutcome {
    pub context: Option<String>,
    pub identities: Vec<Value>,
    pub identity_texts: Vec<String>,
    pub reason: &'static str,
    pub detail: Value,
}

fn packet_text(packet: &Value) -> Option<String> {
    let blocks = packet
        .get("blocks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>();
    if !blocks.is_empty() {
        return Some(blocks.join("\n\n"));
    }
    packet
        .get("content")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|value| !value.is_empty())
}

fn merged_omissions(packet: &Value, response: &Value) -> Value {
    let mut omissions: Vec<Value> = packet
        .get("omissions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let known: std::collections::BTreeSet<String> = omissions
        .iter()
        .filter_map(|entry| entry.get("id").and_then(Value::as_str).map(str::to_owned))
        .collect();
    omissions.extend(
        response
            .get("selectionOmissions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|entry| {
                entry
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| !known.contains(id))
            })
            .cloned(),
    );
    Value::Array(omissions)
}

pub fn outcome_from_response(response: &Value) -> RecallOutcome {
    let packet = response.get("packet").unwrap_or(&Value::Null);
    let context = packet_text(packet).filter(|text| !text.trim().is_empty());
    let sufficiency = response
        .pointer("/correctiveRetrieval/sufficiency")
        .cloned()
        .unwrap_or(Value::Null);
    let sufficient = context.is_some()
        && sufficiency.get("state").and_then(Value::as_str) == Some("sufficient")
        && response.get("insufficientConfidence").is_none();
    let reason = if context.is_none() {
        "membrane_no_matches"
    } else if sufficient {
        "memory_recalled"
    } else {
        "membrane_retrieval_insufficient"
    };
    let identities = if context.is_some() {
        context_identities(packet)
    } else {
        Vec::new()
    };
    let identity_texts = if context.is_some() {
        block_texts(packet)
    } else {
        Vec::new()
    };
    let unnamed = response.get("omissionsUnnamed");
    let omissions = match unnamed {
        Some(_) => Value::Array(Vec::new()),
        None => merged_omissions(packet, response),
    };
    let mut recoverable = false;
    let sources = packet
        .get("blocks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|block| {
            let mut source = json!({
                "id": block.get("id"),
                "sourceRef": block.get("sourceRef"),
                "sourceHash": block.get("sourceHash"),
                "trustClass": block.get("trustClass"),
                "instructionPolicy": block.get("instructionPolicy"),
            });
            if let Some(handle) = block
                .get("resolver")
                .and_then(Value::as_str)
                .filter(|resolver| resolver.starts_with("mr://anchor/"))
            {
                source["recoveryHandle"] = json!(handle);
                recoverable = true;
            }
            source
        })
        .collect::<Vec<_>>();
    let mut detail = json!({
        "packetId": packet.get("id"),
        "freshness": packet.get("freshness").or_else(|| response.get("freshness")),
        "sufficiency": sufficiency,
        "omissions": omissions,
        "insufficientConfidence": response.get("insufficientConfidence"),
        "budgetPolicy": response.get("budgetPolicy"),
        "deliveredResponse": response.get("deliveredResponse"),
        "cortexRecall": response.get("cortexRecall"),
        "sources": sources,
    });
    if let Some(unnamed) = unnamed {
        detail["omissionsUnnamed"] = unnamed.clone();
    }
    if let Some(recovery) = response.get("recovery").filter(|_| recoverable) {
        detail["recovery"] = recovery.clone();
    }
    RecallOutcome {
        context,
        identities,
        identity_texts,
        reason,
        detail,
    }
}
