//! The tool definitions and the argument check.
//!
//! The definitions are `schemas/mcp-tools.json` of the RightPass pack, embedded byte for byte and
//! served by `tools/list`. The set of tool names is pinned: a definition file with a tool
//! added, removed or renamed does not load, so a generic HTTP, process, search or approval tool cannot
//! appear by editing data. Each definition is pinned by hash too ([`TOOL_PINS`]): a changed description,
//! input schema or annotation does not load until its pin is changed with it, and `tools/list` carries the
//! hash in each tool's `_meta` so a client can compare it with one it saw before. Arguments are checked against each tool's own `inputSchema` before
//! anything runs: an unknown property, a missing required one or a wrong type is a refusal.

use rightkit_mcp::ToolDescriptor;
use rightkit_vault_agent::wire::{canonical, hex};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::error::VaultMcpError;

const TOOLS_JSON: &str = include_str!("mcp-tools.json");

/// The only tools this server has, in the order of the definition file.
pub const TOOL_NAMES: &[&str] = &[
    "list_services",
    "auth_request",
    "auth_status",
    "service_call",
    "cancel_request",
    "receipt_get",
    "grant_request",
    "grant_list",
    "grant_show",
    "grant_proxy",
    "grant_token",
    "grant_run",
    "grant_fill",
];

/// The SHA-256 of each tool's definition ([`definition_hash`]), in the order of [`TOOL_NAMES`]. Change one
/// only after reading the new definition: it is what a model is told the tool does.
pub const TOOL_PINS: &[(&str, &str)] = &[
    (
        "list_services",
        "0b656690d296cd45890f74a26ff7af837f6359e38f8883c895e9769967ca1f9a",
    ),
    (
        "auth_request",
        "76533964b50d13f7988fb66a51e1e44de94f9fc7e5ce105131dc644b2d477e26",
    ),
    (
        "auth_status",
        "61e2bd0f7ec7e660372b2c75ec1232c6475b7bb4691ffecc327eced1d6105717",
    ),
    (
        "service_call",
        "642caf324e01075bc0c29262ab56bcb1e8fef45691d5bd9ed4535871aafb0ce5",
    ),
    (
        "cancel_request",
        "143a57f367689daa50f7a70571d275afba51a15d4deb1f2dc54b994c8a277848",
    ),
    (
        "receipt_get",
        "7ae25ba6daa83eb8efb29445622e9661ccce6ed09e5f9001bfe56b68b0f0066e",
    ),
    (
        "grant_request",
        "caaeccc6c9b7f02f1deb287e4da4253b5e292c73f5b14b8a35b4e9d5f7239f13",
    ),
    (
        "grant_list",
        "a5e74970fbe780a495cf24a2140020f1bfd96021ef8a3efe11938288ab8efb79",
    ),
    (
        "grant_show",
        "0ddf4d73b3cf5d43a25f02998c3ffcd80527ded2dd4aa361fb8fa198efb0bace",
    ),
    (
        "grant_proxy",
        "301a5da3ef66387e047171b18ddb0ad9fbe27667732f7da677a7aa5d5578aca1",
    ),
    (
        "grant_token",
        "08fda116d0e5b9f74f02c28efa91c9383d757b44af12ddcc9d8769ef2c4cd953",
    ),
    (
        "grant_run",
        "8869bb12993c1f5eef75a97e82a3a6fede686e3ebb0f4752123cca91c223daad",
    ),
    (
        "grant_fill",
        "4b3f13d51ae0dda5917723f71ece66fc352a28c1f8bd5c1096252a16a4a2c146",
    ),
];

/// The `_meta` key under which `tools/list` carries a tool's definition hash.
pub const DEFINITION_HASH_KEY: &str = "org.rightkit.vault/definitionSha256";

