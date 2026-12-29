//! Native port of `blueprint/src/graph/conformance-verifier.mjs`.
//!
//! A deterministic, reviewable semantic conformance check. An assertion describes the meaning of
//! public facts (a node or an edge and its semantic fields), never SQLite rows or a provider's
//! private serialization, so positive, negative and ambiguity cases survive storage refactors.
//! Generations and fixtures are JSON documents; a `where` key is a dotted path and its value
//! either a literal or one of `$exists`, `$includes`, `$containsAll` and `$matches`.

use crate::api::BlueprintError;
use serde_json::{json, Map, Value};

fn invalid(message: impl Into<String>) -> BlueprintError {
    BlueprintError::new("conformance_invalid", message)
}

fn get_path<'a>(record: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = record;
    for segment in path.split('.') {
        current = match current {
            Value::Object(map) => map.get(segment)?,
            Value::Array(items) => items.get(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    }
}

fn same_primitive(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(_) | Value::Object(_), _) | (_, Value::Array(_) | Value::Object(_)) => false,
        _ => left == right,
    }
}

fn as_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(_)) => String::new(),
        Some(Value::Object(_)) => "[object Object]".to_string(),
        Some(other) => other.to_string(),
    }
}

fn matches_expected(actual: Option<&Value>, expected: &Value) -> Result<bool, BlueprintError> {
    if let Value::Object(operators) = expected {
        if let Some(wanted) = operators.get("$exists") {
            let present = actual.is_some_and(|value| !value.is_null());
            return Ok(if truthy(Some(wanted)) {
                present
            } else {
                !present
            });
        }
        if let Some(item) = operators.get("$includes") {
            return Ok(actual.and_then(Value::as_array).is_some_and(|items| {
                items
                    .iter()
                    .any(|candidate| same_primitive(candidate, item))
            }));
        }
        if let Some(wanted) = operators.get("$containsAll") {
            let wanted = wanted
                .as_array()
                .ok_or_else(|| invalid("$containsAll needs an array"))?;
            return Ok(actual.and_then(Value::as_array).is_some_and(|items| {
                wanted.iter().all(|item| {
                    items
                        .iter()
                        .any(|candidate| same_primitive(candidate, item))
                })
            }));
        }
        if let Some(pattern) = operators.get("$matches") {
            let source = as_text(Some(pattern));
            let regex = regex::Regex::new(&source)
                .map_err(|error| invalid(format!("$matches pattern is invalid: {error}")))?;
            return Ok(regex.is_match(&as_text(actual)));
        }
    }
    Ok(actual.is_some_and(|value| same_primitive(value, expected)))
}

