//! Signed actions from the owner's phone: an acting request on this computer or relayed to another of the
//! owner's computers, following and cancelling it, and an Inbox action with the attempt number bound to the
//! challenge.

use std::sync::Arc;

use rightkit_agent_task_contract::engine_source::local_platform;
use rightkit_agent_task_contract::relay_task::{direct_body, DirectAsk};
use rightkit_agent_task_contract::Principal;
use rightkit_agent_task_journal::Journal;
use rightkit_device_link_core::phone_service::{Caller, Phone, PhoneError};
use rightkit_job_queue::{JobError, JobResult};
use rightkit_owner_approvals::admin_sig;
use rightkit_owner_approvals::phone_challenge as pc;
use serde_json::{json, Value};

use crate::act_plan::ActPlan;
use crate::host::HostSink;
use crate::phone_ask::{
    cancel_reply, need_journal, next_retry, result_reply, with_retry, RetryError, PHONE_THREAD,
};

/// What the host provides for a phone's acting requests.
pub trait ActHost {
    fn sink(&self) -> &dyn HostSink;
    fn act_kind(&self) -> &str;
    fn relay_kind(&self) -> &str;
    fn policy_ref(&self) -> &str;
    fn local_device(&self) -> Option<String>;
    /// The owner's paired computers as `(device id, name)`; `None` when the list cannot be read.
    fn peers(&self) -> Option<Vec<(String, String)>>;
    /// Marks who submitted the body, as the host's journal expects it: the local process that asked,
    /// if any, and whether the owner did.
    fn stamp(&self, body: &Value, caller_pid: Option<u32>, owner_ui: bool) -> JobResult<Value>;
    /// The relay task for another computer.
    fn relay_body(
        &self,
        phone: &str,
        client: &str,
        request: &str,
        target: &str,
        key: &str,
        signed: &Value,
    ) -> JobResult<Value>;
}

/// What the owner's phone signed was submitted by the owner, from no local process.
pub(crate) fn as_owner<T>(stamp: impl FnOnce(Option<u32>, bool) -> T) -> T {
    stamp(None, true)
}

fn from_phone(e: PhoneError) -> JobError {
    JobError::new(&e.code, e.message)
}

fn id_param(params: &Value, key: &str) -> JobResult<String> {
    pc::id_param(params, key).map_err(JobError::bad_input)
}

fn client_param(params: &Value) -> JobResult<&str> {
    pc::client_param(params).map_err(JobError::bad_input)
}

fn request_param(params: &Value) -> JobResult<&str> {
    pc::request_param(params).map_err(JobError::bad_input)
}

fn relay_target(host: &dyn ActHost, params: &Value) -> JobResult<Option<String>> {
    let id = match params.get("device") {
        None | Some(Value::Null) => return Ok(None),
        Some(_) => id_param(params, "device")?,
    };
    if host.local_device().as_deref() == Some(id.as_str()) {
        return Ok(None);
    }
    // An unreadable list trusts no computer.
    if host
        .peers()
        .unwrap_or_default()
        .iter()
        .any(|(peer, _)| *peer == id)
    {
        Ok(Some(id))
    } else {
        Err(JobError::new(
            "unknown_device",
            "that computer is not one of the owner's paired computers",
        ))
    }
}

/// `act.challenge`.
pub fn act_challenge(
    host: &dyn ActHost,
    phone: &Phone,
    caller: &Caller,
    params: &Value,
) -> JobResult<Value> {
    let client = client_param(params)?;
    let request = request_param(params)?;
    if let Some(target) = relay_target(host, params)? {
        let request_id = pc::relay_request_id(client);
        let mut answer = phone
            .relay_challenge(caller, &request_id)
            .map_err(from_phone)?;
        answer["requestId"] = json!(request_id);
        answer["digest"] = json!(admin_sig::relay_digest(&target, client, request));
        answer["device"] = json!(target);
        answer["tag"] = json!(admin_sig::RELAY_ACT_TAG);
        return Ok(answer);
    }
    let request_id = pc::act_request_id(client);
    let mut answer = phone
        .act_challenge(caller, &request_id)
        .map_err(from_phone)?;
    answer["requestId"] = json!(request_id);
    answer["digest"] = json!(pc::act_digest(client, request));
    Ok(answer)
}

