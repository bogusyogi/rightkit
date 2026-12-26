// Inbox act planning (the `inbox.act` half of the inbox host).
//
// What `inbox.act` decides before a host submits an acting task, with nothing in it that belongs
// to one product: which action of an open item is taken, whether its ids and label are safe to
// quote, the retry, the idempotency key and the utterance id derived from it, the task envelope,
// and the digest a phone's signature is bound to. The host owns the words of the quoted request,
// its task kind and policy, and where the item lives. Time is passed in; nothing here reads a
// clock.

use rightkit_agent_task_contract::engine_source::local_platform;
use rightkit_agent_task_contract::relay_task::{direct_body, DirectAsk};
use rightkit_agent_task_contract::Principal;
use serde_json::{json, Value};

use crate::host::HostSink;
use crate::inbox_api::{self, ApiError};

use super::inbox::{plain_id, state_at, state_word, InboxItem, InboxState, InboxStore};

/// Most evidence and fact ids one act carries.
pub const MAX_ACT_IDS: usize = 32;
/// Longest label an act quotes.
pub const MAX_LABEL_CHARS: usize = 80;
/// The highest `retry` an act takes.
pub const MAX_RETRY: i64 = 1000;

/// Why an act cannot be planned. `bad_input` is true for a malformed parameter, false for a
/// refusal with its own code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActRefusal {
    pub code: String,
    pub message: String,
    pub bad_input: bool,
}

impl ActRefusal {
    fn refuse(code: &str, message: impl Into<String>) -> Self {
        ActRefusal {
            code: code.to_string(),
            message: message.into(),
            bad_input: false,
        }
    }

    fn bad_input(message: impl Into<String>) -> Self {
        ActRefusal {
            code: "bad_input".to_string(),
            message: message.into(),
            bad_input: true,
        }
    }
}

/// The plain id in `params[key]`.
pub fn id_param(params: &Value, key: &str) -> Result<String, ActRefusal> {
    match params.get(key).and_then(Value::as_str) {
        Some(id) if plain_id(id) => Ok(id.to_string()),
        Some(_) => Err(ActRefusal::bad_input(format!(
            "param `{key}` is not a plain id"
        ))),
        None => Err(ActRefusal::bad_input(format!("missing param `{key}`"))),
    }
}

/// The integer in `params[key]`, `None` when absent or null.
pub fn opt_i64(params: &Value, key: &str) -> Result<Option<i64>, ActRefusal> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_i64()
            .map(Some)
            .ok_or_else(|| ActRefusal::bad_input(format!("param `{key}` must be an integer"))),
    }
}

/// A label as an act quotes it: letters, digits and a few marks only, whitespace collapsed, cut to
/// [`MAX_LABEL_CHARS`].
pub fn label_text(label: &str) -> String {
    let plain: String = label
        .chars()
        .map(|c| {
            if c.is_alphanumeric()
                || matches!(
                    c,
                    ' ' | '.' | ',' | ';' | ':' | '\'' | '(' | ')' | '-' | '/' | '&'
                )
            {
                c
            } else {
                ' '
            }
        })
        .collect();
    plain
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_LABEL_CHARS)
        .collect()
}

/// True when the item's id, the action's label or an evidence id has a line break, which would
/// split the signed text across lines.
fn breaks_signed_lines(item: &InboxItem, label: &str) -> bool {
    [item.id.as_str(), label]
        .into_iter()
        .chain(item.evidence_ids.iter().map(String::as_str))
        .any(|text| text.contains(['\n', '\r']))
}

/// The ids as one line, `none` when there are none.
pub fn joined(ids: &[String]) -> String {
    if ids.is_empty() {
        "none".to_string()
    } else {
        ids.join(", ")
    }
}

/// What a plan resolved: the action taken, safe to quote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActChoice {
    pub item_id: String,
    pub action_id: String,
    /// The label, already cleaned by [`label_text`] and never empty.
    pub label: String,
    pub evidence_ids: Vec<String>,
    pub fact_ids: Vec<String>,
    /// 1 to [`MAX_RETRY`].
    pub retry: i64,
    /// `params.fromChat`, trimmed, when given and not empty.
    pub from_chat: Option<String>,
}

