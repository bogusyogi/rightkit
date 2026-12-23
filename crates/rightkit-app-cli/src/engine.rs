//! How a program's calls to its engine fail, and what a command prints and exits with for each.

use serde_json::{Value, json};

/// Why a call to the engine gave no answer.
#[derive(Clone, Debug)]
pub enum Failure {
    /// Nothing answered, so nothing ran.
    Unreachable(String),
    /// Sent, and no answer: check before trying again.
    Unknown(String),
    Refused {
        code: String,
        message: String,
    },
}

/// Exit for a refusal.
pub const REFUSED_EXIT: u8 = 2;
/// Exit when no engine answered or the answer is not known.
pub const UNKNOWN_EXIT: u8 = 3;

/// A failure taken apart for printing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parts {
    /// `unreachable`, `unknown` or `refused`.
    pub status: &'static str,
    pub exit: u8,
    pub reason: String,
    /// The engine's code, for a refusal.
    pub code: Option<String>,
}

impl Failure {
    pub fn parts(self) -> Parts {
        let (status, exit, reason, code) = match self {
            Self::Unreachable(message) => ("unreachable", UNKNOWN_EXIT, message, None),
            Self::Unknown(message) => ("unknown", UNKNOWN_EXIT, message, None),
            Self::Refused { code, message } => ("refused", REFUSED_EXIT, message, Some(code)),
        };
        Parts {
            status,
            exit,
            reason,
            code,
        }
    }

    /// `{"error": …, "code": …}` and the exit code.
    pub fn body(self) -> (Value, u8) {
        let parts = self.parts();
        let code = parts.code.unwrap_or_else(|| parts.status.to_string());
        (json!({ "error": parts.reason, "code": code }), parts.exit)
    }
}

/// `{"method": …, "status": …, "reason": …}` with the fields of `detail` added.
pub fn receipt(method: &str, status: &str, reason: &str, detail: Value) -> Value {
    let mut answer = json!({ "method": method, "status": status, "reason": reason });
    if let (Value::Object(base), Value::Object(extra)) = (&mut answer, detail) {
        base.extend(extra);
    }
    answer
}

/// What a command prints when one step of a request fails.
#[derive(Debug)]
pub struct StepFailure {
    pub receipt: Value,
    /// `<label> <status> (<code>): <reason>`.
    pub line: String,
    pub exit: u8,
}

/// `refused_exit` is the command's exit for a refusal.
pub fn step_failure(
    method: &str,
    label: &str,
    step: &str,
    failure: Failure,
    refused_exit: u8,
) -> StepFailure {
    let parts = failure.parts();
    let exit = if parts.code.is_some() {
        refused_exit
    } else {
        parts.exit
    };
    let line = match &parts.code {
        Some(code) => format!("{label} {} ({code}): {}", parts.status, parts.reason),
        None => format!("{label} {}: {}", parts.status, parts.reason),
    };
    StepFailure {
        receipt: json!({
            "method": method, "step": step, "status": parts.status,
            "reason": parts.reason, "code": parts.code,
        }),
        line,
        exit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_carries_the_status_where_the_engine_gave_no_code() {
        let (body, exit) = Failure::Unknown("late".into()).body();
        assert_eq!(body, json!({ "error": "late", "code": "unknown" }));
        assert_eq!(exit, UNKNOWN_EXIT);
    }

    #[test]
    fn only_a_refusal_takes_the_commands_refusal_exit() {
        let refused = Failure::Refused {
            code: "denied".into(),
            message: "no".into(),
        };
        let step = step_failure("m", "job run", "wait", refused, 125);
        assert_eq!(step.exit, 125);
        assert_eq!(step.line, "job run refused (denied): no");
        let gone = Failure::Unreachable("x".into());
        assert_eq!(step_failure("m", "l", "s", gone, 125).exit, UNKNOWN_EXIT);
    }
}
