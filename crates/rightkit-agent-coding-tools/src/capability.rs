//! What a tool looks like to a model: its descriptor and schema rules.

use serde::Serialize;


#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityDescriptor {
    pub id: String,
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    pub schema_digest: String,
    pub read_only: bool,
    pub availability: String,
}

pub fn capability_schema_digest(input_schema: &serde_json::Value) -> String {
    let bytes = serde_json::to_vec(input_schema).unwrap_or_default();
    rightkit_fs::digest::sha256_bytes(&bytes)
}

/// Strict validators reject `oneOf`/`anyOf` lists of string `const`s, so such a
/// list is sent as `{"type": "string", "enum": [...]}` (description kept).
/// Walks `properties` and `items`; every other shape is left as it is.
pub fn enum_for_strict_validators(mut schema: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    let Some(object) = schema.as_object_mut() else {
        return schema;
    };
    for key in ["oneOf", "anyOf"] {
        let consts: Option<Vec<Value>> =
            object
                .get(key)
                .and_then(Value::as_array)
                .and_then(|variants| {
                    if variants.is_empty() {
                        return None;
                    }
                    variants
                        .iter()
                        .map(|variant| {
                            let variant = variant.as_object()?;
                            let value = variant.get("const").filter(|v| v.is_string())?;
                            let only_known = variant.keys().all(|k| {
                                matches!(k.as_str(), "const" | "type" | "title" | "description")
                            });
                            let type_ok = variant.get("type").is_none_or(|t| t == "string");
                            (only_known && type_ok).then(|| value.clone())
                        })
                        .collect()
                });
        if let Some(values) = consts {
            object.remove(key);
            object.insert("type".into(), Value::String("string".into()));
            object.insert("enum".into(), Value::Array(values));
            break;
        }
    }
    if let Some(Value::Object(properties)) = object.get_mut("properties") {
        for value in properties.values_mut() {
            *value = enum_for_strict_validators(value.take());
        }
    }
    if let Some(items) = object.get_mut("items") {
        *items = enum_for_strict_validators(items.take());
    }
    schema
}
