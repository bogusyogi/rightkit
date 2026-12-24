//! The owner's reads and dismiss/snooze of the Inbox from a client's JSON params.
use rightkit_agent_task_contract::human_request::{
    ActionBinding, DeliveryChannel, DeliveryPolicy, HumanResponse, RequestKind, ResponseField,
    Sensitivity, VersionedInputSchema, HUMAN_RESPONSE_SCHEMA_VERSION,
};
use rightkit_agent_task_contract::PersonScope;
use serde_json::{json, Value};

use crate::act_plan::{id_param, opt_i64, ActRefusal};
use crate::host::HostSink;
use crate::inbox::{
    alert_safe_id, dismiss as dismiss_item, find_item, is_list_state, list_view, mark_handled,
    plain_id, raise_with as raise_item_with, record_delivery as record_item_delivery,
    snooze as snooze_item, state_at, state_word, view, AttentionReceipt, HumanError, HumanPolicy,
    HumanRequestContext, HumanRequestPorts, HumanRequestProposal, HumanWake, Inbox, InboxItem,
    InboxStore, NewInboxItem, RaiseOptions, RaiseOutcome, SubmitOutcome, Transition,
};

pub const LIST: &str = "inbox.list";
pub const GET: &str = "inbox.get";
pub const DISMISS: &str = "inbox.dismiss";
pub const SNOOZE: &str = "inbox.snooze";
pub const ACT: &str = "inbox.act";
pub const NEEDS_LIST: &str = "needs.list";
pub const NEEDS_GET: &str = "needs.get";
pub const NEEDS_RESPOND: &str = "needs.respond";
pub const NEEDS_CANCEL: &str = "needs.cancel";
pub const NEEDS_WAKES: &str = "needs.wakes";
pub const NEEDS_ACKNOWLEDGE: &str = "needs.acknowledge";
pub const APPROVAL_LIST: &str = "approval.list";
pub const APPROVAL_ANSWER: &str = "approval.answer";
pub const APPROVAL_REVOKE: &str = "approval.revoke";
pub const APPROVAL_CHECK: &str = "approval.check";

/// Whether a method changes stored state.
pub fn changes_things(method: &str) -> bool {
    matches!(
        method,
        DISMISS
            | SNOOZE
            | NEEDS_RESPOND
            | NEEDS_CANCEL
            | NEEDS_WAKES
            | NEEDS_ACKNOWLEDGE
            | APPROVAL_ANSWER
            | APPROVAL_REVOKE
    )
}

/// Whether a method is for the owner's own client only.
pub fn owner_ui_only(method: &str) -> bool {
    matches!(
        method,
        NEEDS_LIST
            | NEEDS_GET
            | NEEDS_RESPOND
            | NEEDS_CANCEL
            | APPROVAL_LIST
            | APPROVAL_ANSWER
            | APPROVAL_REVOKE
    )
}

pub const DEFAULT_LIMIT: usize = 50;
pub const MAX_LIMIT: usize = 200;
pub const MAX_SNOOZE_SECS: i64 = 366 * 24 * 3600;

#[derive(Debug)]
pub enum ApiError {
    Refused(ActRefusal),
    Storage(String),
}

impl From<ActRefusal> for ApiError {
    fn from(refusal: ActRefusal) -> ApiError {
        ApiError::Refused(refusal)
    }
}

fn bad_input(message: &str) -> ApiError {
    ApiError::Refused(ActRefusal {
        code: String::new(),
        message: message.to_string(),
        bad_input: true,
    })
}

fn refused(code: &str, message: &str) -> ApiError {
    ApiError::Refused(ActRefusal {
        code: code.to_string(),
        message: message.to_string(),
        bad_input: false,
    })
}

fn not_found() -> ApiError {
    refused("not_found", "no inbox item has that id")
}

pub fn load<S: InboxStore>(store: &S, id: &str) -> Result<InboxItem, ApiError> {
    find_item(store, id)
        .map_err(ApiError::Storage)?
        .ok_or_else(not_found)
}

