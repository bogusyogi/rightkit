//! Evaluation of task completion predicates (DoneWhen).
//!
//! A task's `done_when_predicates` are weighted boolean conditions. A task is
//! "done" when the satisfied weight fraction crosses a threshold. Predicates are
//! evaluated against the worker's output + a small evaluation context.

use std::sync::LazyLock;

use regex::Regex;
use rightkit_agent_engine_protocol::{CompletionPredicateResult, DoneWhenPredicate};

// Both predicates search the output for "failed"/"error". A summary that counts none of them must
// still pass, so recognised zero counts are removed first. Nothing else changes: with any nonzero
// count in the output, nothing is removed.

/// `0 failed` where a summary puts it, and ending as a summary does: `10 failed`, `1.0 failed`,
/// `:0 failed`, `shard 0 failed` and `0 failed to parse` stay failures.
static ZERO_COUNT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?m)(^|[;,(|\[\]]|\.[ \t]|\b(?:found|with|passed(?: and)?))[ \t]*0 (?:(?:tests )?failed|errors|failures|error\(s\))([;,.)|\]]|[ \t]+(?:in|out of)\b|[ \t\r]*$)",
    )
    .expect("static regex")
});

/// The same count written `Failed: 0`. It must also end there: `write failed: 0 bytes` stays.
static ZERO_LABEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?m)(^|[;,.|-][ \t]+|\()[ \t]*(?:failed|failures|errors):[ \t]+0([,;|)]|\.?[ \t\r]*$)",
    )
    .expect("static regex")
});

/// Any count of one or more, or a failed run that prints none (go, a killed compiler).
static SOME_COUNT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b[1-9][0-9]*(?:,[0-9]{3})* (?:tests? )?(?:previous )?(?:failed|failures?|errors?)\b|\b(?:failed|failures?|errors?):[ \t]*0*[1-9]|(?m:^[ \t]*(?:--- fail|fail\b|error: could not compile))",
    )
    .expect("static regex")
});

/// `Failures: 2` or `Errors: 2` in a summary, which "tests pass" refuses too.
static SOME_LABEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)\b(?:failures|errors):[ \t]*0*[1-9][0-9]*(?:[,;|)]|\.?[ \t\r]*$)")
        .expect("static regex")
});

/// `out` without its zero counts, or unchanged when it also counts something.
fn without_zero_counts(out: &str) -> String {
    let mut text = out.to_string();
    if SOME_COUNT.is_match(out) {
        return text;
    }
    // Neighbouring counts share a delimiter, so one pass can leave every second one.
    loop {
        let counts = ZERO_COUNT.replace_all(&text, "${1}${2}");
        let next = ZERO_LABEL.replace_all(&counts, "${1}${2}").into_owned();
        if next == text {
            return text;
        }
        text = next;
    }
}

/// Context available to predicate evaluation.
pub struct PredicateContext<'a> {
    /// The worker's output text.
    pub output: &'a str,
    /// Whether the worker reported success.
    pub success: bool,
    /// Optional shell exit code if the task ran a command.
    pub exit_code: Option<i32>,
}

/// Evaluates DoneWhen predicates against a context.
pub struct PredicateEvaluator;

impl PredicateEvaluator {
    /// Evaluate a single predicate string against the context.
    /// Supported predicate forms (heuristic, extensible):
    ///   - "tests pass" / "tests_pass" → success && output mentions passing tests, no "FAILED"
    ///   - "exit 0" / "exit_zero" → exit_code == Some(0) or (success when no code)
    ///   - `contains:<substr>` → output contains substr (case-insensitive)
    ///   - "no_errors" → output has no "error"/"panic"/"failed"
    ///   - "compiles" → output mentions "Finished"/"compiled" and not "error["
    ///   - anything else → satisfied = success (fallback: trust worker success)
    pub fn evaluate_one(predicate: &str, ctx: &PredicateContext) -> bool {
        let p = predicate.trim().to_lowercase();
        let out = ctx.output.to_lowercase();
        if let Some(needle) = p.strip_prefix("contains:") {
            return out.contains(needle.trim());
        }
        let failures = without_zero_counts(&out);
        match p.as_str() {
            "tests pass" | "tests_pass" | "tests passing" => {
                ctx.success
                    && !failures.contains("failed")
                    && !failures.contains("error[")
                    && !SOME_LABEL.is_match(&out)
            }
            "exit 0" | "exit_zero" | "exit code 0" => {
                ctx.exit_code.map(|c| c == 0).unwrap_or(ctx.success)
            }
            "no_errors" | "no errors" => {
                !failures.contains("error")
                    && !failures.contains("panic")
                    && !failures.contains("failed")
            }
            "compiles" | "builds" => {
                (out.contains("finished") || out.contains("compiled")) && !out.contains("error[")
            }
            "has_citations" | "cites_evidence" => has_citation(ctx.output),
            _ => ctx.success,
        }
    }

