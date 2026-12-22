//! Typed parameters. A value is checked against its kind before it can reach a URL, a query or a
//! body, and a kind is a closed charset, not a pattern an agent can stretch.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The parameters of one call, by name. Same shape as `policy::Request::params`.
pub type Params = BTreeMap<String, String>;

/// Where a parameter goes. A path value fills one `{name}` segment, a query value one `name=value`
/// pair in declaration order, a body value one key of the JSON object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Path,
    Query,
    Body,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ParamKind {
    /// 1 to 100 of `A-Z a-z 0-9 . _ -`, never `.` and never containing `..` (owner, repository).
    Slug,
    /// A positive integer without leading zero, at most 12 digits.
    Number,
    /// 1 to 64 of `A-Z a-z 0-9 _ -` (a service identifier such as `cus_123`).
    Token,
    /// A git reference: 1 to 255 of `A-Z a-z 0-9 . _ - / :`, no `..`, no `//`, no leading `/`
    /// or `-`.
    Ref,
    /// `true` or `false`.
    Bool,
    /// An integer from 1 to `max` (at most 1000).
    Limit { max: u32 },
    /// One of a fixed set of words.
    Enum { values: Vec<String> },
    /// 1 to `max` characters (at most 1024), no control character of any kind.
    Text { max: usize },
    /// Body only. 1 to `max` characters (at most 32768); only `\n` and `\t` among control
    /// characters.
    Multiline { max: usize },
}

impl ParamKind {
    /// Is the kind itself sane? Run when a definition loads.
    pub fn check_definition(&self) -> Result<(), &'static str> {
        match self {
            ParamKind::Limit { max } if *max == 0 || *max > 1000 => Err("limit bound"),
            ParamKind::Enum { values } => {
                if values.is_empty() || values.len() > 32 {
                    return Err("enum size");
                }
                for v in values {
                    if v.is_empty()
                        || v.len() > 32
                        || !v
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
                    {
                        return Err("enum value");
                    }
                }
                Ok(())
            }
            ParamKind::Text { max } if *max == 0 || *max > 1024 => Err("text bound"),
            ParamKind::Multiline { max } if *max == 0 || *max > 32768 => Err("text bound"),
            _ => Ok(()),
        }
    }

    /// Accept or refuse one value. The reason is a fixed phrase.
    pub fn accepts(&self, v: &str) -> Result<(), &'static str> {
        match self {
            ParamKind::Slug => {
                if v.is_empty() || v.len() > 100 {
                    return Err("length");
                }
                if !v
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                {
                    return Err("charset");
                }
                if v == "." || v.contains("..") {
                    return Err("dot segment");
                }
                Ok(())
            }
            ParamKind::Number => {
                if v.is_empty() || v.len() > 12 {
                    return Err("length");
                }
                if !v.bytes().all(|b| b.is_ascii_digit()) {
                    return Err("charset");
                }
                if v.starts_with('0') {
                    return Err("leading zero");
                }
                Ok(())
            }
            ParamKind::Token => {
                if v.is_empty() || v.len() > 64 {
                    return Err("length");
                }
                if !v
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                {
                    return Err("charset");
                }
                Ok(())
            }
            ParamKind::Ref => {
                if v.is_empty() || v.len() > 255 {
                    return Err("length");
                }
                if !v
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | ':'))
                {
                    return Err("charset");
                }
                if v.contains("..")
                    || v.contains("//")
                    || v.starts_with('/')
                    || v.starts_with('-')
                    || v.ends_with('/')
                {
                    return Err("reference shape");
                }
                Ok(())
            }
            ParamKind::Bool => {
                if v == "true" || v == "false" {
                    Ok(())
                } else {
                    Err("not a boolean")
                }
            }
            ParamKind::Limit { max } => {
                if v.is_empty() || v.len() > 4 || !v.bytes().all(|b| b.is_ascii_digit()) {
                    return Err("not an integer");
                }
                match v.parse::<u32>() {
                    Ok(n) if (1..=*max).contains(&n) => Ok(()),
                    _ => Err("out of range"),
                }
            }
            ParamKind::Enum { values } => {
                if values.iter().any(|x| x == v) {
                    Ok(())
                } else {
                    Err("not an allowed value")
                }
            }
            ParamKind::Text { max } => text_ok(v, *max, false),
            ParamKind::Multiline { max } => text_ok(v, *max, true),
        }
    }

    /// The JSON form of an accepted value for a body key.
    pub fn json_value(&self, v: &str) -> Value {
        match self {
            ParamKind::Number | ParamKind::Limit { .. } => v
                .parse::<u64>()
                .map(Value::from)
                .unwrap_or_else(|_| Value::String(v.to_string())),
            ParamKind::Bool => Value::Bool(v == "true"),
            _ => Value::String(v.to_string()),
        }
    }
}

fn text_ok(v: &str, max: usize, multiline: bool) -> Result<(), &'static str> {
    let n = v.chars().count();
    if n == 0 || n > max {
        return Err("length");
    }
    for c in v.chars() {
        if c.is_control() {
            if multiline && (c == '\n' || c == '\t') {
                continue;
            }
            return Err("control character");
        }
        if matches!(c, '\u{2028}' | '\u{2029}' | '\u{202e}' | '\u{200b}') {
            return Err("control character");
        }
    }
    Ok(())
}

fn default_required() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamSpec {
    /// `a-z 0-9 _`, 1 to 40. A path parameter's name is its `{name}` in the template; a query
    /// parameter's name is the query key; a body parameter's name is the JSON key.
    pub name: String,
    pub place: Place,
    pub kind: ParamKind,
    #[serde(default = "default_required")]
    pub required: bool,
    /// Used when the call omits an optional parameter. Checked against `kind` at load.
    #[serde(default)]
    pub default: Option<String>,
}

impl ParamSpec {
    pub fn new(name: &str, place: Place, kind: ParamKind) -> Self {
        ParamSpec {
            name: name.to_string(),
            place,
            kind,
            required: true,
            default: None,
        }
    }

    /// Make the parameter optional, with an optional default.
    pub fn optional(mut self, default: Option<&str>) -> Self {
        self.required = false;
        self.default = default.map(str::to_string);
        self
    }
}