/// `summary` shapes each listed item.
pub fn list<S: InboxStore>(
    store: &S,
    params: &Value,
    now: i64,
    summary: impl Fn(&InboxItem, i64) -> Value,
) -> Result<Value, ApiError> {
    let which = params
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("active");
    if !is_list_state(which) {
        return Err(bad_input("param `state` is not a known state"));
    }
    let limit = opt_i64(params, "limit")?
        .map_or(DEFAULT_LIMIT, |n| usize::try_from(n).unwrap_or(0))
        .clamp(1, MAX_LIMIT);
    let items = store
        .update(|items| items.clone())
        .map_err(ApiError::Storage)?;
    let (items, truncated) = list_view(items, which, limit, now);
    Ok(json!({
        "items": items.iter().map(|i| summary(i, now)).collect::<Vec<_>>(),
        "count": items.len(),
        "truncated": truncated,
    }))
}

pub fn get<S: InboxStore>(store: &S, params: &Value, now: i64) -> Result<Value, ApiError> {
    let id = id_param(params, "id")?;
    let item = load(store, &id)?;
    let state = state_word(state_at(&item, now));
    let item = serde_json::to_value(&item).map_err(|e| bad_input(&e.to_string()))?;
    Ok(json!({ "item": item, "state": state }))
}

/// What a change did: the reply, and the id when something changed.
#[derive(Debug)]
pub struct Changed {
    pub reply: Value,
    pub id: Option<String>,
}

pub fn dismiss<S: InboxStore>(store: &S, params: &Value, now: i64) -> Result<Changed, ApiError> {
    let id = id_param(params, "id")?;
    let transition = store
        .update(|items| dismiss_item(items, &id, now))
        .map_err(ApiError::Storage)?;
    match transition {
        Transition::NotFound => Err(not_found()),
        Transition::Applied => Ok(Changed {
            reply: json!({ "id": id, "state": "dismissed", "changed": true }),
            id: Some(id),
        }),
        Transition::NoChange => {
            let state = state_word(state_at(&load(store, &id)?, now));
            Ok(Changed {
                reply: json!({ "id": id, "state": state, "changed": false }),
                id: None,
            })
        }
    }
}

/// The reply, and the id and end time of the snooze.
pub fn snooze<S: InboxStore>(
    store: &S,
    params: &Value,
    now: i64,
) -> Result<(Value, String, i64), ApiError> {
    let id = id_param(params, "id")?;
    let until = match (opt_i64(params, "until")?, opt_i64(params, "forSeconds")?) {
        (Some(until), None) => until,
        (None, Some(secs)) => now.saturating_add(secs),
        _ => return Err(bad_input("give exactly one of `until` and `forSeconds`")),
    };
    if until <= now || until > now.saturating_add(MAX_SNOOZE_SECS) {
        return Err(bad_input("the snooze must end after now and within a year"));
    }
    let transition = store
        .update(|items| snooze_item(items, &id, until, now))
        .map_err(ApiError::Storage)?;
    match transition {
        Transition::NotFound => Err(not_found()),
        Transition::NoChange => Err(refused(
            "not_snoozable",
            "that item is already dismissed, handled or expired",
        )),
        Transition::Applied => Ok((
            json!({ "id": id, "state": "snoozed", "snoozeUntil": until }),
            id,
            until,
        )),
    }
}

// ---- findings, deliveries and finished tasks ----------------------------------------------------------------

/// The summary of an item, with its view, receipt and merge key when `receipts` is on.
pub fn summary_with_receipts(item: &InboxItem, now: i64, receipts: bool) -> Value {
    let mut value = crate::inbox::summary(item, now);
    if receipts {
        value["view"] = json!(view(item));
        value["receipt"] = json!(item.receipt);
        value["mergeKey"] = json!(item.merge_key);
    }
    value
}

/// The receipt a finding is raised with.
pub fn finding_options(new: &NewInboxItem) -> RaiseOptions {
    RaiseOptions {
        receipt: Some(AttentionReceipt {
            condition: new.rule.clone(),
            evidence_read: new.evidence_ids.clone(),
            missing: new.missing_information.clone(),
            ..AttentionReceipt::default()
        }),
        ..RaiseOptions::default()
    }
}

/// Raises `new` under an alert-safe id.
pub fn raise_with<S: InboxStore>(
    store: &S,
    mut new: NewInboxItem,
    options: RaiseOptions,
    now: i64,
) -> Result<RaiseOutcome, String> {
    new.id = alert_safe_id(&new.id);
    store.update(|items| raise_item_with(items, new, options, now))?
}