/// `act.start`.
pub fn act_start(
    host: &dyn ActHost,
    phone: &Phone,
    caller: &Caller,
    journal: Option<&Arc<Journal>>,
    params: &Value,
) -> JobResult<Value> {
    let journal = need_journal(journal)?;
    let client = client_param(params)?;
    let request = request_param(params)?;
    if let Some(target) = relay_target(host, params)? {
        return relay_start(host, phone, caller, journal, params, &target);
    }
    phone
        .signed_check(
            caller,
            admin_sig::PHONE_ACT_TAG,
            &pc::act_request_id(client),
            &pc::act_digest(client, request),
            params,
        )
        .map_err(from_phone)?;
    let local = host.local_device().ok_or_else(|| {
        JobError::new(
            "not_ready",
            "this computer's device id is not known yet; try again in a moment",
        )
    })?;
    let key = pc::act_key(&caller.device_id, client);
    let body = direct_body(DirectAsk {
        kind: host.act_kind(),
        conversation_id: format!("{PHONE_THREAD}:{}", caller.device_id),
        utterance_id: key.clone(),
        idempotency_key: key,
        origin: Principal::local_client(PHONE_THREAD, local.clone()),
        chat: PHONE_THREAD,
        from_device: caller.device_id.clone(),
        message_id: client.to_string(),
        quote: request.to_string(),
        target_device_id: local,
        target_platform: local_platform(),
        policy_ref: host.policy_ref(),
    })
    .map_err(|e| JobError::bad_input(format!("request envelope: {e}")))?;
    let stamped = as_owner(|pid, owner_ui| host.stamp(&body, pid, owner_ui))?;
    let receipt = journal.submit(&stamped)?;
    host.sink().info("phone.act.started", json!({}));
    Ok(json!({ "taskId": receipt["task_id"], "deduplicated": receipt["deduplicated"] }))
}

fn relay_start(
    host: &dyn ActHost,
    phone: &Phone,
    caller: &Caller,
    journal: &Arc<Journal>,
    params: &Value,
    target: &str,
) -> JobResult<Value> {
    let client = client_param(params)?;
    let request = request_param(params)?;
    phone
        .signed_check(
            caller,
            admin_sig::RELAY_ACT_TAG,
            &pc::relay_request_id(client),
            &admin_sig::relay_digest(target, client, request),
            params,
        )
        .map_err(from_phone)?;
    let now = u64::try_from(rightkit_time::unix_millis_now()).unwrap_or(0);
    let signed = pc::relay_signed(params, now);
    let body = host.relay_body(
        &caller.device_id,
        client,
        request,
        target,
        &pc::act_key(&caller.device_id, client),
        &signed,
    )?;
    let receipt = journal.submit(&body)?;
    host.sink().info("phone.relay.started", json!({}));
    Ok(json!({
        "taskId": receipt["task_id"],
        "deduplicated": receipt["deduplicated"],
        "device": target,
    }))
}

fn own_act<'a>(
    host: &dyn ActHost,
    caller: &Caller,
    journal: Option<&'a Arc<Journal>>,
    params: &Value,
) -> JobResult<(&'a Arc<Journal>, String)> {
    let journal = need_journal(journal)?;
    let not_found = || JobError::new("not_found", "no such request");
    let id = id_param(params, "taskId")?;
    let view = journal.status(&id).map_err(|_| not_found())?;
    let mine = (view["kind"].as_str() == Some(host.act_kind())
        || view["kind"].as_str() == Some(host.relay_kind()))
        && view["idempotency_key"]
            .as_str()
            .is_some_and(|key| pc::own_act_key(key, &caller.device_id));
    if !mine {
        return Err(not_found());
    }
    Ok((journal, id))
}

/// `act.result`.
pub fn act_result(
    host: &dyn ActHost,
    caller: &Caller,
    journal: Option<&Arc<Journal>>,
    params: &Value,
) -> JobResult<Value> {
    let (journal, id) = own_act(host, caller, journal, params)?;
    let done = journal
        .result(&id)
        .map_err(|_| JobError::new("not_found", "no such request"))?;
    Ok(result_reply(&id, &done))
}

/// `act.cancel`.
pub fn act_cancel(
    host: &dyn ActHost,
    caller: &Caller,
    journal: Option<&Arc<Journal>>,
    params: &Value,
) -> JobResult<Value> {
    let (journal, id) = own_act(host, caller, journal, params)?;
    Ok(cancel_reply(&id, &journal.cancel(&id)?))
}

// ---- an Inbox action ----------------------------------------------------------------------------------------

/// The host's planner of a signed act: the plan, the challenge's request id and the digest, for params that
/// carry `retry`.
pub type Planner<'a> = dyn Fn(&Value) -> JobResult<(ActPlan, String, String)> + 'a;

