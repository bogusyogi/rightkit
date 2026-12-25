//! How a program's calls to its engine fail, and what a command prints and exits with for each.

use serde_json::{Value, json};

use crate::args::CliFailure;
use crate::out;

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

    /// The error body and the exit code; a call that got no answer has its status after `prefix` as
    /// the code.
    fn coded(self, prefix: &str) -> (Value, u8) {
        let parts = self.parts();
        let code = parts
            .code
            .unwrap_or_else(|| format!("{prefix}{}", parts.status));
        (out::error_body(&parts.reason, Some(&code)), parts.exit)
    }

    /// [`Failure::body`] with `engine_unreachable` and `engine_unknown` as the codes of a call that
    /// got no answer.
    pub fn engine_body(self) -> (Value, u8) {
        self.coded("engine_")
    }

    /// `{"error": …, "code": …}` and the exit code.
    pub fn body(self) -> (Value, u8) {
        self.coded("")
    }

    /// The reason, led by the engine's code for a refusal, and the exit code.
    pub fn coded_line(self) -> (String, u8) {
        let parts = self.parts();
        let line = match parts.code {
            Some(code) => format!("{code}: {}", parts.reason),
            None => parts.reason,
        };
        (line, parts.exit)
    }
}

impl From<Failure> for CliFailure {
    fn from(failure: Failure) -> Self {
        let (body, exit) = failure.body();
        Self {
            body: Some(body),
            exit,
        }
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

/// The engine's answer: as it came for a program, indented for a person. Here and below, `label`
/// is the name [`out::write`] reports a failed write under.
pub fn print_answer(label: &str, machine: bool, answer: &Value) {
    if machine {
        out::write(label, format_args!("{answer}"), true);
    } else {
        let text = serde_json::to_string_pretty(answer).unwrap_or_else(|_| answer.to_string());
        out::write(label, format_args!("{text}"), true);
    }
}

/// The engine's answer as it came for a program; `human` for a person.
pub fn print_said(label: &str, machine: bool, answer: &Value, human: &str) {
    if machine {
        print_answer(label, true, answer);
    } else {
        out::write(label, format_args!("{human}"), true);
    }
}

/// [`receipt`] for a program; `<status>: <reason>` and a done result for a person.
pub fn print_receipt(
    label: &str,
    machine: bool,
    method: &str,
    status: &str,
    reason: &str,
    detail: Value,
) {
    if machine {
        let answer = receipt(method, status, reason, detail);
        out::write(label, format_args!("{answer}"), true);
    } else {
        out::write(label, format_args!("{status}: {reason}"), true);
        if status == "done"
            && let Some(result) = detail.get("result")
            && !result.is_null()
        {
            print_answer(label, false, result);
        }
    }
}

/// Prints a refusal made before the engine was asked; returns the exit code.
pub fn refused(label: &str, machine: bool, method: &str, reason: &str) -> u8 {
    print_receipt(label, machine, method, "refused", reason, json!({}));
    REFUSED_EXIT
}

/// Prints a failed call's receipt; returns the exit code.
pub fn failed(label: &str, machine: bool, method: &str, failure: Failure) -> u8 {
    let parts = failure.parts();
    let detail = parts
        .code
        .map_or_else(|| json!({}), |code| json!({ "code": code }));
    print_receipt(label, machine, method, parts.status, &parts.reason, detail);
    parts.exit
}

/// The receipt of a change not asked for with `yes`.
pub fn dry_run(label: &str, machine: bool, method: &str, params: Value) {
    print_receipt(
        label,
        machine,
        method,
        "dryRun",
        "nothing was changed; add --yes to act",
        json!({"params": params}),
    );
}

/// A change: nothing is called without `yes`.
pub fn act<E>(
    label: &str,
    machine: bool,
    method: &str,
    params: Value,
    yes: bool,
    call: impl FnOnce(&str, Value) -> Result<Value, E>,
) -> Result<(), E> {
    if !yes {
        dry_run(label, machine, method, params);
        return Ok(());
    }
    let answer = call(method, params)?;
    print_receipt(
        label,
        machine,
        method,
        "done",
        "done",
        json!({"result": answer}),
    );
    Ok(())
}

/// What a command prints when one step of a request fails.
#[derive(Debug)]
pub struct StepFailure {
    pub receipt: Value,
    /// `<label> <status> (<code>): <reason>`.
    pub line: String,
    pub exit: u8,
}

impl StepFailure {
    /// Prints the receipt for a program, or the line for a person, on stderr when `to_stderr`;
    /// returns the exit code.
    pub fn report(self, label: &str, machine: bool, to_stderr: bool) -> u8 {
        if machine {
            out::write(label, format_args!("{}", self.receipt), true);
        } else if to_stderr {
            eprintln!("{}", self.line);
        } else {
            out::write(label, format_args!("{}", self.line), true);
        }
        self.exit
    }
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
    fn a_line_names_the_code_only_for_a_refusal() {
        let refused = Failure::Refused {
            code: "denied".into(),
            message: "no".into(),
        };
        assert_eq!(
            refused.coded_line(),
            ("denied: no".to_string(), REFUSED_EXIT)
        );
        let lost = Failure::Unknown("late".into());
        assert_eq!(lost.coded_line(), ("late".to_string(), UNKNOWN_EXIT));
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
