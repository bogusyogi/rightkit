//! What a host does around [`crate::noticing`]: one pass at a time with its ends reported,
//! delivering a run's findings to the Inbox by what may be written, the periodic recheck and the
//! replies a replay and a status read give.

use std::path::Path;
use std::sync::Mutex;

use rightkit_agent_engine_attention::inbox::{
    ApprovalNeed, InboxAction, NewInboxItem, RaiseOutcome,
};
use serde_json::{json, Value};

use crate::instruction::FireOutcome;
use crate::noticing::{self, Recheck, ReplayError};
use crate::owner_api::{self, ApiError};
use crate::pipeline::RunReport;
use crate::poll::{category_word, state_word, Counts, Outcome, PollHost, PollState};
use crate::state::{AssistState, AssistStore};

/// What a pass reports.
pub enum PassNote<'a> {
    Polled(&'a Counts),
    PollFailed(&'a str),
    StateUnread(String),
    CalendarFailed(String),
    SaveFailed(String),
}

/// What one [`reported_pass`] runs with.
pub struct PassRun<'a> {
    /// The lock a pass holds.
    pub lock: &'a Mutex<()>,
    pub dir: &'a Path,
    /// Read once the lock is held.
    pub now: fn() -> i64,
    /// Handed to [`noticing::run_pass`] as its `sign_in`.
    pub sign_in: &'a str,
}