fn next_attempt(journal: &Journal, item_id: &str, action_id: &str) -> JobResult<i64> {
    next_retry(
        item_id,
        action_id,
        |key| journal.task_for_key(key),
        |task| {
            journal
                .status(task)
                .map(|view| view["status"].as_str().map(str::to_string))
        },
    )
    .map_err(|e| match e.refusal() {
        Some((code, message)) => JobError::new(code, message),
        None => match e {
            RetryError::Lookup(err) => err,
            _ => JobError::new("not_ready", "the attempt number could not be read"),
        },
    })
}

fn plan_with_retry(
    journal: &Journal,
    params: &Value,
    plan: &Planner<'_>,
) -> JobResult<(ActPlan, String, String, i64)> {
    let (first, _, _) = plan(&with_retry(params, 1))?;
    let retry = next_attempt(journal, &first.item_id, &first.action_id)?;
    let (planned, request_id, digest) = plan(&with_retry(params, retry))?;
    Ok((planned, request_id, digest, retry))
}

/// `inbox.act.challenge`. The host checks its own switch first.
pub fn inbox_act_challenge(
    phone: &Phone,
    caller: &Caller,
    journal: Option<&Arc<Journal>>,
    params: &Value,
    plan: &Planner<'_>,
) -> JobResult<Value> {
    let journal = need_journal(journal)?;
    let (_plan, request_id, digest, retry) = plan_with_retry(journal, params, plan)?;
    let mut answer = phone
        .act_challenge(caller, &request_id)
        .map_err(from_phone)?;
    answer["requestId"] = json!(request_id);
    answer["digest"] = json!(digest);
    answer["retry"] = json!(retry);
    Ok(answer)
}

/// `inbox.act`. The host checks its own switch first.
pub fn inbox_act(
    host: &dyn ActHost,
    phone: &Phone,
    caller: &Caller,
    journal: Option<&Arc<Journal>>,
    params: &Value,
    plan: &Planner<'_>,
) -> JobResult<Value> {
    let journal = need_journal(journal)?;
    let (planned, request_id, digest, retry) = plan_with_retry(journal, params, plan)?;
    if params.get("retry").and_then(Value::as_i64) != Some(retry) {
        return Err(JobError::new(
            "retry_changed",
            "this action was tried again since the challenge; ask for a new one",
        ));
    }
    let key = phone
        .act_check(caller, &request_id, &digest, params)
        .map_err(from_phone)?;
    let stamped = as_owner(|pid, owner_ui| host.stamp(&planned.body, pid, owner_ui))?;
    let mut stamped = planned.carry(stamped);
    stamped["params"]["inbox"]["phone"] = json!(caller.device_id);
    let receipt = journal.submit(&stamped)?;
    host.sink().info(
        "inbox.act.signed",
        json!({ "item": planned.item_id, "action": planned.action_id, "key": &key[..key.len().min(8)] }),
    );
    Ok(planned.acted(host.sink(), receipt))
}

#[cfg(test)]
mod peer_trust_tests {
    use super::*;

    struct Peers(Option<Vec<(String, String)>>);

    impl ActHost for Peers {
        fn sink(&self) -> &dyn HostSink {
            unreachable!()
        }
        fn act_kind(&self) -> &str {
            "act"
        }
        fn relay_kind(&self) -> &str {
            "relay"
        }
        fn policy_ref(&self) -> &str {
            "policy"
        }
        fn local_device(&self) -> Option<String> {
            Some("here".to_string())
        }
        fn peers(&self) -> Option<Vec<(String, String)>> {
            self.0.clone()
        }
        fn stamp(&self, _: &Value, _: Option<u32>, _: bool) -> JobResult<Value> {
            unreachable!()
        }
        fn relay_body(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: &str,
            _: &str,
            _: &Value,
        ) -> JobResult<Value> {
            unreachable!()
        }
    }

    #[test]
    fn only_a_listed_computer_is_relayed_to_and_an_unreadable_list_trusts_none() {
        let paired = Peers(Some(vec![("there".to_string(), "Desk".to_string())]));
        let to = |host: &Peers, device: &str| relay_target(host, &json!({ "device": device }));
        assert_eq!(to(&paired, "there").unwrap(), Some("there".to_string()));
        assert_eq!(to(&paired, "here").unwrap(), None);
        assert_eq!(to(&paired, "else").unwrap_err().code, "unknown_device");
        assert_eq!(
            to(&Peers(None), "there").unwrap_err().code,
            "unknown_device"
        );
    }

    #[test]
    fn a_phone_signed_body_is_stamped_as_the_owner_from_no_process() {
        assert_eq!(as_owner(|pid, owner_ui| (pid, owner_ui)), (None, true));
    }
}
