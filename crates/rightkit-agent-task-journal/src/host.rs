//! What the journal asks of the product that embeds it.

use rightkit_agent_task_contract::TaskEnvelope;
use rightkit_job_queue::{JobError, JobResult};
use serde_json::Value;

use crate::Journal;

/// Severity of a [`JournalHost::log`] line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

/// Which tasks a worker claims. The kind sets are disjoint; a kind the host does not name runs on
/// `General`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lane {
    /// Every kind no other lane claims.
    General,
    /// One long-running read-only agent kind at a time.
    Agent,
    /// Long acts that may wait for the owner, one at a time.
    Act,
    /// Tasks bound to another computer: they wait for it and follow its run, and the lane also parks and
    /// wakes `waiting-device` tasks, so its idle tick is short.
    Relay,
}

/// The facts about one task kind that recovery, the lanes and the events ask of it.
#[derive(Clone, Copy, Debug)]
pub struct KindFacts {
    pub name: &'static str,
    /// Running it twice is the same as once: a lost run is retried (bounded by `MAX_ATTEMPTS`).
    pub read_only: bool,
    /// A lost run cannot have left an effect outside the journal. Such a kind that is not
    /// read-only is never retried; the lost run is settled `failed` (`interrupted`) at once.
    pub effect_free: bool,
    /// The kind keeps an audit that is its receipt query (`JournalHost::lost_run_is_clean`), and every
    /// effect passes a broker that dies with the engine, so recovery settles a lost run from it and a
    /// cancel of an `uncertain` run is final.
    pub audited: bool,
    /// A running task of this kind writes heartbeats (`RunCtl::beat`) and the reaper ends one that stopped.
    pub beats: bool,
    /// The task is bound to another computer: parked `waiting-device` while it is not reachable.
    pub needs_device: bool,
    pub lane: Lane,
    /// The route word the kind's lifecycle events carry, if it has one. A word, never content.
    pub route: Option<&'static str>,
    /// Background work: a queued task of this kind lets the others of its lane go first until it is this many seconds old.
    pub background_wait_secs: Option<i64>,
}

impl KindFacts {
    /// A kind of the general lane with none of the properties above.
    pub const fn new(name: &'static str) -> KindFacts {
        KindFacts {
            name,
            read_only: false,
            effect_free: false,
            audited: false,
            beats: false,
            needs_device: false,
            lane: Lane::General,
            route: None,
            background_wait_secs: None,
        }
    }

    /// A lost run is settled `failed` (`interrupted`) instead of left `uncertain`: effect-free and not retried.
    pub fn settles_when_lost(&self) -> bool {
        self.effect_free && !self.read_only
    }

    /// The answer to [`JournalHost::lost_run_is_clean`]. An audited kind is asked for effects still open, which rule a
    /// clean run out, and then for a receipt that shows none.
    pub fn lost_run_is_clean(
        &self,
        effects_unsettled: impl FnOnce() -> bool,
        receipt_shows_no_effect: impl FnOnce() -> bool,
    ) -> bool {
        if self.audited && effects_unsettled() {
            return false;
        }
        self.settles_when_lost() || (self.audited && receipt_shows_no_effect())
    }

    /// Whether a task created at `created_at` (RFC 3339) still waits behind the others of its lane at `now_ms`.
    pub fn yields(&self, created_at: &str, now_ms: i64) -> bool {
        self.background_wait_secs.is_some_and(|wait| {
            rightkit_time::DateTime::parse_rfc3339(created_at).is_some_and(|created| {
                (now_ms / 1000).saturating_sub(created.unix_seconds()) < wait
            })
        })
    }
}

/// A task that just ended `succeeded` or `failed` (a cancelled or `uncertain` one never reaches the host).
pub struct FinishedTask<'a> {
    pub id: &'a str,
    pub kind: &'a str,
    pub params: &'a Value,
    /// The envelope stored at ACCEPTANCE; `None` only if the stored record no longer parses.
    pub envelope: Option<&'a TaskEnvelope>,
    /// `true`: `succeeded`; `false`: `failed`.
    pub succeeded: bool,
    /// The journal the task ran in, to read what it stored.
    pub journal: &'a Journal,
}

/// What a finished task chose, for the tool-pick row the journal writes for it: the request, the closed
/// list of tools the run was offered and the tool it used. Stays on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolChoice {
    pub request: String,
    /// The closed list offered for the run; not empty, no repeats.
    pub offered_tools: Vec<String>,
    /// One of `offered_tools`, or `None` when the run used none.
    pub tool_used: Option<String>,
}

/// The product behind the journal. Methods are called from the workers and the callers' threads, some
/// while no journal lock is held (`task_finished`) and some under the journal's gate (`kind`, `kinds`,
/// `check_submit`, `lost_run_is_clean`, `device_task_expired`, `device_ready`, `yields`): none of the latter may call back into the journal.
pub trait JournalHost: Send + Sync {
    /// One log line (the product's hub log).
    fn log(&self, level: LogLevel, event: &str, fields: Value);