/// Records that the alert of `item_id` reached `device_id`; a store failure is logged.
pub fn record_delivery<S: InboxStore>(
    store: &S,
    item_id: &str,
    device_id: &str,
    now: i64,
    sink: &dyn HostSink,
) {
    if let Err(error) = store.update(|items| record_item_delivery(items, item_id, device_id, now)) {
        sink.warn("inbox.store_failed", json!({ "message": error }));
    }
}

/// The task an item's action started has succeeded: the item is handled.
pub fn task_succeeded<S: InboxStore>(
    store: &S,
    item_id: &str,
    action_id: &str,
    task_id: &str,
    now: i64,
    sink: &dyn HostSink,
) {
    if !plain_id(item_id) || !plain_id(action_id) {
        return;
    }
    match store.update(|items| mark_handled(items, item_id, now)) {
        Ok(Transition::Applied) => {
            let fields = json!({ "id": item_id, "action": action_id, "taskId": task_id });
            sink.emit("inbox.handled", fields.clone());
            sink.info("inbox.handled", fields);
        }
        Ok(Transition::NotFound | Transition::NoChange) => {}
        Err(error) => {
            sink.warn("inbox.store_failed", json!({ "message": error }));
        }
    }
}

/// [`raise_with`], with the finding's receipt when `receipts` is on.
pub fn raise_receipted<S: InboxStore>(
    store: &S,
    new: NewInboxItem,
    receipts: bool,
    now: i64,
) -> Result<RaiseOutcome, String> {
    let options = if receipts {
        finding_options(&new)
    } else {
        RaiseOptions::default()
    };
    raise_with(store, new, options, now)
}

// ---- the owner's methods ------------------------------------------------------------------------------------

/// [`LIST`] and [`GET`]; any other method is refused as `unknown_method`.
pub fn read<S: InboxStore>(
    store: &S,
    method: &str,
    params: &Value,
    now: i64,
    receipts: bool,
) -> Result<Value, ApiError> {
    match method {
        LIST => list(store, params, now, |item, now| {
            summary_with_receipts(item, now, receipts)
        }),
        GET => get(store, params, now),
        other => Err(refused(
            "unknown_method",
            &format!("not a read method: {other}"),
        )),
    }
}

/// The reads and changes of items: [`LIST`], [`GET`], [`DISMISS`] and [`SNOOZE`]. `None` for any other
/// method. A change is told to `sink` as `inbox.dismissed` or `inbox.snoozed`, and only when it changed
/// something.
pub fn item_call<S: InboxStore>(
    store: &S,
    method: &str,
    params: &Value,
    now: i64,
    receipts: bool,
    sink: &dyn HostSink,
) -> Option<Result<Value, ApiError>> {
    Some(match method {
        LIST | GET => read(store, method, params, now, receipts),
        DISMISS => dismiss(store, params, now).map(|changed| {
            if let Some(id) = changed.id {
                tell(sink, "inbox.dismissed", json!({ "id": id }));
            }
            changed.reply
        }),
        SNOOZE => snooze(store, params, now).map(|(reply, id, until)| {
            tell(sink, "inbox.snoozed", json!({ "id": id, "until": until }));
            reply
        }),
        _ => return None,
    })
}

fn tell(sink: &dyn HostSink, event: &str, fields: Value) {
    sink.emit(event, fields.clone());
    sink.info(event, fields);
}

/// A refusal as the job error a host answers with.
#[cfg(feature = "host")]
pub fn job_refusal(refusal: ActRefusal) -> rightkit_job_queue::JobError {
    if refusal.bad_input {
        rightkit_job_queue::JobError::bad_input(refusal.message)
    } else {
        rightkit_job_queue::JobError::new(refusal.code, refusal.message)
    }
}