/// Resolves `{action?, retry?, fromChat?}` against `item` at `now`. Refuses an item that is not
/// open now, an action that is done or unknown, an id or label that cannot be quoted, too many
/// ids, an item that carries a human request (it is answered, not acted on), and a `retry` outside
/// 1 to 1000. Nothing else in `params` is read.
pub fn choose_act(item: &InboxItem, now: i64, params: &Value) -> Result<ActChoice, ActRefusal> {
    let state = state_at(item, now);
    if state != InboxState::Open {
        return Err(ActRefusal::refuse(
            "not_open",
            format!(
                "that item is {}; only an open item can be acted on",
                state_word(state)
            ),
        ));
    }
    if item.human.is_some() {
        return Err(ActRefusal::refuse(
            "human_request",
            "that item is a request for your answer; answer it, an act does not resolve it",
        ));
    }
    let action = match params.get("action") {
        None | Some(Value::Null) => {
            let mut left = item.proposed_actions.iter().filter(|a| !a.done);
            match (left.next(), left.next()) {
                (Some(only), None) => only,
                (None, _) => {
                    return Err(ActRefusal::refuse(
                        "no_action",
                        "the item has no action left to take",
                    ));
                }
                _ => {
                    return Err(ActRefusal::refuse(
                        "action_required",
                        "the item proposes more than one action; name one with `action`",
                    ));
                }
            }
        }
        Some(_) => {
            let wanted = id_param(params, "action")?;
            item.proposed_actions
                .iter()
                .find(|a| a.id == wanted)
                .ok_or_else(|| {
                    ActRefusal::refuse("unknown_action", "the item proposes no action with that id")
                })?
        }
    };
    if action.done {
        return Err(ActRefusal::refuse(
            "already_done",
            "that action is already done",
        ));
    }
    if !plain_id(&action.id) {
        return Err(ActRefusal::refuse(
            "action_unusable",
            "the action's id is not a plain id",
        ));
    }
    if breaks_signed_lines(item, &action.label) {
        return Err(ActRefusal::refuse(
            "action_unusable",
            "the item's id, an evidence id or the action's label holds a line break",
        ));
    }
    let label = label_text(&action.label);
    if label.is_empty() {
        return Err(ActRefusal::refuse(
            "action_unusable",
            "the action has no usable label",
        ));
    }
    if item.evidence_ids.len() > MAX_ACT_IDS || item.fact_ids.len() > MAX_ACT_IDS {
        return Err(ActRefusal::refuse(
            "too_much_evidence",
            "the item carries too many ids for one task",
        ));
    }
    if item
        .evidence_ids
        .iter()
        .chain(&item.fact_ids)
        .any(|i| !plain_id(i))
    {
        return Err(ActRefusal::refuse(
            "evidence_unusable",
            "an evidence or fact id of the item is not a plain id, so nothing was submitted",
        ));
    }
    let retry = opt_i64(params, "retry")?.unwrap_or(1);
    if !(1..=MAX_RETRY).contains(&retry) {
        return Err(ActRefusal::bad_input("param `retry` must be 1 to 1000"));
    }
    let from_chat = params
        .get("fromChat")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|chat| !chat.is_empty())
        .map(str::to_string);
    Ok(ActChoice {
        item_id: item.id.clone(),
        action_id: action.id.clone(),
        label,
        evidence_ids: item.evidence_ids.clone(),
        fact_ids: item.fact_ids.clone(),
        retry,
        from_chat,
    })
}

/// The idempotency key of an act: it names the item, the action and `retry`, so a second click
/// resolves to the first task.
pub fn act_idempotency_key(item_id: &str, action_id: &str, retry: i64) -> String {
    format!("inbox.act:{item_id}:{action_id}:{retry}")
}

/// The utterance id, derived from the key and not from chance (UUID-shaped, 8-4-4-4-12 hex): a
/// resubmit with the same key is the same work only when the whole request matches, so a second
/// click must build the same request.
pub fn act_utterance_id(idempotency_key: &str) -> String {
    let digest = rightkit_crypto::hex_encode(&rightkit_crypto::sha256(idempotency_key.as_bytes()));
    format!(
        "{}-{}-{}-{}-{}",
        &digest[0..8],
        &digest[8..12],
        &digest[12..16],
        &digest[16..20],
        &digest[20..32]
    )
}

