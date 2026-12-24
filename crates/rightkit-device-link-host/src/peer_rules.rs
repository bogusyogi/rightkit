//! What a paired computer may send to the duty features, which task kinds it may ask for, and
//! whether phones may hand files to this computer when the owner chose nothing.

use rightkit_agent_task_journal::suite::KINDS;
use rightkit_mesh::devicelink::link_inbound::KindRule;
use serde_json::Value;

/// The duty requests a paired computer may send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DutyRequest {
    PresenceReport,
    /// `alert.dismiss` or `alert.snooze`.
    AlertAction,
    AlertShow,
    AlertClear,
}

/// The duty request `method` is; anything else is not granted.
///
/// # Errors
///
/// The `not_granted` code and sentence.
pub fn duty_request(method: &str) -> Result<DutyRequest, (String, String)> {
    match method {
        "presence.report" => Ok(DutyRequest::PresenceReport),
        "alert.dismiss" | "alert.snooze" => Ok(DutyRequest::AlertAction),
        "alert.show" => Ok(DutyRequest::AlertShow),
        "alert.clear" => Ok(DutyRequest::AlertClear),
        _ => Err((
            "not_granted".to_string(),
            "this computer may not send that request to this one".to_string(),
        )),
    }
}

/// Who may ask for a task of the kind `name`; an unknown kind has no rule set.
pub fn kind_rule(name: &str) -> KindRule {
    let spec = KINDS.iter().find(|spec| spec.facts.name == name);
    KindRule {
        local_only: spec.is_some_and(|spec| spec.local_only),
        effect_free: spec.is_some_and(|spec| spec.facts.effect_free),
        owner_paired_only: spec.is_some_and(|spec| spec.owner_paired_only),
    }
}

/// Receiving from a phone is on unless the owner switched it off.
pub fn phone_receive_on(setting: Option<Value>) -> bool {
    setting.and_then(|value| value.as_bool()).unwrap_or(true)
}