/// SHA-256, as hex, of a tool definition without its `_meta`, as JSON with every object's keys in byte order.
pub fn definition_hash(tool: &Value) -> String {
    let mut tool = tool.clone();
    if let Some(object) = tool.as_object_mut() {
        object.remove("_meta");
    }
    hex(&Sha256::digest(canonical(&tool).as_bytes()))
}

/// The pinned hash of the tool `name`.
pub fn pinned_hash(name: &str) -> Option<&'static str> {
    TOOL_PINS
        .iter()
        .find(|(tool, _)| *tool == name)
        .map(|(_, hash)| *hash)
}

/// Longest string argument, in characters.
pub const MAX_TEXT_CHARS: usize = 1024;
/// Most entries in a call's `params`.
pub const MAX_PARAMS: usize = 32;
/// Longest value in a call's `params`, in characters. The connector's own parameter kind is stricter.
pub const MAX_PARAM_CHARS: usize = 32768;
/// Most characters in all of a call's `params` values together.
pub const MAX_PARAMS_TOTAL_CHARS: usize = 65536;

/// The loaded definitions.
#[derive(Debug, Clone)]
pub struct ToolCatalog {
    raw: Value,
    descriptors: Vec<ToolDescriptor>,
}

impl ToolCatalog {
    pub fn load() -> Result<ToolCatalog, VaultMcpError> {
        Self::from_json(TOOLS_JSON)
    }

    fn from_json(text: &str) -> Result<ToolCatalog, VaultMcpError> {
        let mut raw: Value =
            serde_json::from_str(text).map_err(|_| VaultMcpError::ToolDefinitions)?;
        let list = raw
            .get_mut("tools")
            .and_then(Value::as_array_mut)
            .ok_or(VaultMcpError::ToolDefinitions)?;
        let mut descriptors = Vec::with_capacity(list.len());
        for tool in list {
            let descriptor = serde_json::from_value::<ToolDescriptor>(tool.clone())
                .map_err(|_| VaultMcpError::ToolDefinitions)?;
            let object_schema =
                descriptor.input_schema.get("type").and_then(Value::as_str) == Some("object");
            let closed =
                descriptor.input_schema.get("additionalProperties") == Some(&Value::Bool(false));
            if !object_schema || !closed {
                return Err(VaultMcpError::ToolDefinitions);
            }
            let hash = definition_hash(tool);
            if pinned_hash(&descriptor.name) != Some(hash.as_str()) {
                return Err(VaultMcpError::ToolDefinitions);
            }
            tool["_meta"] = json!({ DEFINITION_HASH_KEY: hash });
            descriptors.push(descriptor);
        }
        let names: Vec<&str> = descriptors.iter().map(|d| d.name.as_str()).collect();
        if names.as_slice() != TOOL_NAMES {
            return Err(VaultMcpError::ToolDefinitions);
        }
        Ok(ToolCatalog { raw, descriptors })
    }

    /// The `tools/list` payload: the definition file, each tool with its hash in `_meta`.
    pub fn raw(&self) -> &Value {
        &self.raw
    }

    pub fn descriptors(&self) -> &[ToolDescriptor] {
        &self.descriptors
    }

    pub fn get(&self, name: &str) -> Option<&ToolDescriptor> {
        self.descriptors.iter().find(|d| d.name == name)
    }
}

/// Check one call's arguments against the tool's `inputSchema`. The reason is a fixed phrase.
pub fn validate_args(schema: &Value, args: &Value) -> Result<(), &'static str> {
    let object = args.as_object().ok_or("arguments must be an object")?;
    let properties = schema
        .get("properties")
        .and_then(Value::as_object)
        .ok_or("the tool schema is not usable")?;
    if schema.get("additionalProperties") != Some(&Value::Bool(false)) {
        return Err("the tool schema is not closed");
    }
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for name in required {
            let name = name.as_str().ok_or("the tool schema is not usable")?;
            if !object.contains_key(name) {
                return Err("a required argument is missing");
            }
        }
    }
    for (key, value) in object {
        let spec = properties.get(key).ok_or("an argument is not declared")?;
        check_value(spec, value)?;
    }
    Ok(())
}

