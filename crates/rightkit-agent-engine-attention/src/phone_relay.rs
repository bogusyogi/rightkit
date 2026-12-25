//! The target side of a relayed phone request: the strict parameter checks and the key the target keeps
//! its act under. The host verifies the phone's signature itself (`rightkit_owner_approvals::admin_sig`,
//! `check_relay`) and builds the task; nothing here accepts a request on its word.
//!
//! Failures are `(code, message)` pairs.

use serde_json::Value;

/// Longest request, in bytes (what `agent.act` accepts).
pub const REQUEST_MAX: usize = 4096;

/// The extra characters a plain id may hold beside letters and digits.
pub const ID_EXTRA: [char; 7] = ['.', '_', ':', '@', '#', '=', '-'];

/// The extra characters a client message id may hold beside letters and digits.
pub const CLIENT_EXTRA: [char; 2] = ['-', '_'];

/// A refusal code and message.
pub type Failure = (String, String);

/// A refusal.
pub fn fail(code: &str, message: &str) -> Failure {
    (code.to_string(), message.to_string())
}

/// A plain value: 1 to `max` bytes of letters, digits and the characters of `extra`.
pub fn plain(params: &Value, key: &str, max: usize, extra: &[char]) -> Result<String, Failure> {
    match params.get(key).and_then(Value::as_str) {
        Some(text)
            if !text.is_empty()
                && text.len() <= max
                && text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || extra.contains(&c)) =>
        {
            Ok(text.to_string())
        }
        _ => Err(fail(
            "invalid_params",
            &format!("param `{key}` is missing or not a plain id"),
        )),
    }
}

/// The phone id param (`phone`) or task id param, as a plain id.
pub fn id_value(params: &Value, key: &str) -> Result<String, Failure> {
    plain(params, key, 128, &ID_EXTRA)
}

/// The client message id param (`client`).
pub fn client_value(params: &Value) -> Result<String, Failure> {
    plain(params, "client", 64, &CLIENT_EXTRA)
}

/// The `request` param, trimmed, 1 to [`REQUEST_MAX`] bytes.
pub fn request_value(params: &Value) -> Result<&str, Failure> {
    params
        .get("request")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|r| !r.is_empty() && r.len() <= REQUEST_MAX)
        .ok_or_else(|| fail("invalid_params", "`request` is missing or too long"))
}

/// The idempotency key of the act this computer starts for one relayed request: it names the phone and its
/// client message.
pub fn key_of(phone: &str, client: &str) -> String {
    format!("phone-relay:{phone}:{client}")
}

/// Whether a task of the acting kind (`kind_is_act`) with idempotency key `key` is the act this computer
/// started for that phone and client: the paired server follows and cancels only that one.
pub fn is_relayed_act(kind_is_act: bool, key: Option<&str>, phone: &str, client: &str) -> bool {
    kind_is_act && key == Some(key_of(phone, client).as_str())
}

// ---- the relayed request as a task --------------------------------------------------------------------------

#[cfg(feature = "host")]
pub use service::*;

#[cfg(feature = "host")]
mod service {
    use std::path::Path;
    use std::sync::Arc;

    use rightkit_agent_task_contract::engine_source::local_platform;
    use rightkit_agent_task_contract::relay_task::{direct_body, DirectAsk, RELAY_SUBJECT};
    use rightkit_agent_task_contract::Principal;
    use rightkit_agent_task_journal::Journal;
    use rightkit_device_link_core::phone_service::Phone;
    use rightkit_device_link_core::policy::owner_phone_listed;
    use rightkit_device_link_core::PairedDevice;
    use rightkit_job_queue::JobResult;
    use rightkit_owner_approvals::admin_sig;
    use rightkit_owner_approvals::phone_challenge::relay_request_id;
    use serde_json::{json, Value};

    use super::*;
    use crate::host::HostSink;

    /// What the host of the target computer provides.
    pub trait RelayHost {
        fn sink(&self) -> &dyn HostSink;
        /// Whether acting is switched on here.
        fn actions_on(&self) -> bool;
        fn actions_off_message(&self) -> &str;
        fn not_paired_message(&self) -> &str;
        fn act_kind(&self) -> &str;
        fn policy_ref(&self) -> &str;
        fn local_device(&self) -> Option<String>;
        /// Marks who submitted the body, as the host's journal expects it: the local process that
        /// asked, if any, and whether the owner did.
        fn stamp(&self, body: &Value, caller_pid: Option<u32>, owner_ui: bool) -> JobResult<Value>;
    }

