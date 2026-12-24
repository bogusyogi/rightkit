//! Continuing tasks whose owner answered: a parked task goes back to the queue, and a task that has ended is asked again
//! with the answer.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use rightkit_job_queue::JobResult;
use serde_json::{json, Value};

use super::{Journal, JournalService};
use crate::host::LogLevel;

const POLL: Duration = Duration::from_secs(5);

/// An answer of the owner that no task has taken yet.
pub struct AnsweredWait {
    pub request_id: String,
    pub task_id: String,
    pub answer: Value,
}

/// What [`JournalService::resume_answered`] asks of the product.
pub trait ResumeHost: Send + Sync {
    /// Whether answers are handed on now.
    fn switched_on(&self) -> bool;

    fn answered(&self) -> Vec<AnsweredWait>;

    /// The answer was handed on and is not offered again.
    fn acknowledge(&self, request_id: &str);

    /// Hands the answer to the task when it is parked on the question. `false`: it is not, or the answer was not delivered.
    fn resume_parked(&self, journal: &Journal, wait: &AnsweredWait) -> bool;

    /// Asks again, with the answer, for a task that has ended or whose run was lost.
    fn ask_again(&self, journal: &Journal, wait: &AnsweredWait) -> JobResult<()>;

    /// Settles the effects a lost run left open.
    fn reconcile_lost_effects(&self);
}

impl JournalService {
    /// Starts the thread `name`: lost effects are settled once unless automation is stopped, then answers are handed on
    /// until the journal closes. A thread that cannot start is logged.
    pub fn resume_answered(&self, name: &str, host: Arc<dyn ResumeHost>) {
        let journal = self.journal().clone();
        let spawned = std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                if journal.automation_stop().is_ok_and(|stop| !stop.stopped) {
                    host.reconcile_lost_effects();
                }
                while !journal.closing.load(Ordering::SeqCst) {
                    if host.switched_on() {
                        hand_on(&journal, host.as_ref());
                    }
                    rightkit_wait::named("journal::resume pause").settle(POLL);
                }
            });
        if let Err(error) = spawned {
            self.journal().log(
                LogLevel::Warn,
                "needs.resume_thread_failed",
                json!({ "message": error.to_string() }),
            );
        }
    }
}

fn hand_on(journal: &Journal, host: &dyn ResumeHost) {
    for wait in host.answered() {
        if host.resume_parked(journal, &wait) {
            host.acknowledge(&wait.request_id);
            continue;
        }
        if journal
            .status(&wait.task_id)
            .is_ok_and(|view| is_live(&view))
        {
            continue;
        }
        match host.ask_again(journal, &wait) {
            Ok(()) => host.acknowledge(&wait.request_id),
            Err(error) => journal.log(
                LogLevel::Warn,
                "needs.resume_failed",
                json!({ "request": wait.request_id, "code": error.code }),
            ),
        }
    }
}

/// Whether the task may still take the answer itself. One waiting for a computer or being cancelled is asked again.
fn is_live(view: &Value) -> bool {
    matches!(
        view["status"].as_str(),
        Some("accepted" | "leased" | "running" | "waiting-user")
    )
}

#[cfg(test)]
mod tests {
    use rightkit_agent_task_contract::TaskStatus::{self, *};
    use serde_json::json;

    use super::is_live;
    use crate::pulse_name;

    #[test]
    fn only_a_task_that_can_take_the_answer_holds_it_back() {
        let live = |status: TaskStatus| is_live(&json!({ "status": pulse_name(status) }));
        for status in [Accepted, Leased, Running, WaitingUser] {
            assert!(live(status), "{status:?}");
        }
        for status in [
            WaitingDevice,
            CancelRequested,
            Uncertain,
            Succeeded,
            Failed,
            Cancelled,
        ] {
            assert!(!live(status), "{status:?}");
        }
    }
}
