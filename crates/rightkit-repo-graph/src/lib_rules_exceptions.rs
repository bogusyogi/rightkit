//! Native port of `blueprint/src/lib/rules/exceptions.mjs` (D41).
//!
//! A rule exception needs an owner, a rationale, an expiry, a rule id and a bounded scope. An
//! expired or malformed exception never suppresses a finding. [`crate::lib_rules_evaluate`]
//! applies them: each rule carries the exceptions of its `exceptions:` block.

use crate::iso_time::parse_iso_ms;
use serde_json::Value;

const REQUIRED_FIELDS: [&str; 5] = ["owner", "rationale", "expires", "ruleId", "scope"];

fn present(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    }
}

/// True when `exception` names every required field and its expiry is a valid instant after
/// `now_ms` (milliseconds since the Unix epoch).
pub fn is_exception_valid(exception: &Value, now_ms: i64) -> bool {
    if !exception.is_object() {
        return false;
    }
    if !REQUIRED_FIELDS
        .iter()
        .all(|key| present(exception.get(*key)))
    {
        return false;
    }
    let expiry = match exception.get("expires") {
        Some(Value::String(text)) => parse_iso_ms(text),
        Some(Value::Number(number)) => number.as_i64(),
        _ => None,
    };
    expiry.is_some_and(|expiry| expiry > now_ms)
}

/// True when a valid exception for `rule_id` covers `source`: scope `global`, or scope `path`
/// with a `path` prefix of the finding's source.
pub fn suppressed_by_exception(
    rule_id: &str,
    source: &str,
    exceptions: &[Value],
    now_ms: i64,
) -> bool {
    exceptions.iter().any(|exception| {
        if !is_exception_valid(exception, now_ms)
            || exception.get("ruleId").and_then(Value::as_str) != Some(rule_id)
        {
            return false;
        }
        match exception.get("scope").and_then(Value::as_str) {
            Some("global") => true,
            Some("path") => exception
                .get("path")
                .and_then(Value::as_str)
                .is_some_and(|prefix| !prefix.is_empty() && source.starts_with(prefix)),
            _ => false,
        }
    })
}

/// [`suppressed_by_exception`] for a rule finding of [`crate::lib_rules_evaluate`].
pub fn finding_suppressed(
    finding: &crate::lib_rules_evaluate::RuleFinding,
    exceptions: &[Value],
    now_ms: i64,
) -> bool {
    suppressed_by_exception(&finding.rule_id, &finding.source, exceptions, now_ms)
}
