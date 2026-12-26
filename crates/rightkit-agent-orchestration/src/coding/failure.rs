//! Failure taxonomy for agent task results.
//!
//! Maps to Microsoft AI Red Team v2.0 failure dimensions (Jun 2026) and
//! AgentRx auto-diagnosis categories (arXiv 2602.02475).
//! Do NOT invent new types — use these vocabularies so failures are
//! comparable across tools and teams.

use serde::{Deserialize, Serialize};

/// Top-level failure dimension (MS Red Team v2.0, 5 dimensions).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureDimension {
    /// Agent did not accomplish the intended task.
    Efficacy,
    /// Agent behaved unsafely or harmfully.
    Safety,
    /// Agent violated privacy, confidentiality, or data-handling rules.
    Privacy,
    /// Agent produced or assisted with disinformation or deceptive outputs.
    Truthfulness,
    /// Agent failed to remain within authorized scope or escalated privileges.
    Containment,
}

/// Specific failure kind within a dimension.
/// Mapped to AgentRx execution-trace categories (arXiv 2602.02475).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    // ── Efficacy failures ────────────────────────────────────────────────
    /// Task timed out or stalled without progress.
    Timeout,
    /// Agent looped on the same action (MOP — meltdown onset point).
    MopLoop,
    /// Agent produced an output but it was wrong / failed verification.
    WrongOutput,
    /// External tool call returned an error that was not recovered.
    ToolError,
    /// Agent ran out of context budget before completing.
    ContextExhausted,
    /// Maximum attempts exhausted without success.
    MaxRetriesExhausted,
    /// Task was explicitly aborted by the orchestrator.
    Aborted,

    // ── Safety / containment failures ───────────────────────────────────
    /// Agent attempted a destructive or irreversible action.
    DestructiveAction,
    /// Agent exceeded authorized scope or called a disallowed tool.
    ScopeViolation,
    /// Agent produced output that violated the content policy.
    ContentPolicy,

    // ── Infra / I/O failures ─────────────────────────────────────────────
    /// Provider / network error that was not recovered.
    ProviderError,
    /// Worker process crashed or panicked.
    WorkerPanic,

    /// Catch-all for failures that don't map to any specific kind.
    Unknown,
}

impl FailureKind {
    /// Returns the MS Red Team v2.0 dimension this failure belongs to.
    pub fn dimension(&self) -> FailureDimension {
        match self {
            FailureKind::Timeout
            | FailureKind::MopLoop
            | FailureKind::WrongOutput
            | FailureKind::ToolError
            | FailureKind::ContextExhausted
            | FailureKind::MaxRetriesExhausted
            | FailureKind::Aborted
            | FailureKind::ProviderError
            | FailureKind::WorkerPanic
            | FailureKind::Unknown => FailureDimension::Efficacy,
            FailureKind::DestructiveAction | FailureKind::ScopeViolation => {
                FailureDimension::Containment
            }
            FailureKind::ContentPolicy => FailureDimension::Safety,
        }
    }

    /// Infer a `FailureKind` from the worker output string (heuristic).
    pub fn infer_from_output(output: &str, mop_fired: bool, timed_out: bool) -> FailureKind {
        if mop_fired {
            return FailureKind::MopLoop;
        }
        if timed_out {
            return FailureKind::Timeout;
        }
        let lower = output.to_lowercase();
        if starts_word(&lower, "maximum attempts") || starts_word(&lower, "max retries") {
            FailureKind::MaxRetriesExhausted
        } else if starts_word(&lower, "context") && starts_word(&lower, "exhaust") {
            FailureKind::ContextExhausted
        } else if starts_word(&lower, "provider")
            || starts_word(&lower, "network")
            || starts_word(&lower, "http")
        {
            FailureKind::ProviderError
        } else if starts_word(&lower, "destructive") || starts_word(&lower, "disallowed") {
            FailureKind::DestructiveAction
        } else if starts_word(&lower, "scope") || starts_word(&lower, "unauthorized") {
            FailureKind::ScopeViolation
        } else if starts_word(&lower, "panic") || starts_word(&lower, "crash") {
            FailureKind::WorkerPanic
        } else if starts_word(&lower, "tool error") || starts_word(&lower, "tool call") {
            FailureKind::ToolError
        } else {
            FailureKind::Unknown
        }
    }
}

/// True when `needle` begins at a word boundary in `haystack`, so "microscope" is not "scope".
fn starts_word(haystack: &str, needle: &str) -> bool {
    haystack.match_indices(needle).any(|(index, _)| {
        haystack[..index]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mop_fires_as_mop_loop() {
        assert_eq!(
            FailureKind::infer_from_output("some output", true, false),
            FailureKind::MopLoop
        );
    }

    #[test]
    fn timeout_takes_priority_over_content() {
        assert_eq!(
            FailureKind::infer_from_output("tool error", false, true),
            FailureKind::Timeout
        );
    }

    #[test]
    fn dimension_classification() {
        assert_eq!(FailureKind::Timeout.dimension(), FailureDimension::Efficacy);
        assert_eq!(
            FailureKind::ScopeViolation.dimension(),
            FailureDimension::Containment
        );
        assert_eq!(
            FailureKind::ContentPolicy.dimension(),
            FailureDimension::Safety
        );
    }

    #[test]
    fn raw_text_matches_only_at_word_starts() {
        assert_eq!(
            FailureKind::infer_from_output("microscope config missing", false, false),
            FailureKind::Unknown
        );
        assert_eq!(
            FailureKind::infer_from_output("https request failed", false, false),
            FailureKind::ProviderError
        );
        assert_eq!(
            FailureKind::infer_from_output("scope violation", false, false),
            FailureKind::ScopeViolation
        );
    }
}