    /// Publishes a lifecycle event (`task.*`) on the product's event bus. Delivery is at-least-once.
    fn emit(&self, topic: &str, payload: Value);

    /// The facts of one kind; `None` for a kind this engine does not run.
    fn kind(&self, name: &str) -> Option<KindFacts>;

    /// Every kind, in registry order (the `task.journal` view).
    fn kinds(&self) -> Vec<KindFacts>;

    /// Checks that belong to one kind, run at submit after retries and admission and before ACCEPTANCE.
    /// `local_device` is this computer's device id when the engine knows it.
    fn check_submit(
        &self,
        kind: &str,
        params: &Value,
        envelope: &TaskEnvelope,
        local_device: Option<&str>,
    ) -> JobResult<()>;

    /// Whether a lost run of this task is known to have changed nothing outside the journal: the kind is
    /// effect-free and not read-only, or its receipt query says so. `false` leaves an `uncertain` run for the owner.
    fn lost_run_is_clean(&self, kind: &str, task_id: &str) -> bool;

    /// Most tasks of `kind` one origin (the envelope's origin subject) may have queued or running; `None`: no limit.
    fn queue_limit(&self, _kind: &str) -> Option<usize> {
        None
    }

    /// The refusal when [`queue_limit`](Self::queue_limit) is reached.
    fn queue_full(&self, kind: &str) -> JobError {
        JobError::new("queue_full", format!("too many {kind} tasks are queued"))
    }

    /// A `needs_device` task whose own time bound passed while it waited fails and is never run late.
    fn device_task_expired(&self, _params: &Value) -> bool {
        false
    }

    /// Whether the computer a `needs_device` task is bound to is reachable.
    fn device_ready(&self, _device_id: &str) -> bool {
        false
    }

    /// A task ended `succeeded` or `failed` and its status is committed. Runs after the gate is released and
    /// never changes the task.
    fn task_finished(&self, _task: &FinishedTask<'_>) {}

    /// The tool pick of a task that just ended `succeeded` or `failed`, or `None` when the kind offers no tool
    /// list. Called with `task_finished`, after the status is committed; the journal writes the row and a
    /// refused row is logged, never retried.
    fn tool_choice(&self, _task: &FinishedTask<'_>) -> Option<ToolChoice> {
        None
    }

    /// Whether a queued task waits behind every task of its lane that does not: background work
    /// yields to what a person is waiting for. `created_at` is the job's UTC creation time, so a
    /// host can stop yielding once a task has waited long enough. By default the kind's facts decide.
    fn yields(&self, kind: &str, created_at: &str) -> bool {
        self.kind(kind)
            .is_some_and(|facts| facts.yields(created_at, crate::now_ms()))
    }

    /// A running task of a kind that `beats` whose last heartbeat is older than this is ended by the reaper.
    fn stall_after_ms(&self) -> i64 {
        150_000
    }

    /// Link request rows live until their expiry plus this margin (the clock skew the authorizer tolerates).
    fn link_prune_margin_ms(&self) -> u64 {
        crate::link::DEFAULT_LINK_PRUNE_MARGIN_MS
    }

    /// Prefix of the worker thread names (`<prefix>-worker`, `<prefix>-agent-worker`, ...).
    fn thread_prefix(&self) -> &str {
        "journal"
    }
}

#[cfg(test)]
mod tests {
    use super::KindFacts;

    #[test]
    fn an_audited_run_is_clean_only_with_nothing_open_and_a_receipt_of_no_effect() {
        let acting = KindFacts {
            audited: true,
            ..KindFacts::new("acting")
        };
        assert!(!acting.lost_run_is_clean(|| true, || true));
        assert!(!acting.lost_run_is_clean(|| false, || false));
        assert!(acting.lost_run_is_clean(|| false, || true));
        assert!(!KindFacts::new("unknown").lost_run_is_clean(|| false, || true));
        let asking = KindFacts {
            effect_free: true,
            ..KindFacts::new("asking")
        };
        assert!(asking.lost_run_is_clean(|| true, || false));
        let reading = KindFacts {
            read_only: true,
            ..asking
        };
        assert!(!reading.lost_run_is_clean(|| false, || true));
    }

    #[test]
    fn background_work_stops_yielding_once_it_has_waited() {
        let background = KindFacts {
            background_wait_secs: Some(600),
            ..KindFacts::new("background")
        };
        let created = "2026-01-01T00:00:00Z";
        let at = 1_767_225_600_000;
        assert!(background.yields(created, at + 599_000));
        assert!(!background.yields(created, at + 600_000));
        assert!(!background.yields("not a time", at));
        assert!(!KindFacts::new("asked").yields(created, at));
    }
}
