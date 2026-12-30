//! Checks that the contract's component schemas agree with the Rust types and handlers they
//! describe (rightkit#2232, rightkit#2238; orthic#36 proposal 115).

use serde_json::{json, Map, Value};

/// The component schema `name` as `GET /api/openapi.json` publishes it.
pub(crate) fn component(name: &str) -> Value {
    let document = super::openapi_document(super::daemon_api_endpoints());
    document["components"]["schemas"][name].clone()
}

fn resolve(schema: &Value) -> Value {
    match schema.get("$ref").and_then(Value::as_str) {
        Some(reference) => component(
            reference
                .strip_prefix("#/components/schemas/")
                .expect("a component reference"),
        ),
        None => schema.clone(),
    }
}

/// Where `value` breaks `schema`'s `required`, `properties` and `additionalProperties: false`,
/// following `$ref`s into nested objects and array items. Types are not checked.
pub(crate) fn object_violations(schema: &Value, value: &Value, at: &str) -> Vec<String> {
    let schema = resolve(schema);
    let mut found = Vec::new();
    if let Some(items) = schema.get("items") {
        if let Some(array) = value.as_array() {
            for (index, item) in array.iter().enumerate() {
                found.extend(object_violations(items, item, &format!("{at}[{index}]")));
            }
        }
        return found;
    }
    let (Some(properties), Some(object)) = (
        schema.get("properties").and_then(Value::as_object),
        value.as_object(),
    ) else {
        return found;
    };
    for name in schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !object.contains_key(name) {
            found.push(format!("{at}.{name}: required by the contract, absent"));
        }
    }
    let closed = schema.get("additionalProperties") == Some(&Value::Bool(false));
    for (name, field) in object {
        match properties.get(name) {
            Some(property) => {
                found.extend(object_violations(property, field, &format!("{at}.{name}")))
            }
            None if closed => found.push(format!(
                "{at}.{name}: sent, but the contract does not allow it"
            )),
            None => {}
        }
    }
    found
}

/// A value of the schema's declared type, enough for serde to accept the field.
pub(crate) fn sample(schema: &Value) -> Value {
    let schema = resolve(schema);
    let kind = match &schema["type"] {
        Value::Array(kinds) => kinds
            .iter()
            .find(|kind| *kind != "null")
            .cloned()
            .unwrap_or(Value::Null),
        other => other.clone(),
    };
    match kind.as_str() {
        Some("string") => json!("x"),
        Some("integer") => json!(1),
        Some("number") => json!(1.0),
        Some("boolean") => json!(true),
        Some("array") => json!([]),
        Some("object") => Value::Object(required_only(&schema)),
        _ => Value::Null,
    }
}

/// An object holding exactly the schema's `required` fields, each with a sample value.
fn required_only(schema: &Value) -> Map<String, Value> {
    let mut object = Map::new();
    for name in schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        object.insert(name.to_string(), sample(&schema["properties"][name]));
    }
    object
}

/// For a component that describes request input of type `T`: an object of only its `required`
/// fields deserializes (the contract asks no more than serde needs), and dropping any one of them
/// fails (the contract marks nothing required that serde defaults).
fn required_fields_match_serde<T: serde::de::DeserializeOwned>(name: &str) -> Vec<String> {
    let schema = component(name);
    let minimal = required_only(&schema);
    let mut found = Vec::new();
    if let Err(error) = serde_json::from_value::<T>(Value::Object(minimal.clone())) {
        found.push(format!(
            "{name}: an object of only its required fields is refused: {error}"
        ));
    }
    for field in minimal.keys() {
        let mut without = minimal.clone();
        without.remove(field);
        if serde_json::from_value::<T>(Value::Object(without)).is_ok() {
            found.push(format!(
                "{name}.{field}: the contract requires it, but the type accepts input without it"
            ));
        }
    }
    found
}

#[test]
fn bot_package_schemas_require_what_deserialization_requires() {
    use rightkit_workflow::control_plane::import_export::{
        AuthorityFreeBotPackage, PausedBotSchedule,
    };
    let mut found = required_fields_match_serde::<PausedBotSchedule>("PausedBotSchedule");
    found.extend(required_fields_match_serde::<AuthorityFreeBotPackage>(
        "AuthorityFreeBotPackage",
    ));
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn exported_paused_schedules_still_carry_all_five_fields() {
    // The relaxed `required` list is about input; output keeps every field (rightkit#2232).
    let schedule: rightkit_workflow::control_plane::import_export::PausedBotSchedule =
        serde_json::from_value(json!({"id": "s1", "kind": "cron"})).expect("minimal schedule");
    let sent = serde_json::to_value(&schedule).expect("serializes");
    let keys: Vec<&str> = sent
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for field in ["id", "kind", "expression", "atUnixMs", "paused"] {
        assert!(keys.contains(&field), "export omits {field}: {sent}");
    }
    assert!(object_violations(&component("PausedBotSchedule"), &sent, "schedule").is_empty());
}

#[test]
fn the_checker_reports_missing_and_unknown_fields() {
    let schema = json!({
        "type": "object",
        "required": ["a"],
        "properties": {"a": {"type": "string"}},
        "additionalProperties": false
    });
    assert_eq!(
        object_violations(&schema, &json!({"b": 1}), "v"),
        [
            "v.a: required by the contract, absent".to_string(),
            "v.b: sent, but the contract does not allow it".to_string()
        ]
    );
}