/// [`ApiError`] as the job error a host answers with. A store failure is told to `sink` and answered as
/// `inbox_unavailable`: the host's `unavailable` words, then the store's own, which name a damaged file
/// and where it is, so the owner can repair it.
#[cfg(feature = "host")]
pub fn job_error(
    error: ApiError,
    unavailable: &str,
    sink: &dyn HostSink,
) -> rightkit_job_queue::JobError {
    match error {
        ApiError::Refused(refusal) => job_refusal(refusal),
        ApiError::Storage(message) => {
            sink.warn("inbox.store_failed", json!({ "message": message }));
            rightkit_job_queue::JobError::new(
                "inbox_unavailable",
                format!("{unavailable}: {message}"),
            )
        }
    }
}

// ---- human requests -----------------------------------------------------------------------------------------

/// What the host fixes for its human requests.
#[derive(Debug, Clone)]
pub struct NeedsConfig {
    pub tenant: &'static str,
    pub responder: &'static str,
    pub request_prefix: &'static str,
    pub default_ttl_ms: u64,
    pub subject: PersonScope,
    pub device_id: Option<String>,
}

fn needs_error(error: HumanError) -> ApiError {
    match error {
        HumanError::NotFound => refused("not_found", "no request has that id"),
        HumanError::Refused => refused("refused", "refused"),
        HumanError::StaleRevision => refused("stale_revision", &error.to_string()),
        HumanError::NotWaiting => refused("not_waiting", &error.to_string()),
        HumanError::Expired => refused("expired", &error.to_string()),
        HumanError::StepUpRequired => refused("step_up_required", &error.to_string()),
        HumanError::SessionInvalid => refused("session_invalid", &error.to_string()),
        HumanError::Conflict => refused("conflict", &error.to_string()),
        HumanError::Request(inner) => bad_input(&inner.to_string()),
        HumanError::Store(message) => ApiError::Storage(message),
        other => refused("needs_refused", &other.to_string()),
    }
}

fn entropy() -> Result<[u8; 32], ApiError> {
    let mut bytes = [0u8; 32];
    rightkit_crypto::random_fill(&mut bytes).map_err(|_| {
        refused(
            "entropy_unavailable",
            "the system random source could not be read",
        )
    })?;
    Ok(bytes)
}

fn needs_field<T: serde::de::DeserializeOwned>(params: &Value, key: &str) -> Result<T, ApiError> {
    match params.get(key) {
        None | Some(Value::Null) => Err(bad_input(&format!("missing param `{key}`"))),
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|e| bad_input(&format!("bad param `{key}`: {e}"))),
    }
}

fn needs_field_or<T: serde::de::DeserializeOwned>(
    params: &Value,
    key: &str,
    fallback: T,
) -> Result<T, ApiError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(fallback),
        Some(_) => needs_field(params, key),
    }
}

