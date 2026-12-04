//! The tool definitions and the argument check.
//!
//! The definitions are `schemas/mcp-tools.json` of the RightPass pack, embedded byte for byte and
//! served verbatim by `tools/list`. The set of tool names is pinned: a definition file with a tool
//! added, removed or renamed does not load, so a generic HTTP, process, search or approval tool cannot
//! appear by editing data. Arguments are checked against each tool's own `inputSchema` before
//! anything runs: an unknown property, a missing required one or a wrong type is a refusal.

use rightkit_mcp::ToolDescriptor;
use serde_json::{Map, Value};

use crate::error::VaultMcpError;

const TOOLS_JSON: &str = include_str!("mcp-tools.json");

/// The only tools this server has, in the order of the definition file.
pub const TOOL_NAMES: &[&str] = &[
    "list_services",
    "auth_request",
    "auth_status",
    "service_call",
    "browser_login",
    "cancel_request",
    "receipt_get",
    "ssh_sign",
];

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
        let raw: Value =
            serde_json::from_str(TOOLS_JSON).map_err(|_| VaultMcpError::ToolDefinitions)?;
        let list = raw
            .get("tools")
            .and_then(Value::as_array)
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
            descriptors.push(descriptor);
        }
        let names: Vec<&str> = descriptors.iter().map(|d| d.name.as_str()).collect();
        if names.as_slice() != TOOL_NAMES {
            return Err(VaultMcpError::ToolDefinitions);
        }
        Ok(ToolCatalog { raw, descriptors })
    }

    /// The `tools/list` payload, exactly as the definition file has it.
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
            check_text(text, MAX_TEXT_CHARS, false)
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
        Some("object") => {
            let object = value.as_object().ok_or("an argument must be an object")?;
            check_params(object)
        }
        _ => Err("the tool schema is not usable"),
    }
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
        if matches!(c, '\u{2028}' | '\u{2029}' | '\u{202e}' | '\u{200b}') {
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
