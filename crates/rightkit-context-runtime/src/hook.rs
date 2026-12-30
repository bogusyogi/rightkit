pub use rightkit_context_pipeline::hook::*;
use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Instant,
};

use rightkit_context_protocol::{
    normalize_hook_payload, HookInputEnvelopeV1, RemainingContextCeilingV1, HOOK_MODULE_DEADLINE_MS,
};
use serde_json::{json, Value};

use crate::receipt::{
    new_receipt_id, receipt_marker, write_context_receipt, write_hook_heartbeat, ContextReceipt,
    HookReceipt, HookReceiptState,
};

/// Longest `additionalContext` a hook delivers, in characters.
pub const ADDITIONAL_CONTEXT_CAP_CHARS: usize = 10_000;

/// Configured attention cap for ambient recall (`RIGHTKIT_CONTEXT_HOOK_RECALL_MAX_TOKENS` overrides it).
///
/// Packet reduction is fail-closed below its floor: representations shrink block text but never
/// drop evidence, so a multi-source orientation packet (Cortex memory, Blueprint candidates,
/// provenance) has a minimum viable size in the low thousands of tokens. A smaller cap could only
/// serve a Cortex-only packet and refused with `NoRepresentationFits` once Blueprint delivered.
/// `STARTUP_PACKET_MAX_BYTES` still bounds the injected startup text.
const DEFAULT_RECALL_MAX_TOKENS: u64 = 8_192;
/// The largest recall budget a host payload may request; a larger request is clamped to it.
const MAX_PAYLOAD_RECALL_MAX_TOKENS: u64 = 32_768;
const STARTUP_PACKET_MAX_BYTES: usize = 8 * 1024;
/// Time left for the pull after the hook's own start-up and reply.
const BUDGET_MARGIN_MS: u64 = 200;
/// Wall budget for an explicit `membrane context pull`, which no host timeout bounds.
const PULL_DEADLINE_MS: u64 = 10_000;

/// The caller's declared response budget in tokens: the requested value when positive, else the
/// configured default. The one place both the resident answer and the CLI's final check read it.
pub fn effective_pull_budget(requested: Option<u64>) -> u64 {
    requested
        .filter(|budget| *budget > 0)
        .unwrap_or(DEFAULT_RECALL_MAX_TOKENS)
}

#[derive(Clone, Debug, PartialEq)]
pub struct HookOutcome {
    pub receipt: HookReceipt,
    pub output: Option<Value>,
    pub context_identities: Option<Vec<Value>>,
}

/// The events whose schema takes `additionalContext`.
pub fn emits_context(event: &str) -> bool {
    matches!(event, "SessionStart" | "UserPromptSubmit")
}

/// The host-schema reply carrying `context`, or `None` when the event takes none or there is none.
pub fn host_output(wire: Wire, event: &str, context: &str) -> Option<Value> {
    if !emits_context(event) || context.is_empty() {
        return None;
    }
    match wire {
        Wire::Claude | Wire::Codex => Some(json!({
            "hookSpecificOutput": {
                "hookEventName": event,
                "additionalContext": context,
            }
        })),
    }
}

fn string_field(payload: &Value, names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        payload
            .get(*name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    })
}

