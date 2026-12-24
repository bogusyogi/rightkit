//! The command side of the owner's approval of a budget: the engine files it, the owner answers
//! elsewhere and only a yes is committed.

use std::time::Duration;

use rightkit_app_cli::engine::Failure;
use rightkit_app_cli::request::{approval, Approval, ApprovalError, NotApproved};
use serde_json::{json, Value};

use super::{engine_code, BudgetError};

/// The engine methods of the approval: file it, ask how it stands, commit it.
pub const APPROVE_REQUEST_METHOD: &str = "budget.approve.request";
pub const APPROVE_OUTCOME_METHOD: &str = "remote.approvals.outcome";
pub const APPROVE_COMMIT_METHOD: &str = "budget.approve.commit";

/// Between two asks for the outcome.
const PAUSE: Duration = Duration::from_millis(1000);
/// Waited past the request's own life, so that its lapse is what gets reported.
const PAST_EXPIRY: Duration = Duration::from_secs(5);

/// What the app supplies to have a budget approved from its command line.
pub struct EngineApproval<'a> {
    /// The app's name as its error messages say it.
    pub product: &'a str,
    /// The budget command as the user types it.
    pub command: &'a str,
    /// How long the engine keeps a filed request open.
    pub open_for: Duration,
    /// The line shown while waiting, from the request id and the owner's summary.
    pub waiting: &'a dyn Fn(&str, &str) -> String,
    /// One call to the app's engine.
    pub call: &'a dyn Fn(&str, Value) -> Result<Value, Failure>,
    /// Whether an unreachable engine's reason says it is still starting.
    pub is_starting: fn(&str) -> bool,
}

impl EngineApproval<'_> {
    /// Files the approval of budget `id`, waits for the owner and returns the budget approved.
    pub fn approve(&self, id: &str) -> Result<Value, BudgetError> {
        let notice = |request: &str, filed: &Value| {
            (self.waiting)(request, filed["summary"].as_str().unwrap_or(""))
        };
        let spec = Approval {
            file: APPROVE_REQUEST_METHOD,
            outcome: APPROVE_OUTCOME_METHOD,
            commit: APPROVE_COMMIT_METHOD,
            wait: self.open_for + PAST_EXPIRY,
            pause: PAUSE,
            notice: &notice,
        };
        let approved = |filed: &Value| (filed["approved"] == true).then(|| filed["budget"].clone());
        let engine = |method: &str, params: Value| self.engine(method, params);
        approval(&spec, json!({ "id": id }), approved, engine).map_err(|error| match error {
            ApprovalError::Call(error) => error,
            ApprovalError::NoRequest => BudgetError::new(
                "approval_unavailable",
                "the engine did not return an approval request",
            ),
            ApprovalError::NotApproved(why) => BudgetError::new(
                "not_confirmed",
                match why {
                    NotApproved::Denied => "the owner denied the approval; nothing was approved",
                    NotApproved::Lapsed => {
                        "the approval request expired or was withdrawn; nothing was approved"
                    }
                    NotApproved::TimedOut => {
                        "the owner did not answer in time; nothing was approved"
                    }
                },
            ),
        })
    }

    fn engine(&self, method: &str, params: Value) -> Result<Value, BudgetError> {
        let Self {
            product, command, ..
        } = self;
        (self.call)(method, params).map_err(|failure| match failure {
            Failure::Unreachable(why) if (self.is_starting)(&why) => BudgetError::new(
                "approve_unavailable",
                format!(
                    "{product}'s engine is still starting, so a budget cannot be approved yet; try again in a minute"
                ),
            ),
            Failure::Unreachable(why) => BudgetError::new(
                "approve_unavailable",
                format!(
                    "{product}'s engine is not running, so a budget cannot be approved ({why}); start {product} and try again"
                ),
            ),
            Failure::Unknown(why) => BudgetError::new(
                "not_confirmed",
                format!(
                    "{product}'s engine did not answer ({why}); check `{command} list` before trying again"
                ),
            ),
            Failure::Refused { code, message } => BudgetError::new(engine_code(&code), message),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(
        answer: impl Fn(&str) -> Result<Value, Failure>,
    ) -> (Result<Value, BudgetError>, Vec<String>) {
        let methods = std::cell::RefCell::new(Vec::new());
        let call = |method: &str, _: Value| {
            methods.borrow_mut().push(method.to_string());
            answer(method)
        };
        let ended = EngineApproval {
            product: "Host",
            command: "host budget",
            open_for: Duration::ZERO,
            waiting: &|_, _| String::new(),
            call: &call,
            is_starting: |why| why == "starting",
        }
        .approve("b1");
        (ended, methods.into_inner())
    }

    #[test]
    fn only_a_yes_is_committed() {
        for (state, committed) in [("approved", true), ("denied", false), ("expired", false)] {
            let (ended, methods) = run(|_| Ok(json!({"request": "r", "state": state})));
            assert_eq!(ended.is_ok(), committed, "{state}");
            assert_eq!(
                methods.iter().any(|m| m == APPROVE_COMMIT_METHOD),
                committed,
                "{state}"
            );
        }
    }

    #[test]
    fn an_approved_budget_is_not_filed_again() {
        let (ended, methods) = run(|_| Ok(json!({"approved": true, "budget": {"id": "b1"}})));
        assert_eq!(ended.unwrap(), json!({"id": "b1"}));
        assert_eq!(methods, [APPROVE_REQUEST_METHOD]);
    }

    #[test]
    fn an_unreachable_engine_says_whether_it_is_starting() {
        let (ended, _) = run(|_| Err(Failure::Unreachable("starting".into())));
        let error = ended.unwrap_err();
        assert_eq!(error.code, "approve_unavailable");
        assert!(
            error.message.contains("still starting"),
            "{}",
            error.message
        );
        let (ended, _) = run(|_| Err(Failure::Unknown("lost".into())));
        assert_eq!(ended.unwrap_err().code, "not_confirmed");
    }
}