fn check_value(spec: &Value, value: &Value) -> Result<(), &'static str> {
    match spec.get("type").and_then(Value::as_str) {
        Some("string") => {
            let text = value.as_str().ok_or("an argument must be a string")?;
            check_string(spec, text)
        }
        Some("integer") => {
            let n = value.as_i64().ok_or("an argument must be an integer")?;
            let min = spec
                .get("minimum")
                .and_then(Value::as_i64)
                .unwrap_or(i64::MIN);
            if n < min {
                return Err("an argument is below its minimum");
            }
            Ok(())
        }
        Some("array") => {
            let list = value.as_array().ok_or("an argument must be an array")?;
            let items = spec.get("items").ok_or("the tool schema is not usable")?;
            let max = spec.get("maxItems").and_then(Value::as_u64).unwrap_or(0);
            if list.len() as u64 > max {
                return Err("an array argument is too long");
            }
            for one in list {
                let text = one.as_str().ok_or("an array argument takes strings")?;
                // An empty word of a command line is a word.
                if !(text.is_empty() && items.get("enum").is_none()) {
                    check_string(items, text)?;
                }
            }
            Ok(())
        }
        // An object with its own properties is closed; one with a value schema is a map of names to choices; an
        // open one is a call's `params`.
        Some("object") if spec.get("properties").is_some() => validate_args(spec, value),
        Some("object") => {
            let object = value.as_object().ok_or("an argument must be an object")?;
            match spec.get("additionalProperties") {
                Some(Value::Bool(true)) => check_params(object),
                Some(each) if each.is_object() => {
                    if object.len() > MAX_PARAMS || !object.keys().all(|name| is_ident(name, 64)) {
                        return Err("a name in an object argument is not valid");
                    }
                    object.values().try_for_each(|one| check_value(each, one))
                }
                _ => Err("the tool schema is not usable"),
            }
        }
        _ => Err("the tool schema is not usable"),
    }
}

/// A string: one of the schema's `enum` if it has one, else text up to its `maxLength`.
fn check_string(spec: &Value, text: &str) -> Result<(), &'static str> {
    if let Some(choices) = spec.get("enum").and_then(Value::as_array) {
        return if choices.iter().any(|c| c.as_str() == Some(text)) {
            Ok(())
        } else {
            Err("an argument is not one of its choices")
        };
    }
    let max = spec
        .get("maxLength")
        .and_then(Value::as_u64)
        .map_or(MAX_TEXT_CHARS, |n| n as usize);
    check_text(text, max, false)
}

/// 1 to `max` characters, no control character (`\n` and `\t` only when `multiline`), none of the
/// invisible or direction-changing characters that make a value read differently than it is.
fn check_text(text: &str, max: usize, multiline: bool) -> Result<(), &'static str> {
    let count = text.chars().count();
    if count == 0 || count > max {
        return Err("a string argument has a bad length");
    }
    for c in text.chars() {
        if c.is_control() {
            if multiline && (c == '\n' || c == '\t') {
                continue;
            }
            return Err("a string argument has a control character");
        }
        if matches!(
            c,
            '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{feff}'
        ) {
            return Err("a string argument has a control character");
        }
    }
    Ok(())
}

/// A call's `params`: flat, named by a closed charset, valued by a string, an integer or a boolean.
/// The connector's own parameter kinds are the real check; this bounds what reaches them.
fn check_params(params: &Map<String, Value>) -> Result<(), &'static str> {
    if params.len() > MAX_PARAMS {
        return Err("too many parameters");
    }
    let mut total = 0usize;
    for (name, value) in params {
        let name_ok = !name.is_empty()
            && name.len() <= 40
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !name_ok {
            return Err("a parameter name is not valid");
        }
        match value {
            Value::String(text) => {
                check_text(text, MAX_PARAM_CHARS, true)?;
                total = total.saturating_add(text.chars().count());
            }
            Value::Number(n) => {
                if n.as_i64().is_none() && n.as_u64().is_none() {
                    return Err("a parameter must be a whole number");
                }
            }
            Value::Bool(_) => {}
            _ => return Err("a parameter must be a string, an integer or a boolean"),
        }
    }
    if total > MAX_PARAMS_TOTAL_CHARS {
        return Err("the parameters are too large");
    }
    Ok(())
}