pub fn run(wire: Wire, event: &str, mut payload: Value) -> HookOutcome {
    let started = Instant::now();
    let session = string_field(&payload, &["thread_id", "session_id", "sessionId"]);
    if let Some(session) = &session {
        if let Err(error) = write_hook_heartbeat(&crate::cli::state_root(), session, event) {
            crate::lifecycle_log::emit(json!({
                "event": "hook_heartbeat_unwritten",
                "stage": "failed",
                "session": session,
                "error": error.to_string(),
            }));
        }
    }
    let done = |state, reason: &str, output| HookOutcome {
        receipt: receipt(wire, event, state, reason, 0),
        output,
        context_identities: None,
    };
    if !emits_context(event) {
        return done(HookReceiptState::Empty, "event_not_applicable", None);
    }
    if let Some(object) = payload.as_object_mut() {
        object.insert(
            "hook_event_name".to_owned(),
            Value::String(event.to_owned()),
        );
    }
    let input = match normalize_hook_payload(payload) {
        Ok(input) => input,
        Err(_) => return done(HookReceiptState::Refused, "invalid_hook_payload", None),
    };
    let request = match recall_request(wire, &input, event) {
        Ok(request) => request,
        Err(reason) => return done(HookReceiptState::Refused, &reason, None),
    };
    let budget_ms = HOOK_MODULE_DEADLINE_MS
        .saturating_sub(started.elapsed().as_millis() as u64)
        .saturating_sub(BUDGET_MARGIN_MS)
        .max(10);
    match recall(request, budget_ms, None) {
        Ok(outcome) => {
            let context = outcome.context.filter(|context| !context.trim().is_empty());
            match context {
                Some(context) => {
                    let id = new_receipt_id();
                    let marker = receipt_marker(&id);
                    let room = ADDITIONAL_CONTEXT_CAP_CHARS - marker.chars().count() - 1;
                    let full = context;
                    let (capped, shown) = cap_context(full.clone(), room);
                    let context = format!("{capped}\n{marker}");
                    if let Err(error) = write_context_receipt(
                        &crate::cli::state_root(),
                        &ContextReceipt::emitted(
                            &id,
                            session.as_deref().unwrap_or("host-native"),
                            wire.as_str(),
                            event,
                        ),
                    ) {
                        crate::lifecycle_log::emit(json!({
                            "event": "hook_context_receipt_unwritten",
                            "stage": "failed",
                            "receipt_id": id,
                            "error": error.to_string(),
                        }));
                    }
                    let mut receipt = receipt(
                        wire,
                        event,
                        HookReceiptState::Emitted,
                        outcome.reason,
                        context.chars().count(),
                    );
                    receipt.id = id;
                    let identities = delivered_identities(
                        &outcome.identities,
                        &outcome.identity_texts,
                        &full,
                        shown,
                    );
                    HookOutcome {
                        receipt,
                        output: host_output(wire, event, &context),
                        context_identities: Some(identities),
                    }
                }
                None => done(HookReceiptState::Empty, outcome.reason, None),
            }
        }
        Err(RecallFailure::Refused(reason)) => done(HookReceiptState::Refused, &reason, None),
        Err(RecallFailure::Off(reason)) => done(HookReceiptState::Off, &reason, None),
        Err(RecallFailure::Failed(reason)) => done(HookReceiptState::Unknown, &reason, None),
    }
}

pub fn run_hook_payload(args: Value) -> Value {
    let wire = args
        .get("wire")
        .and_then(Value::as_str)
        .and_then(Wire::parse);
    let event = args
        .get("event")
        .and_then(Value::as_str)
        .filter(|event| !event.is_empty());
    let (Some(wire), Some(event)) = (wire, event) else {
        return json!({
            "state": HookReceiptState::Refused.as_str(),
            "reason": "invalid_hook_request",
            "chars": 0,
            "output": null,
        });
    };
    let payload = args.get("payload").cloned().unwrap_or_else(|| json!({}));
    let outcome = run(wire, event, payload);
    let mut answer = json!({
        "state": outcome.receipt.state.as_str(),
        "reason": outcome.receipt.reason,
        "chars": outcome.receipt.chars,
        "id": outcome.receipt.id,
        "output": outcome.output,
    });
    if let Some(identities) = outcome.context_identities {
        answer["contextIdentities"] = Value::Array(identities);
    }
    answer
}