    /// Evaluate all predicates, returning per-predicate results.
    pub fn evaluate_all(
        predicates: &[DoneWhenPredicate],
        ctx: &PredicateContext,
    ) -> Vec<CompletionPredicateResult> {
        predicates
            .iter()
            .map(|dp| CompletionPredicateResult {
                predicate: dp.predicate.clone(),
                weight: dp.weight,
                satisfied: Self::evaluate_one(&dp.predicate, ctx),
            })
            .collect()
    }

    /// Returns the satisfied-weight fraction (0.0-1.0). If no predicates, returns
    /// 1.0 when the worker succeeded (free-text done_when → trust success), else 0.0.
    pub fn satisfied_fraction(
        results: &[CompletionPredicateResult],
        fallback_success: bool,
    ) -> f64 {
        if results.is_empty() {
            return if fallback_success { 1.0 } else { 0.0 };
        }
        let total: f64 = results.iter().map(|r| r.weight).sum();
        if total <= 0.0 {
            return if fallback_success { 1.0 } else { 0.0 };
        }
        let satisfied: f64 = results
            .iter()
            .filter(|r| r.satisfied)
            .map(|r| r.weight)
            .sum();
        satisfied / total
    }

    /// Whether the task should be considered Done given a completion threshold (default 1.0 = all).
    pub fn is_done(
        results: &[CompletionPredicateResult],
        fallback_success: bool,
        threshold: f64,
    ) -> bool {
        Self::satisfied_fraction(results, fallback_success) >= threshold
    }
}