/// `needs.list|get|respond|cancel|wakes|acknowledge`. The host checks its own on/off switch first.
pub fn needs_call<S: InboxStore>(
    inbox: &Inbox<S>,
    config: &NeedsConfig,
    method: &str,
    params: &Value,
    now: u64,
    sink: &dyn HostSink,
) -> Result<Value, ApiError> {
    let responder = config.responder;
    match method {
        NEEDS_LIST => {
            let pending = inbox.list_pending(responder, now).map_err(needs_error)?;
            let pending = serde_json::to_value(pending).map_err(|e| bad_input(&e.to_string()))?;
            Ok(json!({ "requests": pending }))
        }
        NEEDS_GET => {
            let id = id_param(params, "id")?;
            let view = inbox
                .get_authorized_view(&id, responder, None, now)
                .map_err(needs_error)?;
            serde_json::to_value(view).map_err(|e| bad_input(&e.to_string()))
        }
        NEEDS_RESPOND => {
            let id = id_param(params, "id")?;
            let revision: u64 = needs_field(params, "revision")?;
            let fields: Vec<ResponseField> = needs_field(params, "fields")?;
            let partial: bool = needs_field_or(params, "partial", false)?;
            let key: String = needs_field(params, "idempotencyKey")?;
            let response = HumanResponse {
                schema_version: HUMAN_RESPONSE_SCHEMA_VERSION,
                request_id: id.clone(),
                request_revision: revision,
                idempotency_key: key,
                scope: config.subject.clone(),
                responder: responder.to_string(),
                via: DeliveryChannel::Inbox,
                origin_device: config.device_id.clone(),
                fields,
                partial,
                submitted_at_ms: now,
            };
            let report = inbox
                .submit_response(&id, revision, response, None, &HumanPolicy::default(), now)
                .map_err(needs_error)?;
            let outcome = match report.outcome {
                SubmitOutcome::Partial => "partial",
                SubmitOutcome::AwaitingVerification => "awaiting_verification",
                SubmitOutcome::Satisfied { .. } => "satisfied",
                SubmitOutcome::Duplicate => "duplicate",
            };
            let result =
                serde_json::to_value(&report.result).map_err(|e| bad_input(&e.to_string()))?;
            sink.emit("inbox.handled", json!({ "id": id, "kind": "needs" }));
            sink.info("needs.responded", json!({ "id": id, "outcome": outcome }));
            Ok(json!({ "id": id, "outcome": outcome, "result": result }))
        }
        NEEDS_CANCEL => {
            let id = id_param(params, "id")?;
            let revoke: bool = needs_field_or(params, "revoke", false)?;
            let transition = inbox
                .cancel(&id, responder, revoke, now)
                .map_err(needs_error)?;
            Ok(json!({ "id": id, "changed": transition == Transition::Applied }))
        }
        NEEDS_WAKES => {
            let wakes = inbox.human_wakes(now).map_err(needs_error)?;
            let rows: Vec<Value> = wakes
                .iter()
                .map(|wake| {
                    json!({
                        "requestId": wake.request_id,
                        "revision": wake.revision,
                        "taskId": wake.task_id,
                        "stepId": wake.step_id,
                        "wakesTask": wake.wakes_task,
                        "result": serde_json::to_value(&wake.result).unwrap_or(Value::Null),
                    })
                })
                .collect();
            Ok(json!({ "wakes": rows }))
        }
        NEEDS_ACKNOWLEDGE => {
            let id = id_param(params, "id")?;
            let transition = inbox
                .acknowledge_human_wake(&id, now)
                .map_err(needs_error)?;
            Ok(json!({ "id": id, "changed": transition == Transition::Applied }))
        }
        other => Err(refused(
            "unknown_method",
            &format!("unknown method: {other}"),
        )),
    }
}

/// Files a request for the owner's input on behalf of a task, from the same params a client sends.
pub fn raise_needs<S: InboxStore>(
    inbox: &Inbox<S>,
    config: &NeedsConfig,
    task_id: &str,
    agent_id: &str,
    params: &Value,
    now: u64,
) -> Result<Value, ApiError> {
    let kind: RequestKind = needs_field(params, "kind")?;
    let purpose: String = needs_field(params, "purpose")?;
    let schema: VersionedInputSchema = needs_field(params, "schema")?;
    let binding: ActionBinding = needs_field_or(
        params,
        "binding",
        ActionBinding {
            operation_digest: None,
            destination: None,
            expected_revision: None,
            resource: None,
            effect_ref: None,
        },
    )?;
    let sensitivity: Sensitivity = needs_field_or(params, "sensitivity", Sensitivity::Ordinary)?;
    let delivery: DeliveryPolicy = needs_field_or(params, "delivery", DeliveryPolicy::default())?;
    let ttl_ms: u64 = needs_field_or(params, "expiresInMs", config.default_ttl_ms)?;
    let step: String = needs_field_or(params, "stepId", "step-1".to_string())?;
    let seed = entropy()?;
    let request_id = format!(
        "{}{}",
        config.request_prefix,
        rightkit_crypto::hex_encode(&seed[..12])
    );
    let context = HumanRequestContext {
        tenant: config.tenant.to_string(),
        subject: config.subject.clone(),
        responder: config.responder.to_string(),
        agent_id: agent_id.to_string(),
        task_id: task_id.to_string(),
        checkpoint_id: format!("{task_id}:{step}"),
        step_id: step,
        policy_epoch: 0,
    };
    let proposal = HumanRequestProposal {
        kind,
        purpose,
        schema,
        binding,
        sensitivity,
        delivery,
        expires_at_ms: now.saturating_add(ttl_ms),
    };
    let reference = inbox
        .request_human_input(
            &context,
            proposal,
            request_id,
            &entropy()?,
            &HumanPolicy::default(),
            now,
        )
        .map_err(needs_error)?;
    Ok(json!({
        "requestId": reference.request_id,
        "revision": reference.revision,
        "created": reference.created,
    }))
}