fn matches_where(record: &Value, filter: Option<&Value>) -> Result<bool, BlueprintError> {
    let Some(Value::Object(entries)) = filter else {
        return Ok(true);
    };
    for (path, expected) in entries {
        if !matches_expected(get_path(record, path), expected)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn js_number(value: &Value) -> f64 {
    match value {
        Value::Null => 0.0,
        Value::Bool(flag) => f64::from(u8::from(*flag)),
        Value::Number(number) => number.as_f64().unwrap_or(f64::NAN),
        Value::String(text) if text.trim().is_empty() => 0.0,
        Value::String(text) => text.trim().parse().unwrap_or(f64::NAN),
        _ => f64::NAN,
    }
}

fn provider_versions(generation: &Value) -> Vec<Value> {
    generation
        .get("manifest")
        .and_then(|manifest| manifest.get("providerComposition"))
        .and_then(|composition| composition.get("layers"))
        .and_then(Value::as_array)
        .map(|layers| {
            layers
                .iter()
                .map(|layer| {
                    let field = |key: &str| layer.get(key).cloned().unwrap_or(Value::Null);
                    json!({
                        "id": layer.get("id"), "version": field("version"),
                        "precisionTier": field("precisionTier"), "state": field("state"),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn count_pass(matched: usize, assertion_type: &str, count: Option<&Value>) -> bool {
    if assertion_type.ends_with("_absent") {
        return matched == 0;
    }
    if let Some(exactly) = count.and_then(|count| count.get("exactly")) {
        return matched as f64 == js_number(exactly);
    }
    let at_least = count
        .and_then(|count| count.get("atLeast"))
        .filter(|value| !value.is_null())
        .map_or(1.0, js_number);
    matched as f64 >= at_least
}

fn explain(
    id: &str,
    assertion_type: &str,
    count: Option<&Value>,
    filter: Option<&Value>,
    matched: usize,
) -> String {
    let expectation = if assertion_type.ends_with("_absent") {
        "no matching facts".to_string()
    } else if let Some(exactly) = count.and_then(|count| count.get("exactly")) {
        format!("exactly {} matching fact(s)", as_text(Some(exactly)))
    } else {
        let at_least = count
            .and_then(|count| count.get("atLeast"))
            .filter(|value| !value.is_null());
        format!(
            "at least {} matching fact(s)",
            at_least.map_or("1".to_string(), |value| as_text(Some(value)))
        )
    };
    let where_text = filter
        .filter(|value| !value.is_null())
        .map_or("{}".to_string(), Value::to_string);
    format!("{id}: expected {expectation}, observed {matched}; where={where_text}")
}

/// `verifySemanticConformance(generation, fixture)`: a `BlueprintSemanticConformanceReport` with
/// `status` `passed` or `failed`, one result per assertion and the failure explanations. Fails
/// with `conformance_invalid` for a generation without `nodes` and `edges`, an assertion
/// without an `id`, an unknown assertion type or an invalid `$matches` pattern.
pub fn verify_semantic_conformance(
    generation: &Value,
    fixture: &Value,
) -> Result<Value, BlueprintError> {
    let (Some(nodes), Some(edges)) = (
        generation.get("nodes").and_then(Value::as_array),
        generation.get("edges").and_then(Value::as_array),
    ) else {
        return Err(invalid(
            "semantic conformance requires a generation with nodes and edges",
        ));
    };
    let empty = Vec::new();
    let assertions = fixture
        .get("assertions")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let mut results: Vec<Value> = Vec::with_capacity(assertions.len());
    let mut failures: Vec<String> = Vec::new();
    for (index, assertion) in assertions.iter().enumerate() {
        let id = match assertion.get("id") {
            Some(Value::String(text)) if !text.is_empty() => text.as_str(),
            _ => {
                return Err(invalid(format!(
                    "semantic conformance assertion {index} is missing id"
                )))
            }
        };
        let assertion_type = assertion
            .get("type")
            .filter(|value| !value.is_null())
            .map(|value| as_text(Some(value)))
            .unwrap_or_default();
        let source = if assertion_type.contains("node") {
            nodes
        } else if assertion_type.contains("edge") {
            edges
        } else {
            return Err(invalid(format!(
                "unknown semantic conformance assertion type: {assertion_type}"
            )));
        };
        let filter = assertion.get("where");
        let mut matches: Vec<&Value> = Vec::new();
        for record in source {
            if matches_where(record, filter)? {
                matches.push(record);
            }
        }
        let count = assertion.get("count");
        let passed = count_pass(matches.len(), &assertion_type, count);
        let failure = if passed {
            None
        } else {
            let text = explain(id, &assertion_type, count, filter, matches.len());
            failures.push(text.clone());
            Some(text)
        };
        results.push(json!({
            "id": id,
            "type": assertion_type,
            "description": assertion.get("description").cloned().unwrap_or(Value::Null),
            "passed": passed,
            "matched": matches.len(),
            "sampleIds": matches
                .iter()
                .take(5)
                .map(|record| record.get("id").cloned().unwrap_or(Value::Null))
                .collect::<Vec<_>>(),
            "failure": failure,
        }));
    }
    let manifest = generation.get("manifest").unwrap_or(&Value::Null);
    let mut report = Map::new();
    report.insert("schemaVersion".into(), json!(1));
    report.insert("kind".into(), json!("BlueprintSemanticConformanceReport"));
    report.insert(
        "fixture".into(),
        fixture
            .get("name")
            .filter(|value| !value.is_null())
            .cloned()
            .unwrap_or_else(|| json!("unnamed")),
    );
    report.insert(
        "status".into(),
        json!(if failures.is_empty() {
            "passed"
        } else {
            "failed"
        }),
    );
    report.insert(
        "generationId".into(),
        manifest.get("generationId").cloned().unwrap_or(Value::Null),
    );
    report.insert(
        "generationSchemaVersion".into(),
        generation
            .get("schemaVersion")
            .filter(|value| !value.is_null())
            .or_else(|| manifest.get("schemaVersion"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    report.insert("providers".into(), json!(provider_versions(generation)));
    report.insert("assertions".into(), json!(results));
    report.insert("failures".into(), json!(failures));
    Ok(Value::Object(report))
}

/// `assertSemanticConformance`: the report when it passed, otherwise
/// `semantic_conformance_failed` with the report as `details`.
pub fn assert_semantic_conformance(
    generation: &Value,
    fixture: &Value,
) -> Result<Value, BlueprintError> {
    let report = verify_semantic_conformance(generation, fixture)?;
    if report.get("status").and_then(Value::as_str) == Some("failed") {
        let listed = report
            .get("failures")
            .and_then(Value::as_array)
            .map(|failures| {
                failures
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let name = report
            .get("fixture")
            .and_then(Value::as_str)
            .unwrap_or("unnamed");
        let mut error = BlueprintError::new(
            "semantic_conformance_failed",
            format!("semantic conformance failed for {name}:\n{listed}"),
        );
        error.details = Some(Box::new(report));
        return Err(error);
    }
    Ok(report)
}