/// Re-project `answer` under `spec` and prove it is the response that was approved: the answer's
/// accounting names this delivery mode, its whole-response tokens and bytes are exactly those of
/// the projected bytes (recounted here under o200k_base/1) and the tokens fit `budget`. Returns
/// the projected bytes, the only text a consumer may be handed. An answer without context
/// (no matches, no memory store yet) carries no selection accounting, so its projection is
/// measured here and bounded by the same declared budget: the exact bytes of the requested mode
/// (the `--json` document with its reason, detail and optional empty receipt; nothing at all in
/// text mode, which is zero tokens and always fits) are counted under o200k_base/1 and refused as
/// `budget_insufficient` when they exceed it. A context without whole-response accounting (a
/// stale resident, a selection that did not run) is refused, never delivered unmeasured.
pub fn verify_pull_projection(
    answer: &Value,
    spec: &PullProjectionSpec,
    budget: u64,
) -> Result<String, String> {
    let projected = project_pull_answer(answer, spec)?;
    let mode = spec.delivery.as_str();
    let Some(context) = context_text(answer).flatten() else {
        // The exact projected cost is known before this early return: an empty projection costs
        // nothing (and needs no tokenizer); any other is counted and bounded like a response that
        // carries context.
        let tokens = if projected.is_empty() {
            0
        } else {
            count_o200k(&projected)?
        };
        if tokens > budget {
            return Err(budget_insufficient_refusal(mode, tokens, budget));
        }
        return Ok(projected);
    };
    let delivered = answer.pointer("/detail/deliveredResponse");
    let accounted = |key: &str| delivered.and_then(|d| d.get(key)).and_then(Value::as_u64);
    let (Some(approved_tokens), Some(approved_bytes)) = (
        accounted("wholeResponseTokens"),
        accounted("wholeResponseBytes"),
    ) else {
        return Err(format!(
            "request_time_selection_refused:projection_stale:the answer carries no whole-response accounting for the {mode} response"
        ));
    };
    let approved_mode = delivered
        .and_then(|d| d.get("mode"))
        .and_then(Value::as_str)
        .unwrap_or("<absent>");
    if approved_mode != mode {
        return Err(format!(
            "request_time_selection_refused:projection_stale:the answer was approved for the {approved_mode} response, not the {mode} response"
        ));
    }
    let tokens = count_o200k(&projected)?;
    let context_tokens = count_o200k(&context)?;
    if tokens != approved_tokens
        || projected.len() as u64 != approved_bytes
        || accounted("contextTokens") != Some(context_tokens)
    {
        return Err(format!(
            "request_time_selection_refused:projection_mismatch:approved {approved_tokens} tokens and {approved_bytes} bytes, the {mode} response is {tokens} tokens and {} bytes",
            projected.len()
        ));
    }
    if tokens > budget {
        return Err(budget_insufficient_refusal(mode, tokens, budget));
    }
    Ok(projected)
}

/// The typed refusal for a complete response that exceeds the declared budget: one wording for
/// every answer, with or without context.
fn budget_insufficient_refusal(mode: &str, tokens: u64, budget: u64) -> String {
    format!(
        "request_time_selection_refused:budget_insufficient:complete {mode} response {tokens} tokens exceeds declared {budget}"
    )
}

pub fn pull_value(args: &Value) -> Result<Value, String> {
    let cwd = args
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty());
    if cwd.is_some_and(|cwd| !crate::outside_path::accepted(cwd)) {
        return Err(crate::outside_path::REFUSED.to_owned());
    }
    let root = cwd
        .map(PathBuf::from)
        .or_else(|| env::current_dir().ok())
        .map(|root| canonical_path(&root))
        .ok_or("cwd is unavailable")?;
    let task = args
        .get("prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
        .unwrap_or("orient current task")
        .to_owned();
    let budget = effective_pull_budget(args.get("budget").and_then(Value::as_u64));
    let spec = PullProjectionSpec::from_args(args)?;
    let request = RecallRequest {
        task,
        root,
        max_tokens: budget as usize,
        client: args
            .get("client")
            .and_then(Value::as_str)
            .unwrap_or("cli")
            .to_owned(),
        session: args
            .get("session")
            .and_then(Value::as_str)
            .unwrap_or("cli")
            .to_owned(),
        ceiling: None,
        startup: false,
        projection: Some(spec.clone()),
    };
    let authorized_scope = crate::pull::federation_sources::authorized_read_scope(&request.root)?;
    if !crate::cli::cortex_db_path()
        .try_exists()
        .map_err(|error| format!("check memory store: {error}"))?
    {
        crate::paths::install_blueprint_state_root();
        if !rightkit_repo_graph::graph_dir::graph_db_path(&request.root)
            .try_exists()
            .map_err(|error| format!("check Blueprint store: {error}"))?
        {
            let answer = json!({
                "context": "",
                "reason": "empty",
                "detail": "no memory store yet",
            });
            verify_pull_projection(&answer, &spec, budget)?;
            return Ok(answer);
        }
    }
    match recall(request, PULL_DEADLINE_MS, authorized_scope) {
        Ok(outcome) => {
            let answer = pull_answer(&outcome);
            verify_pull_projection(&answer, &spec, budget)?;
            Ok(answer)
        }
        Err(RecallFailure::Refused(reason))
        | Err(RecallFailure::Off(reason))
        | Err(RecallFailure::Failed(reason)) => Err(reason),
    }
}