/// The wakes not yet acknowledged; a read failure is logged and reads as none.
pub fn wakes<S: InboxStore>(inbox: &Inbox<S>, now: u64, sink: &dyn HostSink) -> Vec<HumanWake> {
    inbox.human_wakes(now).unwrap_or_else(|error| {
        sink.warn(
            "needs.wakes_failed",
            json!({ "message": error.to_string() }),
        );
        Vec::new()
    })
}

/// The held calls the owner may allow for longer than once; every other one is approved each time.
pub const WIDE_APPROVAL_SCOPES: [&str; 4] =
    ["files.patch", "files.fetch", "docs.write", "clipboard.read"];

/// Whether the receipts switch, read by the host, is on: only `1` turns it on.
pub fn receipts_switch(value: Option<&str>) -> bool {
    value == Some("1")
}

/// Refuses the `needs.*` methods while agent requests are off.
///
/// # Errors
///
/// `agent_off` with the host's sentence.
pub fn needs_gate(on: bool, message: &str) -> Result<(), ApiError> {
    if on {
        Ok(())
    } else {
        Err(refused("agent_off", message))
    }
}

/// Whether `method` only reads the Inbox.
pub fn reads_only(method: &str) -> bool {
    matches!(method, LIST | GET)
}

#[cfg(test)]
mod item_call_tests {
    use std::cell::RefCell;

    use super::*;
    use crate::inbox::FileInboxStore;

    #[derive(Default)]
    struct Told(RefCell<Vec<String>>);

    impl HostSink for Told {
        fn emit(&self, topic: &str, _: Value) {
            self.0.borrow_mut().push(topic.to_string());
        }
        fn info(&self, _: &str, _: Value) {}
        fn warn(&self, _: &str, _: Value) {}
        fn error(&self, _: &str, _: Value) {}
    }

    #[test]
    fn a_change_is_told_once_and_only_item_methods_are_answered() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileInboxStore::new(dir.path().to_string_lossy().into_owned());
        let new = NewInboxItem {
            id: "item".to_string(),
            finding: "something".to_string(),
            rule: "rule".to_string(),
            check_id: "check".to_string(),
            fact_ids: Vec::new(),
            evidence_ids: Vec::new(),
            proposed_actions: Vec::new(),
            confidence: None,
            missing_information: Vec::new(),
            urgent: false,
            expires_at: None,
        };
        raise_receipted(&store, new, true, 100).unwrap();
        let told = Told::default();
        let params = json!({ "id": "item" });
        for _ in 0..2 {
            assert!(item_call(&store, DISMISS, &params, 101, false, &told).is_some());
        }
        assert_eq!(*told.0.borrow(), ["inbox.dismissed"]);
        assert!(item_call(&store, ACT, &params, 101, false, &told).is_none());
        assert!(read(&store, DISMISS, &params, 101, false).is_err());
    }
}

#[cfg(all(test, feature = "host"))]
mod job_error_tests {
    use std::cell::RefCell;

    use super::*;

    #[derive(Default)]
    struct Warned(RefCell<Vec<String>>);

    impl HostSink for Warned {
        fn emit(&self, _: &str, _: Value) {}
        fn info(&self, _: &str, _: Value) {}
        fn warn(&self, event: &str, _: Value) {
            self.0.borrow_mut().push(event.to_string());
        }
        fn error(&self, _: &str, _: Value) {}
    }

    #[test]
    fn a_refusal_keeps_its_code_and_a_store_failure_is_told_in_the_hosts_words() {
        let sink = Warned::default();
        let refused = job_error(refused("not_found", "no item"), "unused", &sink);
        assert_eq!(
            (refused.code.as_str(), refused.message.as_str()),
            ("not_found", "no item")
        );
        assert!(sink.0.borrow().is_empty());
        let stored = job_error(ApiError::Storage("damaged".into()), "no inbox", &sink);
        assert_eq!(
            (stored.code.as_str(), stored.message.as_str()),
            ("inbox_unavailable", "no inbox: damaged")
        );
        assert_eq!(*sink.0.borrow(), ["inbox.store_failed"]);
    }
}
