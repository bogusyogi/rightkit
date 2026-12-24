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

/// Why an approval ended without a budget, for the app to word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unapproved<'a> {
    /// The engine is still starting.
    Starting,
    /// No engine answered, with its reason.
    Unreachable(&'a str),
    /// The request was sent and no answer came back, with the reason.
    Unanswered(&'a str),
    /// The engine filed no approval request.
    NoRequest,
    /// The owner did not say yes.
    NotApproved(NotApproved),
}

impl Unapproved<'_> {
    fn code(self) -> &'static str {
        match self {
            Self::Starting | Self::Unreachable(_) => "approve_unavailable",
            Self::NoRequest => "approval_unavailable",
            Self::Unanswered(_) | Self::NotApproved(_) => "not_confirmed",
        }
    }
}

/// What the app supplies to have a budget approved from its command line.
pub struct EngineApproval<'a> {
    /// How long the engine keeps a filed request open.
    pub open_for: Duration,
    /// The line shown while waiting, from the request id and the owner's summary.
    pub waiting: &'a dyn Fn(&str, &str) -> String,
    /// The error message of an approval that ended without a budget. A refusal from the engine
    /// keeps the engine's own message.
    pub words: &'a dyn Fn(Unapproved<'_>) -> String,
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
            ApprovalError::NoRequest => self.unapproved(Unapproved::NoRequest),
            ApprovalError::NotApproved(why) => self.unapproved(Unapproved::NotApproved(why)),
        })
    }

    fn unapproved(&self, why: Unapproved<'_>) -> BudgetError {
        BudgetError::new(why.code(), (self.words)(why))
    }

    fn engine(&self, method: &str, params: Value) -> Result<Value, BudgetError> {
        (self.call)(method, params).map_err(|failure| match failure {
            Failure::Unreachable(why) if (self.is_starting)(&why) => {
                self.unapproved(Unapproved::Starting)
            }
            Failure::Unreachable(why) => self.unapproved(Unapproved::Unreachable(&why)),
            Failure::Unknown(why) => self.unapproved(Unapproved::Unanswered(&why)),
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
            open_for: Duration::ZERO,
            waiting: &|_, _| String::new(),
            words: &|why| format!("{why:?}"),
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

    fn said(ended: Result<Value, BudgetError>) -> (&'static str, String) {
        let error = ended.unwrap_err();
        (error.code, error.message)
    }

    #[test]
    fn each_way_without_a_budget_has_its_code_and_the_apps_words() {
        let (ended, _) = run(|_| Err(Failure::Unreachable("starting".into())));
        assert_eq!(said(ended), ("approve_unavailable", "Starting".into()));
        let (ended, _) = run(|_| Err(Failure::Unreachable("gone".into())));
        assert_eq!(
            said(ended),
            ("approve_unavailable", r#"Unreachable("gone")"#.into())
        );
        let (ended, _) = run(|_| Err(Failure::Unknown("lost".into())));
        assert_eq!(
            said(ended),
            ("not_confirmed", r#"Unanswered("lost")"#.into())
        );
        let (ended, _) = run(|_| Ok(json!({})));
        assert_eq!(said(ended), ("approval_unavailable", "NoRequest".into()));
        let (ended, _) = run(|_| Ok(json!({"request": "r", "state": "denied"})));
        assert_eq!(said(ended), ("not_confirmed", "NotApproved(Denied)".into()));
    }
}