/// One pass under `run.lock`; `after` runs, still under the lock, once a pass has ended. Nothing is
/// done unless the assistant is `ready` and `duty`, asked only then, allows this computer.
pub fn reported_pass<H: PollHost, S: AssistStore>(
    ready: bool,
    duty: impl FnOnce() -> bool,
    run: PassRun<'_>,
    host: &H,
    store: &S,
    mut report: impl FnMut(PassNote<'_>),
    after: impl FnOnce(i64),
) {
    if !ready || !duty() {
        return;
    }
    let _guard = run.lock.lock().unwrap_or_else(|e| e.into_inner());
    let now = (run.now)();
    let ran = noticing::run_pass(
        host,
        store,
        run.dir,
        now,
        run.sign_in,
        |mailed| match mailed {
            Ok(counts) => report(PassNote::Polled(counts)),
            Err(code) => report(PassNote::PollFailed(code)),
        },
    );
    let end = match ran {
        Ok(Some(end)) => end,
        Ok(None) => return,
        Err(error) => {
            report(PassNote::StateUnread(error));
            return;
        }
    };
    if let Some(code) = end.calendar_error {
        report(PassNote::CalendarFailed(code));
    }
    if let Some(error) = end.save_error {
        report(PassNote::SaveFailed(error));
    }
    after(now);
}

/// The actions whose presence depends on whether the host may write to the account.
#[derive(Clone, Copy)]
pub struct WriteActions {
    /// Offered on a trip date finding when writing is allowed.
    pub draft_id: &'static str,
    pub draft_label: &'static str,
    /// Removed from every finding when writing is not allowed.
    pub add_calendar_id: &'static str,
}

/// What a delivery or a recheck reports.
pub enum DeliveryNote<'a> {
    Raised(String),
    RaiseFailed(String),
    Fired(&'a FireOutcome),
    Settled(Value),
}

fn raise_counted(
    item: NewInboxItem,
    raise: &mut impl FnMut(NewInboxItem) -> Result<RaiseOutcome, String>,
    note: &mut impl FnMut(DeliveryNote<'_>),
    created: &mut usize,
) {
    match raise(item) {
        Ok(RaiseOutcome::Created { id }) => {
            *created += 1;
            note(DeliveryNote::Raised(id));
        }
        Ok(_) => {}
        Err(error) => note(DeliveryNote::RaiseFailed(error)),
    }
}

/// Raises the run's findings, hands on its instruction firings and reports the settled signal.
/// Returns how many items are new.
pub fn deliver(
    report: RunReport,
    can_write: bool,
    actions: WriteActions,
    mut raise: impl FnMut(NewInboxItem) -> Result<RaiseOutcome, String>,
    mut note: impl FnMut(DeliveryNote<'_>),
) -> usize {
    let mut created = 0;
    for mut item in report.findings.iter().cloned() {
        if can_write
            && item.check_id == crate::checks::TRIP_DATES
            && !item
                .proposed_actions
                .iter()
                .any(|a| a.id == actions.draft_id)
        {
            item.proposed_actions.push(InboxAction {
                id: actions.draft_id.to_string(),
                label: actions.draft_label.to_string(),
                approval: ApprovalNeed::None,
                done: false,
            });
        }
        if !can_write {
            item.proposed_actions
                .retain(|a| a.id != actions.add_calendar_id);
        }
        raise_counted(item, &mut raise, &mut note, &mut created);
    }
    for outcome in &report.fired {
        note(DeliveryNote::Fired(outcome));
    }
    note(DeliveryNote::Settled(json!({
        "signal": report.signal_id,
        "state": state_word(report.state),
        "category": report.category.map(category_word),
        "usedModel": report.used_model,
        "facts": report.facts_added.len(),
        "findings": report.findings.len(),
        "newItems": created,
    })));
    created
}

pub struct RecheckReport {
    pub facts: usize,
    pub findings: usize,
    pub new_items: usize,
    pub mark_error: Option<String>,
}

/// The recheck of the stored facts when the host's switch is on and one is due. `Ok(None)` when
/// it did not run.
pub fn recheck_when_on<S: AssistStore>(
    recheck: &Recheck,
    on: bool,
    store: &S,
    dir: &Path,
    now: i64,
    mut raise: impl FnMut(NewInboxItem) -> Result<RaiseOutcome, String>,
    mut note: impl FnMut(DeliveryNote<'_>),
) -> Result<Option<RecheckReport>, String> {
    if !on || !recheck.due(dir, now) {
        return Ok(None);
    }
    let mut created = 0usize;
    let done = recheck.run(store, dir, now, |item| {
        raise_counted(item, &mut raise, &mut note, &mut created)
    })?;
    Ok(Some(RecheckReport {
        facts: done.facts,
        findings: done.findings,
        new_items: created,
        mark_error: done.mark_error,
    }))
}

/// What the host adds to a status read.
pub struct StatusHost {
    pub enabled: bool,
    pub ready: bool,
    pub built: bool,
    pub poll_seconds: u64,
    pub model_calls_max: u32,
}

pub fn status_reply(host: StatusHost, poll: &PollState, state: &AssistState, now: i64) -> Value {
    let calls_today = poll.calls_on(now);
    json!({
        "enabled": host.enabled,
        "ready": host.ready,
        "built": host.built,
        "pollSeconds": host.poll_seconds,
        "baselineTaken": poll.cursor.is_some(),
        "lastPollAt": poll.last_poll_at,
        "lastOkAt": poll.last_ok_at,
        "lastError": poll.last_error,
        "pausedUntil": (poll.pause_until > now).then_some(poll.pause_until),
        "modelCallsToday": calls_today,
        "modelCallsMax": host.model_calls_max,
        "signals": owner_api::signals_by_state(state),
        "factCount": state.facts.len(),
        "senderCount": state.sender_lists.entries.len(),
    })
}

/// Why [`replay_signal`] did not replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayRefusal {
    BadInput(String),
    Refused {
        code: String,
        message: String,
    },
    /// The store's own message, which the host logs and does not show.
    Storage(String),
}

impl From<ApiError> for ReplayRefusal {
    fn from(error: ApiError) -> Self {
        match error {
            ApiError::BadInput(message) => Self::BadInput(message),
            ApiError::Refused { code, message } => Self::Refused {
                code: code.to_string(),
                message,
            },
            ApiError::Storage(message) => Self::Storage(message),
        }
    }
}

/// The host's sentences for a replay that could not run.
#[derive(Debug, Clone, Copy)]
pub struct ReplayWords<'a> {
    /// No signal has the id asked for.
    pub not_found: &'a str,
    /// The message could not be read again; the mail source's code follows in brackets.
    pub unread: &'a str,
}

impl ReplayWords<'_> {
    fn refusal(&self, error: ReplayError) -> ReplayRefusal {
        match error {
            ReplayError::NotFound => ReplayRefusal::Refused {
                code: "not_found".to_string(),
                message: self.not_found.to_string(),
            },
            ReplayError::Fetch(code) => ReplayRefusal::Refused {
                message: format!("{} ({code})", self.unread),
                code,
            },
            ReplayError::Storage(message) => ReplayRefusal::Storage(message),
        }
    }
}

/// What one [`replay_signal`] runs with.
pub struct ReplayRun<'a> {
    /// The lock a pass holds.
    pub lock: &'a Mutex<()>,
    pub dir: &'a Path,
    /// Read once the lock is held.
    pub now: fn() -> i64,
    pub words: ReplayWords<'a>,
}

/// Reads one signal's message again: the `signal` param, then `ready` (whether the host allows the
/// assistant), then the replay under the pass lock. A finished run is delivered before the reply.
pub fn replay_signal<H: PollHost, S: AssistStore>(
    run: ReplayRun<'_>,
    host: &H,
    store: &S,
    params: &Value,
    ready: impl FnOnce() -> Result<(), ReplayRefusal>,
    save_failed: impl FnOnce(String),
    deliver: impl FnOnce(RunReport) -> usize,
) -> Result<Value, ReplayRefusal> {
    let signal_id = owner_api::id_param(params, "signal")?;
    ready()?;
    let _guard = run.lock.lock().unwrap_or_else(|e| e.into_inner());
    let replayed = noticing::replay(host, store, run.dir, &signal_id, (run.now)())
        .map_err(|error| run.words.refusal(error))?;
    if let Some(error) = replayed.save_error {
        save_failed(error);
    }
    Ok(replay_reply(&signal_id, replayed.outcome, deliver))
}