/// True if the output contains at least one evidence citation: a URL, or a
/// `path.ext:line` / `path/seg:line` file:line marker.
fn has_citation(output: &str) -> bool {
    if output.contains("http://") || output.contains("https://") {
        return true;
    }
    output
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == '`')
        .any(|tok| {
            tok.rsplit_once(':').is_some_and(|(path, rest)| {
                !path.is_empty()
                    && rest.chars().next().is_some_and(|c| c.is_ascii_digit())
                    && (path.contains('.') || path.contains('/') || path.contains('\\'))
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx<'a>(output: &'a str, success: bool) -> PredicateContext<'a> {
        PredicateContext {
            output,
            success,
            exit_code: None,
        }
    }

    #[test]
    fn contains_predicate() {
        assert!(PredicateEvaluator::evaluate_one(
            "contains:hello",
            &ctx("say hello world", true)
        ));
        assert!(!PredicateEvaluator::evaluate_one(
            "contains:bye",
            &ctx("say hello world", true)
        ));
    }

    #[test]
    fn tests_pass_predicate() {
        assert!(PredicateEvaluator::evaluate_one(
            "tests pass",
            &ctx("3 passed", true)
        ));
        assert!(!PredicateEvaluator::evaluate_one(
            "tests pass",
            &ctx("1 FAILED", true)
        ));
    }

    #[test]
    fn weighted_fraction() {
        let preds = vec![
            DoneWhenPredicate {
                predicate: "contains:a".into(),
                weight: 3.0,
            },
            DoneWhenPredicate {
                predicate: "contains:z".into(),
                weight: 1.0,
            },
        ];
        let results = PredicateEvaluator::evaluate_all(&preds, &ctx("a", true));
        assert_eq!(PredicateEvaluator::satisfied_fraction(&results, true), 0.75);
        assert!(!PredicateEvaluator::is_done(&results, true, 1.0));
        assert!(PredicateEvaluator::is_done(&results, true, 0.7));
    }

    #[test]
    fn empty_predicates_trust_success() {
        assert!(PredicateEvaluator::is_done(&[], true, 1.0));
        assert!(!PredicateEvaluator::is_done(&[], false, 1.0));
    }

    #[test]
    fn exit_code_predicate() {
        let mut ctx_with_code = PredicateContext {
            output: "",
            success: true,
            exit_code: Some(0),
        };
        assert!(PredicateEvaluator::evaluate_one("exit 0", &ctx_with_code));

        ctx_with_code.exit_code = Some(1);
        assert!(!PredicateEvaluator::evaluate_one("exit 0", &ctx_with_code));
    }

    #[test]
    fn no_errors_predicate() {
        assert!(PredicateEvaluator::evaluate_one(
            "no_errors",
            &ctx("all passed", true)
        ));
        assert!(!PredicateEvaluator::evaluate_one(
            "no_errors",
            &ctx("error: something", true)
        ));
        assert!(!PredicateEvaluator::evaluate_one(
            "no_errors",
            &ctx("panic!", true)
        ));
    }

    #[test]
    fn a_count_of_no_failures_is_a_pass() {
        for output in [
            "test result: ok. 12 passed; 0 failed; 0 ignored",
            "12 passed, 0 failed in 1.2s",
            "Found 0 errors.",
            "0 errors, 2 warnings",
            "    0 Error(s)",
            "100% tests passed, 0 tests failed out of 12",
            "0 tests failed",
            "Failed: 0",
            "12 passed; 0 failed; 0 errors",
            "5 runs, 9 assertions, 0 failures, 0 errors, 0 skips",
            "Tests run: 5, Failures: 0, Errors: 0",
            "Passed!  - Failed:     0, Passed:    12",
        ] {
            for predicate in ["tests pass", "no_errors"] {
                assert!(
                    PredicateEvaluator::evaluate_one(predicate, &ctx(output, true)),
                    "{predicate}: {output}"
                );
            }
        }
        for output in [
            "2 passed; 10 failed",
            "shard 0 failed",
            "release 1.0 failed",
            "0 failed; 1 failed",
            "bind 127.0.0.1:0 failed: address in use",
            "3 errors and 0 failed",
            "2 passed, 0 failed, 3 errors",
            "Tests run: 5, Failures: 0, Errors: 2",
            "write failed: 0 bytes written",
            "Failed: 10",
            "5 passed; 0 failed\ncould not compile `b` (lib) due to 2 previous errors",
            "port: 0 failed: address in use",
            "0 failed to parse",
            "5 passed; 0 failed;\n--- FAIL: TestX\nFAIL",
            "5 passed; 0 failed;\nerror: could not compile `b` (lib)",
        ] {
            for predicate in ["tests pass", "no_errors"] {
                assert!(
                    !PredicateEvaluator::evaluate_one(predicate, &ctx(output, true)),
                    "{predicate}: {output}"
                );
            }
        }
        for output in ["10 errors", "5 runs, 3 failures, 0 errors, 0 skips"] {
            assert!(!PredicateEvaluator::evaluate_one(
                "no_errors",
                &ctx(output, true)
            ));
        }
        // A test name that mentions errors does not fail a passing run.
        assert!(PredicateEvaluator::evaluate_one(
            "tests pass",
            &ctx("\u{2713} shows 2 errors when empty\nTests: 5 passed", true)
        ));
    }

    #[test]
    fn compiles_predicate() {
        assert!(PredicateEvaluator::evaluate_one(
            "compiles",
            &ctx("Finished release", true)
        ));
        assert!(!PredicateEvaluator::evaluate_one(
            "compiles",
            &ctx("error[E0425]", true)
        ));
    }

    #[test]
    fn has_citations_predicate() {
        assert!(PredicateEvaluator::evaluate_one(
            "has_citations",
            &ctx("the bug is at src/foo.rs:42 in parse()", true)
        ));
        assert!(PredicateEvaluator::evaluate_one(
            "has_citations",
            &ctx("per https://example.com/spec it must", true)
        ));
        assert!(!PredicateEvaluator::evaluate_one(
            "has_citations",
            &ctx("I think this is probably fine", true)
        ));
    }

    #[test]
    fn fallback_to_success() {
        assert!(PredicateEvaluator::evaluate_one(
            "some_unknown_predicate",
            &ctx("", true)
        ));
        assert!(!PredicateEvaluator::evaluate_one(
            "some_unknown_predicate",
            &ctx("", false)
        ));
    }
}