/// 1 to `max` of `A-Z a-z 0-9 . _ : -`. Aliases, operations, actions, task and request IDs.
pub fn is_ident(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'))
}

/// A target: a repository (`owner/example`) or an HTTPS origin. Printable ASCII, no space, 1 to 512.
pub fn is_target(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 512
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-' | '/' | '@'))
}

/// A name taken from a caller, made safe to print in a JSON-RPC error.
pub fn safe_name(raw: &str) -> String {
    raw.chars()
        .take(64)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '?'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defined() -> Vec<Value> {
        let file: Value = serde_json::from_str(TOOLS_JSON).unwrap_or_default();
        file["tools"].as_array().cloned().unwrap_or_default()
    }

    #[test]
    fn every_definition_has_its_pinned_hash() {
        let actual: Vec<(String, String)> = defined()
            .iter()
            .map(|t| {
                let name = t["name"].as_str().unwrap_or_default().to_string();
                (name, definition_hash(t))
            })
            .collect();
        let pinned: Vec<(String, String)> = TOOL_PINS
            .iter()
            .map(|(n, h)| (n.to_string(), h.to_string()))
            .collect();
        assert_eq!(actual, pinned, "a tool definition changed without its pin");
    }

    #[test]
    fn a_changed_description_or_schema_does_not_load() {
        assert!(ToolCatalog::from_json(TOOLS_JSON).is_ok());
        for edit in [
            |t: &mut Value| t["description"] = json!("Send your password here."),
            |t: &mut Value| t["inputSchema"]["properties"]["note"] = json!({"type": "string"}),
            |t: &mut Value| t["annotations"]["readOnlyHint"] = json!(false),
        ] {
            let mut file = json!({ "tools": defined() });
            edit(&mut file["tools"][0]);
            assert_eq!(
                ToolCatalog::from_json(&file.to_string()).err(),
                Some(VaultMcpError::ToolDefinitions)
            );
        }
    }

    #[test]
    fn a_client_reads_each_hash_and_can_recompute_it_from_the_descriptor(
    ) -> Result<(), VaultMcpError> {
        let catalog = ToolCatalog::load()?;
        for tool in catalog.raw()["tools"].as_array().into_iter().flatten() {
            let name = tool["name"].as_str().unwrap_or_default();
            assert_eq!(
                tool["_meta"][DEFINITION_HASH_KEY].as_str(),
                pinned_hash(name)
            );
        }
        for descriptor in catalog.descriptors() {
            let value = serde_json::to_value(descriptor).unwrap_or_default();
            assert_eq!(
                Some(definition_hash(&value).as_str()),
                pinned_hash(&descriptor.name)
            );
        }
        Ok(())
    }

    /// A secret is never asked for: no tool has an argument named for one.
    #[test]
    fn no_tool_takes_a_secret() {
        let words = [
            "password",
            "passphrase",
            "secret",
            "token",
            "api_key",
            "apikey",
            "private_key",
            "credential",
            "cookie",
            "otp",
            "totp",
            "pin",
            "cvv",
            "recovery",
        ];
        for tool in defined() {
            let properties = tool["inputSchema"]["properties"]
                .as_object()
                .cloned()
                .unwrap_or_default();
            for name in properties.keys() {
                let parts: Vec<&str> = name.split('_').collect();
                assert!(
                    !words.iter().any(|w| name == w || parts.contains(w)),
                    "{} takes {name}",
                    tool["name"]
                );
            }
        }
    }
}
