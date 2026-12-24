//! Failures and the two answers of the publisher's call.

use std::fmt;

/// A failure with its stable code: `policy_missing`, `revision_conflict`, `foreign_scope`, `text_invalid`,
/// `gate_invalid`, `bad_input`, `db_error`, `internal`, or a code the host returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateError {
    pub code: &'static str,
    pub message: String,
}

impl GateError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub(crate) fn bad(message: impl Into<String>) -> Self {
        Self::new("bad_input", message)
    }

    pub(crate) fn db(error: impl fmt::Display) -> Self {
        Self::new("db_error", error.to_string())
    }

    pub(crate) fn invalid(error: impl fmt::Display) -> Self {
        Self::new("gate_invalid", error.to_string())
    }

    pub(crate) fn internal(error: impl fmt::Display) -> Self {
        Self::new("internal", error.to_string())
    }
}

impl fmt::Display for GateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for GateError {}

/// The text passed. It holds for the text with `text_hash` under `policy_revision` only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatePass {
    pub policy_revision: i64,
    pub text_hash: String,
    /// Approved proofs the claims cited, sorted.
    pub proof_ids_used: Vec<String>,
}

/// The text may not go out: held, blocked, or not checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// [`crate::REFUSED`] for a hold or block; otherwise the [`GateError`] code.
    pub code: &'static str,
    pub message: String,
    /// Rule ids that block, in rule order. Empty for a hold or an error.
    pub blocking_rules: Vec<String>,
}

impl From<GateError> for Refusal {
    fn from(error: GateError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            blocking_rules: Vec::new(),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Refusal {}
