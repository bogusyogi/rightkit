//! What a model may ask a person for: the closed set of request kinds and field types, and the
//! bounds on the fields, the purpose and the lifetime.

use serde_json::{json, Value};

const KINDS: [&str; 4] = [
    "question",
    "structured-input",
    "artifact-input",
    "manual-action",
];
const FIELD_TYPES: [&str; 7] = [
    "text",
    "number",
    "boolean",
    "date",
    "date-time",
    "choice",
    "file",
];
const FIELDS_MAX: usize = 8;
const PURPOSE_MAX: usize = 400;
const TTL_MAX_MS: u64 = 7 * 24 * 3600 * 1000;

/// The human-request params (`kind`, `purpose`, `schema`, `expiresInMs`, `stepId`) for a model's
/// arguments, or the reason they are refused. File answers are restricted evidence.
pub fn model_request_params(args: &Value, default_ttl_ms: u64) -> Result<Value, String> {
    let kind = args.get("kind").and_then(Value::as_str).unwrap_or_default();
    if !KINDS.contains(&kind) {
        return Err(
            "kind must be question, structured-input, artifact-input or manual-action".to_string(),
        );
    }
    let purpose = args
        .get("purpose")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if purpose.is_empty() || purpose.len() > PURPOSE_MAX {
        return Err(format!("purpose must be 1 to {PURPOSE_MAX} bytes"));
    }
    let listed = args
        .get("fields")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if listed.len() > FIELDS_MAX {
        return Err(format!("at most {FIELDS_MAX} fields"));
    }
    let mut fields = Vec::new();
    for field in &listed {
        let name = field
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let label = field
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or(name)
            .trim();
        let field_type = field.get("type").and_then(Value::as_str).unwrap_or("text");
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            || label.is_empty()
            || label.len() > 200
            || !FIELD_TYPES.contains(&field_type)
        {
            return Err(
                "each field needs a name of letters, digits, _ or -, a label and a known type"
                    .to_string(),
            );
        }
        let file = field_type == "file";
        let choices = field.get("choices").cloned().unwrap_or_else(|| json!([]));
        fields.push(json!({
            "name": name,
            "label": label,
            "field_type": field_type,
            "required": field.get("required").and_then(Value::as_bool).unwrap_or(true),
            "visibility": if file { "restricted_evidence" } else { "agent_allowed" },
            "retention": if file { "evidence" } else { "until-task-end" },
            "choices": choices,
        }));
    }
    if kind == "artifact-input" && !fields.iter().any(|f| f["field_type"] == "file") {
        return Err("artifact-input needs at least one file field".to_string());
    }
    if fields.is_empty() {
        fields.push(json!({
            "name": "answer",
            "label": "Answer",
            "field_type": "text",
            "required": true,
            "visibility": "agent_allowed",
            "retention": "until-task-end",
            "choices": [],
        }));
    }
    let ttl = args
        .get("expiresInMs")
        .and_then(Value::as_u64)
        .unwrap_or(default_ttl_ms)
        .min(TTL_MAX_MS);
    let sequence = args
        .get("stepId")
        .and_then(Value::as_str)
        .unwrap_or("step-1");
    Ok(json!({
        "kind": kind,
        "purpose": purpose,
        "schema": {
            "schema_id": format!("model.{kind}"),
            "version": 1,
            "fields": fields,
        },
        "expiresInMs": ttl,
        "stepId": sequence,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_kind_or_field_type_is_refused() {
        assert!(model_request_params(&json!({ "kind": "approval", "purpose": "x" }), 1).is_err());
        let args = json!({
            "kind": "question",
            "purpose": "x",
            "fields": [{ "name": "p", "type": "password" }],
        });
        assert!(model_request_params(&args, 1).is_err());
    }

    #[test]
    fn a_bare_question_gets_one_answer_field_and_a_bounded_lifetime() {
        let args = json!({ "kind": "question", "purpose": "x", "expiresInMs": u64::MAX });
        let params = model_request_params(&args, 1);
        assert!(matches!(params, Ok(p)
            if p["schema"]["fields"][0]["name"] == "answer" && p["expiresInMs"] == TTL_MAX_MS));
    }
}
