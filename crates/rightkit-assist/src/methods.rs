//! The names of the `assist.*` methods an engine serves and which of them change things or are
//! the owner's windows' alone.

pub const STATUS: &str = "assist.status";
pub const SIGNALS: &str = "assist.signals";
pub const FACTS: &str = "assist.facts";
pub const SENDERS: &str = "assist.senders";
pub const SENDER_SET: &str = "assist.sender_set";
pub const SENDER_REMOVE: &str = "assist.sender_remove";
pub const REPLAY: &str = "assist.replay";
pub const OWNER_LIST: &str = "assist.owner_list";
pub const OWNER_ADD: &str = "assist.owner_add";
pub const OWNER_REMOVE: &str = "assist.owner_remove";
pub const DUTY_STATUS: &str = "duty.status";
pub const DUTY_ALERT_NEXT: &str = "duty.alert_next";
pub const DUTY_ALERT_DONE: &str = "duty.alert_done";
pub const SCHEDULE_PREFIX: &str = "schedule.";
pub const SCHEDULE_LIST: &str = "schedule.list";
pub const SCHEDULE_CONFIRM: &str = "schedule.confirm";
pub const RULE_PREFIX: &str = "rule.";
pub const RULE_LIST: &str = "rule.list";
pub const RULE_APPROVE: &str = "rule.approve";
pub const RULE_PROPOSE: &str = "rule.propose";
pub const RULE_DISABLE: &str = "rule.disable";
pub const RULE_REMOVE: &str = "rule.remove";

/// Whether `method` changes something and so has no preview.
pub fn changes_things(method: &str) -> bool {
    matches!(
        method,
        SENDER_SET
            | SENDER_REMOVE
            | REPLAY
            | OWNER_ADD
            | OWNER_REMOVE
            | DUTY_ALERT_NEXT
            | DUTY_ALERT_DONE
    ) || (method.starts_with(SCHEDULE_PREFIX) && method != SCHEDULE_LIST)
        || (method.starts_with(RULE_PREFIX) && method != RULE_LIST)
}

/// Whether `method` lets something new act for the owner, which only the person at the computer
/// may do.
pub fn owner_ui_only(method: &str) -> bool {
    matches!(
        method,
        SCHEDULE_CONFIRM | RULE_APPROVE | OWNER_ADD | OWNER_REMOVE
    )
}
