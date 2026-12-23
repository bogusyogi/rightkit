//! The strict reading of a tool's arguments: an unknown field, a wrong type, a missing required
//! field or a value out of range is a JSON-RPC `-32602` error whose `data.code` is
//! `invalid_request`. The message names the tool and the field, never the value.

use rightkit_mcp::McpError;
use serde_json::{Map, Value, json};

pub const MAX_INT: u64 = 9_007_199_254_740_991;
pub const PATH_MAX: usize = 4096;
pub const QUERY_MAX: usize = 1024;
pub const CHAT_MAX: usize = 200;
pub const EXT_MAX_ITEMS: usize = 16;
const EXT_MAX_CHARS: usize = 16;

pub fn allowed(name: &str) -> &'static [&'static str] {
    match name {
        "files_image" => &["path", "maxPixel"],
        "files_info" => &["path", "tail", "sha256"],
        "files_read" => &["path", "paths", "offset", "startLine", "endLine", "limit"],
        "files_find" => &["query", "mode", "root", "ext", "limit"],
        "files_patch" => &[
            "path",
            "files",
            "edits",
            "create",
            "expectSha256",
            "approval",
        ],
        "files_manage" => &["op", "path", "to", "approval"],
        "docs_write" => &["path", "ops", "expectSha256", "approval"],
        "term_exec" => &[
            "command", "cmds", "cwd", "waitMs", "maxBytes", "tty", "rows", "cols",
        ],
        "term_write" => &["session", "input", "closeInput"],
        "term_read" => &["session", "cursor", "waitMs", "maxBytes"],
        "term_stop" => &["session"],
        "term_list" => &[],
        "term_resize" => &["session", "rows", "cols"],
        "chat_term_read" => &["chat", "lines"],
        "chat_term_write" => &["chat", "text", "enter", "approval"],
        "clipboard_read" => &["approval"],
        "chat_stop" => &["startId"],
        "procs_list" => &["query", "limit"],
        "procs_stop" => &["pid", "startTime", "force"],
        "screen_observe" => &["window", "screenshot", "maxNodes", "maxDepth"],
        "screen_act" => &["snapshot", "element", "action", "approval"],
        "apps_launch" => &["app"],
        "media_control" => &["verb", "app", "query"],
        "files_fetch" => &["file", "path", "approval"],
        "chat_send" => &["to", "text"],
        "chat_reply" => &["message", "text"],
        "chat_inbox" => &["afterSeq", "limit", "waitMs"],
        "chat_start" => &["kind", "folder", "prompt", "approval"],
        _ => &[],
    }
}

pub fn invalid(message: String) -> McpError {
    McpError::RpcWithData {
        code: -32602,
        message,
        data: json!({"code": "invalid_request"}),
    }
}

pub struct Args {
    tool: &'static str,
    map: Map<String, Value>,
}

impl Args {
    pub fn parse(
        tool: &'static str,
        value: Option<&Value>,
        allowed: &[&str],
    ) -> Result<Args, McpError> {
        let map = match value {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(_) => return Err(invalid(format!("{tool}: arguments must be an object"))),
        };
        if let Some(unknown) = map.keys().find(|key| !allowed.contains(&key.as_str())) {
            let shown: String = unknown
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
                .take(32)
                .collect();
            return Err(invalid(format!("{tool}: unknown argument \"{shown}\"")));
        }
        Ok(Args { tool, map })
    }

    pub fn raw(&self) -> Value {
        Value::Object(self.map.clone())
    }

    fn field(&self, key: &str) -> Option<&Value> {
        self.map.get(key).filter(|value| !value.is_null())
    }

    fn bad(&self, key: &str, why: &str) -> McpError {
        invalid(format!("{}: {key} {why}", self.tool))
    }

    pub fn text(&self, key: &str, max: usize) -> Result<Option<String>, McpError> {
        match self.field(key) {
            None => Ok(None),
            Some(Value::String(text)) => {
                if text.is_empty() || text.len() > max {
                    return Err(self.bad(key, &format!("must be 1 to {max} bytes")));
                }
                if text.contains('\0') {
                    return Err(self.bad(key, "must not contain a NUL character"));
                }
                Ok(Some(text.clone()))
            }
            Some(_) => Err(self.bad(key, "must be a string")),
        }
    }

    pub fn required_text(&self, key: &str, max: usize) -> Result<String, McpError> {
        self.text(key, max)?
            .ok_or_else(|| self.bad(key, "is required"))
    }

    pub fn chat_id(&self, key: &str) -> Result<String, McpError> {
        let id = self.required_text(key, CHAT_MAX)?;
        if !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.' | '-'))
        {
            return Err(self.bad(key, "may hold only letters, digits and : _ . -"));
        }
        Ok(id)
    }

    pub fn number(&self, key: &str, min: u64) -> Result<Option<u64>, McpError> {
        match self.field(key) {
            None => Ok(None),
            Some(value) => match value.as_u64() {
                Some(n) if (min..=MAX_INT).contains(&n) => Ok(Some(n)),
                _ => Err(self.bad(
                    key,
                    &format!("must be a whole number from {min} to {MAX_INT}"),
                )),
            },
        }
    }

    pub fn root(&self, key: &str) -> Result<Option<String>, McpError> {
        match self.field(key) {
            None => Ok(None),
            Some(Value::Number(number)) => match number.as_u64() {
                Some(n) if (1..=MAX_INT).contains(&n) => Ok(Some(n.to_string())),
                _ => Err(self.bad(key, "must be a folder number of 1 or more, or a path")),
            },
            Some(Value::String(_)) => self.text(key, PATH_MAX),
            Some(_) => Err(self.bad(key, "must be a folder number or a path")),
        }
    }

    pub fn extensions(&self, key: &str) -> Result<Vec<String>, McpError> {
        let why = "must be a list of extensions (letters and digits, at most 16)";
        match self.field(key) {
            None => Ok(Vec::new()),
            Some(Value::Array(items)) => {
                if items.len() > EXT_MAX_ITEMS {
                    return Err(self.bad(key, &format!("holds at most {EXT_MAX_ITEMS} extensions")));
                }
                items
                    .iter()
                    .map(|item| match item {
                        Value::String(ext) if extension(ext) => Ok(ext.clone()),
                        _ => Err(self.bad(key, why)),
                    })
                    .collect()
            }
            Some(_) => Err(self.bad(key, why)),
        }
    }
}

fn extension(text: &str) -> bool {
    let bare = text.strip_prefix('.').unwrap_or(text);
    (1..=EXT_MAX_CHARS).contains(&bare.len()) && bare.chars().all(|c| c.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_argument_and_a_wrong_value_are_refused() {
        let extra = json!({"path": "/a", "approve": true});
        assert!(Args::parse("files_info", Some(&extra), &["path"]).is_err());
        assert!(Args::parse("files_info", Some(&json!([])), &["path"]).is_err());
        let args = Args::parse("files_info", Some(&json!({"path": "a\u{0}b"})), &["path"]).unwrap();
        assert!(args.required_text("path", PATH_MAX).is_err());
        assert!(allowed("no_such_tool").is_empty());
    }
}