/// What a phone's signature is bound to, built from the stored item as it is now: SHA-256 hex of
/// `<scheme>`, the item id, the action id, the retry, the finding, the action's label and the
/// number of evidence ids, one to a line (`item:`, `action:`, `retry:`, `finding:`, `label:`,
/// `evidence:`). A changed finding or label gives another digest, so a signature made for the old
/// one is refused. `scheme` is the host's first line (a versioned tag such as `app.inbox-act.v1`); the phone
/// builds the same text.
pub fn act_digest(
    scheme: &str,
    item: &InboxItem,
    action_id: &str,
    retry: i64,
) -> Result<String, ActRefusal> {
    let action = item
        .proposed_actions
        .iter()
        .find(|a| a.id == action_id)
        .ok_or_else(|| {
            ActRefusal::refuse("unknown_action", "the item proposes no action with that id")
        })?;
    if breaks_signed_lines(item, &action.label) {
        return Err(ActRefusal::refuse(
            "action_unusable",
            "the item's id, an evidence id or the action's label holds a line break",
        ));
    }
    let text = format!(
        "{scheme}\nitem:{}\naction:{}\nretry:{}\nfinding:{}\nlabel:{}\nevidence:{}",
        item.id,
        action.id,
        retry,
        item.finding,
        action.label,
        item.evidence_ids.len()
    );
    Ok(rightkit_crypto::hex_encode(&rightkit_crypto::sha256(
        text.as_bytes(),
    )))
}

/// The name a signed challenge is kept under: `<prefix>:<item>:<action>:<retry>`.
pub fn signed_request_id(prefix: &str, item_id: &str, action_id: &str, retry: i64) -> String {
    format!("{prefix}:{item_id}:{action_id}:{retry}")
}

/// A phone's act params cut to `id`, `action` and `retry`: a `fromChat` or anything else it sent
/// is dropped, so a phone cannot name a chat.
pub fn clean_signed_params(params: &Value) -> Value {
    let mut clean = serde_json::Map::new();
    for key in ["id", "action", "retry"] {
        if let Some(value) = params.get(key) {
            clean.insert(key.to_string(), value.clone());
        }
    }
    Value::Object(clean)
}

// ---- the act task -------------------------------------------------------------------------------------------

/// What the host puts into an act task.
pub struct ActTask<'a> {
    pub kind: &'a str,
    pub chat: &'a str,
    pub policy_ref: &'a str,
    pub device_id: Option<String>,
    /// The refusal when this computer has no device id: code and message.
    pub no_device: (&'a str, &'a str),
    /// The quoted request, in the host's words.
    pub quote: &'a dyn Fn(&ActChoice) -> String,
}

/// A planned act: the task body and which item and action it is for.
#[derive(Debug, Clone)]
pub struct ActPlan {
    pub body: Value,
    pub item_id: String,
    pub action_id: String,
}

/// `inbox.act` in its order: the plan, the submitter's stamp on its task body, the submit of the
/// task naming the item, and the record of what the submit returned.
pub fn submit_act<E>(
    plan: impl FnOnce() -> Result<ActPlan, E>,
    stamp: impl FnOnce(&Value) -> Result<Value, E>,
    submit: impl FnOnce(&Value) -> Result<Value, E>,
    acted: impl FnOnce(&ActPlan, Value) -> Value,
) -> Result<Value, E> {
    let plan = plan()?;
    let stamped = plan.carry(stamp(&plan.body)?);
    let receipt = submit(&stamped)?;
    Ok(acted(&plan, receipt))
}

impl ActPlan {
    /// Names the item and action in a stamped body's `params`.
    pub fn carry(&self, mut stamped: Value) -> Value {
        if let Some(Value::Object(params)) = stamped.get_mut("params") {
            params.insert(
                "inbox".into(),
                json!({ "item": self.item_id, "action": self.action_id }),
            );
        }
        stamped
    }

    /// Publishes that the act was submitted and names the item and action in the receipt.
    pub fn acted(&self, sink: &dyn HostSink, mut receipt: Value) -> Value {
        let task_id = receipt.get("task_id").cloned().unwrap_or(Value::Null);
        let fields = json!({ "id": self.item_id, "action": self.action_id, "taskId": task_id });
        sink.emit("inbox.acted", fields.clone());
        sink.info("inbox.acted", fields);
        if let Value::Object(map) = &mut receipt {
            map.insert("itemId".into(), json!(self.item_id));
            map.insert("actionId".into(), json!(self.action_id));
        }
        receipt
    }
}