/// The reply of a replayed signal; a finished run is delivered first.
pub fn replay_reply(
    signal_id: &str,
    outcome: Outcome,
    deliver: impl FnOnce(RunReport) -> usize,
) -> Value {
    match outcome {
        Outcome::Waiting(code) => json!({
            "signal": signal_id,
            "state": "sorted",
            "waiting": code,
        }),
        Outcome::Finished(report) => {
            let facts_added = report.facts_added.len();
            let findings = report.findings.len();
            let used_model = report.used_model;
            let state = state_word(report.state);
            let new_items = deliver(*report);
            json!({
                "signal": signal_id,
                "state": state,
                "usedModel": used_model,
                "factsAdded": facts_added,
                "findings": findings,
                "newItems": new_items,
            })
        }
    }
}

#[cfg(test)]
mod replay_words_tests {
    use super::*;
    use crate::calendar::InboundEvent;
    use crate::poll::Found;
    use crate::sort::InboundMail;
    use crate::state::MemoryAssistStore;

    #[test]
    fn a_replay_that_cannot_run_answers_in_the_hosts_words() {
        let words = ReplayWords {
            not_found: "no such thing",
            unread: "unread",
        };
        assert_eq!(
            words.refusal(ReplayError::NotFound),
            ReplayRefusal::Refused {
                code: "not_found".into(),
                message: "no such thing".into()
            }
        );
        assert_eq!(
            words.refusal(ReplayError::Fetch("offline".into())),
            ReplayRefusal::Refused {
                code: "offline".into(),
                message: "unread (offline)".into()
            }
        );
        assert_eq!(
            words.refusal(ReplayError::Storage("disk".into())),
            ReplayRefusal::Storage("disk".into())
        );
    }

    /// A mail source that must not be reached.
    struct Unreached;

    impl PollHost for Unreached {
        fn discover(&self, _: Option<&str>, _: i64, _: usize) -> Result<Found, String> {
            unreachable!("no mail is looked for")
        }
        fn fetch(&self, _: &str) -> Result<InboundMail, String> {
            unreachable!("no mail is read")
        }
        fn events(&self, _: i64, _: i64, _: &[String]) -> Result<Vec<InboundEvent>, String> {
            unreachable!("no calendar is read")
        }
        fn model_switch_on(&self) -> bool {
            false
        }
        fn answer(&self, _: &str, _: &str) -> Result<String, String> {
            unreachable!("no model is asked")
        }
        fn deliver(&self, _: RunReport) -> usize {
            unreachable!("nothing is delivered")
        }
        fn warn(&self, _: &str, _: &str) {}
    }

    #[test]
    fn a_pass_that_is_not_ready_or_not_allowed_does_nothing() {
        for (ready, duty) in [(false, true), (true, false)] {
            reported_pass(
                ready,
                || {
                    assert!(ready, "the duty is not asked before the host is ready");
                    duty
                },
                PassRun {
                    lock: &Mutex::new(()),
                    dir: Path::new("no-such-state"),
                    now: || unreachable!("the clock is not read"),
                    sign_in: "",
                },
                &Unreached,
                &MemoryAssistStore::default(),
                |_| unreachable!("nothing is reported"),
                |_| unreachable!("nothing runs after"),
            );
        }
    }

    #[test]
    fn a_replay_asks_the_host_before_it_takes_the_pass_lock() {
        static LOCK: Mutex<()> = Mutex::new(());
        let replay = |ready: Result<(), ReplayRefusal>| {
            replay_signal(
                ReplayRun {
                    lock: &LOCK,
                    dir: Path::new("no-such-state"),
                    now: || 1,
                    words: ReplayWords {
                        not_found: "no such thing",
                        unread: "unread",
                    },
                },
                &Unreached,
                &MemoryAssistStore::default(),
                &json!({ "signal": "one" }),
                || {
                    assert!(LOCK.try_lock().is_ok(), "asked under the pass lock");
                    ready
                },
                |_| unreachable!("nothing is saved"),
                |_| unreachable!("nothing is delivered"),
            )
        };
        let off = ReplayRefusal::BadInput("off".into());
        assert_eq!(replay(Err(off.clone())), Err(off));
        assert_eq!(
            replay(Ok(())),
            Err(ReplayRefusal::Refused {
                code: "not_found".into(),
                message: "no such thing".into()
            })
        );
    }
}