/// `text` cut to at most `limit` characters, ending in a truncation note when it was cut.
/// The capped text and how many bytes of `text` it keeps whole at its start.
fn cap_context(text: String, limit: usize) -> (String, usize) {
    if text.chars().count() <= limit {
        let shown = text.len();
        return (text, shown);
    }
    let marker =
        format!("\n[Membrane context truncated at {ADDITIONAL_CONTEXT_CAP_CHARS} characters]");
    let keep = limit.saturating_sub(marker.chars().count());
    let mut capped: String = text.chars().take(keep).collect();
    let shown = capped.len();
    capped.push_str(&marker);
    (capped, shown)
}

/// The identities whose block text lies whole inside the first `shown` bytes of `full`, in block order.
/// Blocks are joined with a blank line; the first block cut short ends the list.
fn delivered_identities(
    identities: &[Value],
    texts: &[String],
    full: &str,
    shown: usize,
) -> Vec<Value> {
    let mut offset = 0;
    let mut delivered = Vec::new();
    for (identity, text) in identities.iter().zip(texts.iter()) {
        let end = offset + text.len();
        if end > shown || full.get(offset..end) != Some(text.as_str()) {
            break;
        }
        if !text.is_empty() {
            delivered.push(identity.clone());
        }
        offset = end + "\n\n".len();
    }
    delivered
}

struct RecallRequest {
    task: String,
    root: PathBuf,
    max_tokens: usize,
    client: String,
    session: String,
    ceiling: Option<RemainingContextCeilingV1>,
    startup: bool,
    /// An explicit `membrane context pull`, not a hook: it alone selects its representation by
    /// the complete response its consumer receives under this delivery, and may answer recall by
    /// the registry scan. `None` for every hook.
    projection: Option<PullProjectionSpec>,
}

enum RecallFailure {
    /// The request itself was rejected (invalid host observation, identity mismatch).
    Refused(String),
    /// Membrane is not serving this run.
    Off(String),
    /// An internal error.
    Failed(String),
}