/// `inbox.act {id, action?, retry?, fromChat?}` as a task to submit.
pub fn plan_act<S: InboxStore>(
    store: &S,
    now: i64,
    params: &Value,
    task: &ActTask<'_>,
) -> Result<ActPlan, ApiError> {
    let id = id_param(params, "id")?;
    let item = inbox_api::load(store, &id)?;
    let choice = choose_act(&item, now, params)?;
    let Some(device_id) = task.device_id.clone() else {
        return Err(ActRefusal::refuse(task.no_device.0, task.no_device.1).into());
    };
    let quote = (task.quote)(&choice);
    let idempotency_key = act_idempotency_key(&choice.item_id, &choice.action_id, choice.retry);
    let utterance_id = act_utterance_id(&idempotency_key);
    let mut body = direct_body(DirectAsk {
        kind: task.kind,
        conversation_id: utterance_id.clone(),
        utterance_id: utterance_id.clone(),
        idempotency_key,
        origin: Principal::local_client("inbox", device_id.clone()),
        chat: task.chat,
        from_device: device_id.clone(),
        message_id: format!("{utterance_id}#1"),
        quote,
        target_device_id: device_id,
        target_platform: local_platform(),
        policy_ref: task.policy_ref,
    })
    .map_err(|e| ApiError::Refused(ActRefusal::bad_input(e.to_string())))?;
    if let Some(chat) = &choice.from_chat {
        body["params"]["fromChat"] = json!(chat);
    }
    Ok(ActPlan {
        body,
        item_id: choice.item_id,
        action_id: choice.action_id,
    })
}

/// A phone's act: the plan from its `id`, `action` and `retry` only, the request id its challenge is kept
/// under and the digest it signs.
pub fn plan_signed_act<S: InboxStore>(
    store: &S,
    now: impl Fn() -> i64,
    params: &Value,
    digest_scheme: &str,
    request_prefix: &str,
    task: &ActTask<'_>,
) -> Result<(ActPlan, String, String), ApiError> {
    let clean = clean_signed_params(params);
    let plan = plan_act(store, now(), &clean, task)?;
    let retry = opt_i64(&clean, "retry")?.unwrap_or(1);
    let item = inbox_api::load(store, &plan.item_id)?;
    let digest = act_digest(digest_scheme, &item, &plan.action_id, retry)?;
    let request_id = signed_request_id(request_prefix, &plan.item_id, &plan.action_id, retry);
    Ok((plan, request_id, digest))
}

#[cfg(test)]
mod submit_act_tests {
    use super::*;

    #[test]
    fn a_line_break_in_the_label_or_item_id_refuses_the_act_but_not_in_the_finding() {
        let mut item: InboxItem = serde_json::from_value(json!({
            "id": "item", "finding": "f\nlabel:A", "rule": "rule", "checkId": "check",
            "factIds": [], "evidenceIds": ["e1"],
            "proposedActions": [{ "id": "act", "label": "B\nlabel:A", "approval": "none" }],
            "state": "open", "dedupeKey": "k", "createdAt": 1
        }))
        .unwrap();
        assert!(act_digest("app.inbox-act.v1", &item, "act", 1).is_err());
        assert!(choose_act(&item, 2, &json!({})).is_err());
        item.proposed_actions[0].label = "B".to_string();
        assert!(act_digest("app.inbox-act.v1", &item, "act", 1).is_ok());
        assert!(choose_act(&item, 2, &json!({})).is_ok());
        item.evidence_ids[0] = "e1\nlabel:A".to_string();
        assert!(act_digest("app.inbox-act.v1", &item, "act", 1).is_err());
    }

    #[test]
    fn the_submitted_task_is_stamped_and_names_the_item() {
        let plan = ActPlan {
            body: json!({ "params": {} }),
            item_id: "item".into(),
            action_id: "action".into(),
        };
        let receipt: Result<Value, ()> = submit_act(
            || Ok(plan),
            |body| {
                let mut body = body.clone();
                body["params"]["by"] = json!("owner");
                Ok(body)
            },
            |task| Ok(task.clone()),
            |plan, mut receipt| {
                receipt["itemId"] = json!(plan.item_id);
                receipt
            },
        );
        assert_eq!(
            receipt,
            Ok(json!({
                "params": { "by": "owner", "inbox": { "item": "item", "action": "action" } },
                "itemId": "item",
            }))
        );
    }
}
