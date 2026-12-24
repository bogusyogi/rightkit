//! What the owner's own phone may ask of this computer beyond chats: the Inbox, profile questions,
//! asking and acting, and what waits for a signed yes. The host answers each part; the method
//! names, which need the Google assistant switch and the routing are here.

use std::collections::BTreeMap;
use std::sync::Arc;

use rightkit_agent_task_contract::act_params::ASK_KIND;
use rightkit_agent_task_journal::Journal;
use rightkit_device_link_core::phone_service::{Caller, Phone};
use rightkit_device_link_core::PairedDevice;
use rightkit_job_queue::{JobError, JobResult};
use serde_json::Value;

use crate::act_plan::ActPlan;
use crate::phone_act::{self, ActHost};
use crate::phone_ask::{self, AskTask};

pub const METHODS: [&str; 13] = [
    "thread.read",
    "profile.questions",
    "profile.answer",
    "inbox.list",
    "inbox.get",
    "inbox.dismiss",
    "inbox.snooze",
    "inbox.act.challenge",
    "inbox.act",
    "ask.start",
    "ask.result",
    "ask.cancel",
    "push.register",
];

/// The signed methods: what waits for the owner, and acting requests.
pub const SIGNED_METHODS: [&str; 15] = [
    "held.list",
    "held.challenge",
    "held.approve",
    "held.deny",
    "schedule.pending",
    "schedule.confirm.challenge",
    "schedule.confirm",
    "rule.pending",
    "rule.approve.challenge",
    "rule.approve",
    "act.targets",
    "act.challenge",
    "act.start",
    "act.result",
    "act.cancel",
];

/// The method families a phone's hello keeps beside the signed methods.
pub const HELLO_PREFIXES: [&str; 4] = ["inbox.", "profile.", "ask.", "push."];

/// The held calls a phone may answer.
pub const HELD_SCOPES: [&str; 2] = ["google.mail_send", "owner.run"];

/// The policy an acting request from a phone is judged by.
pub const ASK_POLICY: &str = "phone-thread/v1";

pub fn serves(method: &str) -> bool {
    METHODS.contains(&method) || SIGNED_METHODS.contains(&method)
}

/// What the host answers for a phone that passed the owner-phone gate.
pub trait DoorHost {
    /// Refuses while the Google assistant is off.
    fn require_google(&self) -> JobResult<()>;
    fn inbox(&self, method: &str, params: &Value) -> JobResult<Value>;
    fn profile(&self, method: &str, params: &Value) -> JobResult<Value>;
    fn thread_read(&self, params: &Value) -> JobResult<Value>;
    /// The plan of a signed Inbox action.
    fn plan_signed_act(&self, params: &Value) -> JobResult<(ActPlan, String, String)>;
    /// Keeps a question asked from the phone in the owner's thread.
    fn keep_question(&self, task_id: &str, device: &str, question: &str);
    fn local_device(&self) -> Option<String>;
    fn push_register(&self, params: &Value) -> JobResult<Value>;
    /// The held calls, schedules and rules that wait for a signed yes.
    fn held(&self, method: &str, params: &Value) -> JobResult<Value>;
    /// The computers an acting request may be sent to.
    fn act_targets(&self) -> JobResult<Value>;
    fn act_host(&self) -> &dyn ActHost;
}

/// Who is asking, and the running journal.
pub struct Asking<'a> {
    pub record: &'a PairedDevice,
    pub phone: &'a Phone,
    pub caller: &'a Caller,
    pub journal: Option<&'a Arc<Journal>>,
}

/// Answers one phone method.
///
/// # Errors
///
/// `unknown_method`, or the part's own refusal.
pub fn route(
    host: &dyn DoorHost,
    asking: &Asking<'_>,
    method: &str,
    params: &Value,
) -> JobResult<Value> {
    let Asking {
        record,
        phone,
        caller,
        journal,
    } = *asking;
    let plan = |params: &Value| host.plan_signed_act(params);
    match method {
        "inbox.list" | "inbox.get" | "inbox.dismiss" | "inbox.snooze" => {
            host.require_google()?;
            host.inbox(method, params)
        }
        "profile.questions" | "profile.answer" => host.profile(method, params),
        "thread.read" => host.thread_read(params),
        "inbox.act.challenge" => {
            host.require_google()?;
            phone_act::inbox_act_challenge(phone, caller, journal, params, &plan)
        }
        "inbox.act" => {
            host.require_google()?;
            phone_act::inbox_act(host.act_host(), phone, caller, journal, params, &plan)
        }
        "ask.start" => phone_ask::ask_start(
            record,
            journal,
            params,
            &AskTask {
                kind: ASK_KIND,
                policy_ref: ASK_POLICY,
                local_device: host.local_device(),
            },
            |task_id, device, question| host.keep_question(task_id, device, question),
        ),
        "ask.result" => phone_ask::ask_result(record, journal, params, ASK_KIND),
        "ask.cancel" => phone_ask::ask_cancel(record, journal, params, ASK_KIND),
        "push.register" => host.push_register(params),
        "act.targets" => host.act_targets(),
        "act.challenge" => phone_act::act_challenge(host.act_host(), phone, caller, params),
        "act.start" => phone_act::act_start(host.act_host(), phone, caller, journal, params),
        "act.result" => phone_act::act_result(host.act_host(), caller, journal, params),
        "act.cancel" => phone_act::act_cancel(host.act_host(), caller, journal, params),
        m if SIGNED_METHODS.contains(&m) => host.held(m, params),
        other => Err(JobError::new(
            "unknown_method",
            format!("unknown method: {other}"),
        )),
    }
}

/// The computers an acting request may target: a link that is off lists none; a list that cannot
/// be read is refused, never empty.
///
/// # Errors
///
/// `state_unavailable`.
pub fn target_names(
    link_on: bool,
    peers: impl FnOnce() -> Option<Vec<(String, String)>>,
) -> JobResult<BTreeMap<String, String>> {
    if !link_on {
        return Ok(BTreeMap::new());
    }
    peers()
        .map(|peers| peers.into_iter().collect())
        .ok_or_else(|| {
            JobError::new(
                "state_unavailable",
                "the list of paired devices can't be read right now",
            )
        })
}