fn recall_request(
    wire: Wire,
    input: &HookInputEnvelopeV1,
    event: &str,
) -> Result<RecallRequest, String> {
    let client = input
        .payload
        .get("client")
        .and_then(Value::as_str)
        .or_else(|| input.payload.get("client_id").and_then(Value::as_str))
        .unwrap_or(wire.as_str())
        .to_owned();
    // Host integrations may provide either canonical camelCase or native snake_case envelope
    // fields. Absence stays explicit instead of inventing a context window; a supplied but
    // invalid observation is a refusal, never silently discarded into the configured cap.
    let ceiling_field = input
        .payload
        .get("remainingContextCeiling")
        .or_else(|| input.payload.get("remaining_context_ceiling"));
    let ceiling = match ceiling_field {
        Some(value) if !value.is_null() => {
            let ceiling = serde_json::from_value::<RemainingContextCeilingV1>(value.clone())
                .map_err(|error| format!("host_observation_invalid: {error}"))?;
            ceiling
                .validate()
                .map_err(|error| format!("host_observation_invalid: {error}"))?;
            Some(ceiling)
        }
        _ => None,
    };
    let max_tokens = crate::paths::host_env("HOOK_RECALL_MAX_TOKENS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .or_else(|| {
            input
                .payload
                .get("max_tokens")
                .and_then(Value::as_u64)
                .map(|requested| requested.min(MAX_PAYLOAD_RECALL_MAX_TOKENS))
        })
        .unwrap_or(DEFAULT_RECALL_MAX_TOKENS) as usize;
    let startup = event == "SessionStart";
    let prompt = input
        .payload
        .get("prompt")
        .or_else(|| input.payload.get("user_prompt"))
        .or_else(|| input.payload.get("task"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let task = match prompt {
        Some(prompt) => prompt,
        None if startup => "startup orientation for current repository".to_owned(),
        None => "orient current task".to_owned(),
    };
    Ok(RecallRequest {
        task,
        root: project_root(input)?,
        max_tokens,
        client,
        session: input
            .session_id
            .clone()
            .unwrap_or_else(|| "host-native".to_owned()),
        ceiling,
        startup,
        projection: None,
    })
}

fn recall(
    request: RecallRequest,
    budget_ms: u64,
    authorized_scope: Option<Value>,
) -> Result<RecallOutcome, RecallFailure> {
    let response = crate::pull::federation::hook_mode_federate_authorized(
        &request.task,
        &request.root,
        request.max_tokens,
        crate::pull::federation::HookCaller {
            client: &request.client,
            session: &request.session,
        },
        crate::pull::federation::HookBudget {
            deadline_ms: budget_ms,
            ceiling: request.ceiling,
        },
        authorized_scope,
        request.projection.clone(),
    )
    .map_err(|error| {
        if error.starts_with(crate::authorization::PULL_REFUSAL_PREFIX) {
            return RecallFailure::Refused(error.chars().take(1_000).collect());
        }
        let error = error.chars().take(200).collect::<String>();
        if error.starts_with("request_time_selection_refused") {
            RecallFailure::Refused(error)
        } else if error.contains("schema") && error.contains("mismatch") {
            RecallFailure::Off("schema".to_owned())
        } else {
            RecallFailure::Failed(error)
        }
    })?;
    let outcome = match (
        request.projection.as_ref(),
        response.as_object(),
        response.get("packet"),
        response.get("deliveredResponse"),
    ) {
        (Some(_), Some(base), Some(packet), Some(delivered)) => {
            projected_pull_outcome(base, packet, delivered)
        }
        _ => outcome_from_response(&response),
    };
    Ok(if request.startup {
        startup_outcome(&request.root, outcome, &response)
    } else {
        outcome
    })
}

/// Whether a provider with one of `names` reported, matched by exact name.
fn has_provider(pairs: &[(String, String)], names: &[&str]) -> bool {
    pairs
        .iter()
        .any(|(provider, _)| names.contains(&provider.as_str()))
}

/// `available` for the provider itself, `observed` when only a related name or status mentions it.
fn provider_state(pairs: &[(String, String)], name: &str) -> &'static str {
    if has_provider(pairs, &[name]) {
        "available"
    } else if pairs
        .iter()
        .any(|(provider, status)| provider.contains(name) || status.contains(name))
    {
        "observed"
    } else {
        "unavailable"
    }
}

