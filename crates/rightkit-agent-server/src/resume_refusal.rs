//! Why a stored session was not brought back, for the caller that has to say so.
//!
//! `resume_session` answers with the session or nothing. "Nothing" also covers a session that is
//! stored and was refused, which callers used to report as an id that is taken.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

/// Refusals kept; a caller takes its own at once, so more than a few means callers that never ask.
const KEPT: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResumeRefusal {
    /// The stored history failed its integrity check.
    pub(crate) damaged: bool,
    reason: String,
}

impl ResumeRefusal {
    /// The machine code of the refusal in an HTTP error body.
    pub(crate) fn code(&self) -> &'static str {
        if self.damaged {
            "session_damaged"
        } else {
            "session_resume_failed"
        }
    }

    /// What happened, for the person who asked to continue the session.
    pub(crate) fn message(&self, session_id: &str) -> String {
        if self.damaged {
            format!(
                "the stored session {session_id} is damaged and was not resumed: its history no longer matches the checksums written with it ({}). Nothing was run and the stored history was left as it is; start a new session to go on",
                self.reason
            )
        } else {
            format!(
                "the stored session {session_id} was not resumed: {}. Nothing was run",
                self.reason
            )
        }
    }
}

fn refusals() -> MutexGuard<'static, HashMap<String, ResumeRefusal>> {
    static REFUSALS: std::sync::OnceLock<Mutex<HashMap<String, ResumeRefusal>>> =
        std::sync::OnceLock::new();
    REFUSALS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The words of `StorageError::EventChecksum`; the resume path carries errors as text.
fn says_damaged(reason: &str) -> bool {
    reason.contains("is damaged: checksum mismatch")
}

pub(crate) fn note(session_id: &str, reason: impl Into<String>) {
    let reason = reason.into();
    let mut refusals = refusals();
    if refusals.len() >= KEPT {
        refusals.clear();
    }
    refusals.insert(
        session_id.to_string(),
        ResumeRefusal {
            damaged: says_damaged(&reason),
            reason,
        },
    );
}

/// Forget an earlier refusal: the session is being resumed again.
pub(crate) fn clear(session_id: &str) {
    refusals().remove(session_id);
}

/// Why the last resume of `session_id` was refused, once.
pub(crate) fn take(session_id: &str) -> Option<ResumeRefusal> {
    refusals().remove(session_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_checksum_is_reported_as_damage_and_not_as_a_taken_id() {
        let error = rightkit_agent_engine_storage::StorageError::EventChecksum {
            session_id: "s1".to_string(),
            mismatched: vec![7],
            missing: Vec::new(),
        };
        note("refusal-damaged", error.to_string());
        let refusal = take("refusal-damaged").expect("noted");
        assert_eq!(refusal.code(), "session_damaged");
        let text = refusal.message("s1");
        assert!(text.contains("is damaged and was not resumed"), "{text}");
        assert!(!text.contains("taken"), "{text}");
        assert_eq!(take("refusal-damaged"), None, "a refusal is told once");
    }

    #[test]
    fn any_other_refusal_says_its_own_reason() {
        note("refusal-other", "the stored workspace is missing");
        let refusal = take("refusal-other").expect("noted");
        assert_eq!(refusal.code(), "session_resume_failed");
        assert!(refusal
            .message("s2")
            .contains("the stored workspace is missing"));
        note("refusal-cleared", "x");
        clear("refusal-cleared");
        assert_eq!(take("refusal-cleared"), None);
    }
}