    /// `task.relay`, `task.relay.result` and `task.relay.cancel` from the paired server.
    pub fn serve(
        host: &dyn RelayHost,
        server: &PairedDevice,
        admin_root: &Path,
        phone: &Phone,
        journal: Option<&Arc<Journal>>,
        method: &str,
        params: &Value,
    ) -> Result<Value, Failure> {
        let journal = journal
            .ok_or_else(|| fail("journal_unavailable", "the task journal is not running"))?;
        match method {
            "task.relay" => start(host, server, admin_root, phone, journal, params),
            "task.relay.result" => follow(host, journal, params, false),
            "task.relay.cancel" => follow(host, journal, params, true),
            _ => Err(fail("unknown_method", "not a relay method")),
        }
    }

    fn start(
        host: &dyn RelayHost,
        server: &PairedDevice,
        admin_root: &Path,
        phone: &Phone,
        journal: &Arc<Journal>,
        params: &Value,
    ) -> Result<Value, Failure> {
        if !host.actions_on() {
            return Err(fail("agent_actions_off", host.actions_off_message()));
        }
        let phone_id = id_value(params, "phone")?;
        let client = client_value(params)?;
        let request = request_value(params)?;
        if !owner_phone_listed(admin_root, &phone_id) {
            return Err(fail("phone_not_paired_here", host.not_paired_message()));
        }
        let own = host
            .local_device()
            .ok_or_else(|| fail("not_ready", "this computer's device id is not known yet"))?;
        let request_id = relay_request_id(&client);
        let digest = admin_sig::relay_digest(&own, &client, request);
        let key_id = phone
            .relay_verify_here(
                &phone_id,
                &server.device.device_id,
                &request_id,
                &digest,
                params,
            )
            .map_err(|e| (e.code, e.message))?;
        let idempotency_key = key_of(&phone_id, &client);
        let body = direct_body(DirectAsk {
            kind: host.act_kind(),
            conversation_id: format!("{RELAY_SUBJECT}:{phone_id}"),
            utterance_id: idempotency_key.clone(),
            idempotency_key,
            origin: Principal::local_client(RELAY_SUBJECT, own.clone()),
            chat: RELAY_SUBJECT,
            from_device: phone_id.clone(),
            message_id: client.clone(),
            quote: request.to_string(),
            target_device_id: own,
            target_platform: local_platform(),
            policy_ref: host.policy_ref(),
        })
        .map_err(|e| fail("invalid_params", &format!("request envelope: {e}")))?;
        let stamped = crate::phone_act::as_owner(|pid, owner_ui| host.stamp(&body, pid, owner_ui))
            .map_err(|e| (e.code, e.message))?;
        let receipt = journal.submit(&stamped).map_err(|e| (e.code, e.message))?;
        host.sink().info(
            "relay.started",
            json!({ "key": &key_id[..key_id.len().min(8)] }),
        );
        Ok(json!({ "taskId": receipt["task_id"], "deduplicated": receipt["deduplicated"] }))
    }

    fn follow(
        host: &dyn RelayHost,
        journal: &Arc<Journal>,
        params: &Value,
        cancel: bool,
    ) -> Result<Value, Failure> {
        let id = id_value(params, "taskId")?;
        let phone_id = id_value(params, "phone")?;
        let client = client_value(params)?;
        let not_found = || fail("not_found", "no such relayed request");
        let view = journal.status(&id).map_err(|_| not_found())?;
        let mine = is_relayed_act(
            view["kind"].as_str() == Some(host.act_kind()),
            view["idempotency_key"].as_str(),
            &phone_id,
            &client,
        );
        if !mine {
            return Err(not_found());
        }
        if cancel {
            let after = journal.cancel(&id).map_err(|e| (e.code, e.message))?;
            return Ok(json!({ "status": after["status"], "finished": after["finished"] }));
        }
        let done = journal.result(&id).map_err(|_| not_found())?;
        Ok(json!({
            "status": done["status"],
            "finished": done["finished"],
            "text": done["result"]["text"],
            "error": done["error"],
        }))
    }
}