/// Convert one ordinary planner packet into the bounded startup orientation surface. The
/// planner remains the sole source of candidates, freshness, provider accounting, omissions, and
/// Adapt output; this only selects a compact host representation and never reads or builds a
/// graph.
fn startup_outcome(root: &Path, mut outcome: RecallOutcome, response: &Value) -> RecallOutcome {
    let generation = response
        .pointer("/freshness/revision")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let stale = response
        .pointer("/freshness/stale")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let indexed_at = response
        .pointer("/freshness/indexedAt")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let provider_pairs: Vec<(String, String)> = response
        .get("providerDiagnostics")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let name = item
                        .get("provider")
                        .and_then(Value::as_str)
                        .or_else(|| item.get("name").and_then(Value::as_str))?;
                    let status = item
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("observed");
                    Some((name.to_owned(), status.to_owned()))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let providers = provider_pairs
        .iter()
        .map(|(name, status)| format!("{name}={status}"))
        .collect::<Vec<_>>()
        .join(", ");
    let providers = if providers.is_empty() {
        "unavailable".to_owned()
    } else {
        providers
    };
    let cortex = provider_state(&provider_pairs, "cortex");
    let ledger = if has_provider(&provider_pairs, &["ledger", "rules", "documents"]) {
        "available"
    } else {
        "unavailable"
    };
    let adapt = response
        .get("adaptDelivery")
        .map_or("unavailable", |_| "observed");
    let omissions = response
        .get("omissions")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.get("id")
                        .and_then(Value::as_str)
                        .or_else(|| item.get("detailId").and_then(Value::as_str))
                })
                .take(12)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "none".to_owned());
    let blocks = outcome.context.take().unwrap_or_default();
    let evidence_count = response
        .pointer("/packet/blocks")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let freshness = if stale {
        "stale (admitted with age recorded)"
    } else {
        "current"
    };
    let text = format!(
        "Membrane startup orientation\nrepository: {}\nBlueprint: generation={} freshness={} indexed={}\nCortex: {}\nLedger: {}\nAdapt/taste: {}\nproviders: {}\nevidence blocks: {}\nomissions: {}\n{}",
        root.display(),
        generation,
        freshness,
        indexed_at,
        cortex,
        ledger,
        adapt,
        providers,
        evidence_count,
        omissions,
        blocks
    );
    let bounded = if text.len() > STARTUP_PACKET_MAX_BYTES {
        let marker = format!(
            "\n[Membrane startup packet truncated at {} bytes]",
            STARTUP_PACKET_MAX_BYTES
        );
        let mut end = STARTUP_PACKET_MAX_BYTES.saturating_sub(marker.len());
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}{}", &text[..end], marker)
    } else {
        text
    };
    let has_content = !bounded.trim().is_empty();
    outcome.context = has_content.then_some(bounded.clone());
    outcome.reason = if has_content {
        "startup_orientation_emitted"
    } else {
        "membrane_no_matches"
    };
    outcome.detail["startup"] = json!({
        "repository": root,
        "blueprint": {"generation": generation, "stale": stale, "indexedAt": indexed_at},
        "providers": providers,
        "cortex": cortex,
        "ledger": ledger,
        "adapt": adapt,
        "omissions": omissions,
        "byteBudget": STARTUP_PACKET_MAX_BYTES,
        "bytes": bounded.len(),
    });
    outcome
}

fn project_root(input: &HookInputEnvelopeV1) -> Result<PathBuf, String> {
    let named = input
        .payload
        .get("cwd")
        .and_then(Value::as_str)
        .or_else(|| {
            input
                .payload
                .get("working_directory")
                .and_then(Value::as_str)
        });
    if named.is_some_and(|named| !crate::outside_path::accepted(named)) {
        return Err(crate::outside_path::REFUSED.to_owned());
    }
    let requested = named
        .map(PathBuf::from)
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    Ok(canonical_path(&requested))
}

fn canonical_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_whose_text_sits_inside_a_rendered_block_is_not_reported() {
        let identities = vec![json!("a"), json!("b")];
        let texts = vec!["alpha beta".to_string(), "beta".to_string()];
        let full = "alpha beta\n\nbeta";
        assert_eq!(
            delivered_identities(&identities, &texts, full, "alpha beta".len()),
            vec![json!("a")]
        );
    }

    #[test]
    fn an_empty_block_is_never_reported_as_delivered() {
        let identities = vec![json!("e"), json!("x")];
        let texts = vec![String::new(), "x".to_string()];
        assert_eq!(
            delivered_identities(&identities, &texts, "\n\nx", 3),
            vec![json!("x")]
        );
    }

    #[test]
    fn a_provider_is_classified_by_its_exact_name() {
        let pairs = vec![("mycortex".to_owned(), "ok".to_owned())];
        assert_eq!(provider_state(&pairs, "cortex"), "observed");
        let pairs = vec![("cortex".to_owned(), "ok".to_owned())];
        assert_eq!(provider_state(&pairs, "cortex"), "available");
        assert!(has_provider(&pairs, &["ledger", "cortex"]));
    }
}
