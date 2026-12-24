//! The strict YAML subset of a packaged skill's `SKILL.md` frontmatter: `key: scalar`, flow lists
//! and nested mappings. Anything else is an error; nothing is guessed. The discovery parser beside
//! it is lenient on purpose and is not used to validate a package.

/// One frontmatter value. A mapping keeps the order it was written in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    /// The canonical decimal text, of any length.
    Int(String),
    Str(String),
    List(Vec<Value>),
    Map(Vec<(String, Value)>),
}

impl Value {
    /// The value under `key` of a mapping.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// The items of a list that holds only strings.
    pub fn str_list(&self) -> Option<Vec<&str>> {
        match self {
            Value::List(items) => items.iter().map(Value::as_str).collect(),
            _ => None,
        }
    }

    /// Whether the value is something: not null, false, zero or empty.
    pub fn is_truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Int(n) => n != "0",
            Value::Str(s) => !s.is_empty(),
            Value::List(items) => !items.is_empty(),
            Value::Map(entries) => !entries.is_empty(),
        }
    }

    /// The value as an error message quotes it: `'text'`, `None`, `True`, `['a']`.
    pub fn repr(&self) -> String {
        match self {
            Value::Null => "None".to_string(),
            Value::Bool(true) => "True".to_string(),
            Value::Bool(false) => "False".to_string(),
            Value::Int(n) => n.clone(),
            Value::Str(s) => quoted(s),
            Value::List(items) => {
                let items: Vec<String> = items.iter().map(Value::repr).collect();
                format!("[{}]", items.join(", "))
            }
            Value::Map(entries) => {
                let entries: Vec<String> = entries
                    .iter()
                    .map(|(k, v)| format!("{}: {}", quoted(k), v.repr()))
                    .collect();
                format!("{{{}}}", entries.join(", "))
            }
        }
    }
}

/// `text` in quotes, with what cannot be printed escaped.
pub fn quoted(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if is_unprintable(c) => {
                let code = c as u32;
                if code <= 0xff {
                    out.push_str(&format!("\\x{code:02x}"));
                } else if code <= 0xffff {
                    out.push_str(&format!("\\u{code:04x}"));
                } else {
                    out.push_str(&format!("\\U{code:08x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn is_unprintable(c: char) -> bool {
    c.is_control()
        || (c != ' ' && c.is_whitespace())
        || matches!(
            c,
            '\u{ad}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{2064}'
                | '\u{feff}'
        )
}

/// White space as `strip` takes it: Unicode white space and the four separators U+001C to U+001F.
fn is_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

/// `text` without the white space around it.
pub fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// The frontmatter between the opening `---` and the next line that starts with `---`, and the
/// body after it. Without both, the frontmatter is empty and the body is the whole text.
pub fn split_frontmatter(text: &str) -> (&str, &str) {
    let Some(rest) = text.strip_prefix("---") else {
        return ("", text);
    };
    match rest.find("\n---") {
        Some(end) => (&rest[..end], rest[end + 4..].trim_start_matches('\n')),
        None => ("", text),
    }
}

/// Parse a frontmatter block into its top-level mapping.
pub fn parse(text: &str) -> Result<Value, String> {
    let mut root: Vec<(String, Value)> = Vec::new();
    // The open mappings: the indent of each one's key, and the key.
    let mut open: Vec<(usize, String)> = Vec::new();
    for raw in text.split('\n') {
        let line = strip(raw);
        if line.is_empty() {
            continue;
        }
        if raw.contains('\t') {
            return Err("tab in frontmatter".to_string());
        }
        let indent = raw.len() - raw.trim_start_matches(' ').len();
        let bad = || format!("bad frontmatter line: {line}");
        let key_end = line
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .ok_or_else(bad)?;
        if key_end == 0 {
            return Err(bad());
        }
        let key = &line[..key_end];
        let after = line[key_end..].strip_prefix(':').ok_or_else(bad)?;
        if !after.is_empty() && !after.starts_with(is_space) {
            return Err(bad());
        }
        let rest = after.trim_start_matches(is_space);
        while open.last().is_some_and(|(at, _)| *at >= indent) {
            open.pop();
        }
        let mut parent = &mut root;
        for (_, name) in &open {
            parent = match parent.iter_mut().find(|(k, _)| k == name) {
                Some((_, Value::Map(entries))) => entries,
                _ => return Err(bad()),
            };
        }
        if parent.iter().any(|(k, _)| k == key) {
            return Err(format!("duplicate key {key}"));
        }
        if rest.is_empty() {
            parent.push((key.to_string(), Value::Map(Vec::new())));
            open.push((indent, key.to_string()));
        } else {
            let value = scalar(rest)?;
            parent.push((key.to_string(), value));
        }
    }
    Ok(Value::Map(root))
}

fn scalar(text: &str) -> Result<Value, String> {
    let v = strip(text);
    match v {
        "" | "null" | "~" => return Ok(Value::Null),
        "true" => return Ok(Value::Bool(true)),
        "false" => return Ok(Value::Bool(false)),
        _ => {}
    }
    let digits = v.strip_prefix('-').unwrap_or(v);
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        let digits = digits.trim_start_matches('0');
        return Ok(Value::Int(match digits {
            "" => "0".to_string(),
            _ if v.starts_with('-') => format!("-{digits}"),
            _ => digits.to_string(),
        }));
    }
    if v.starts_with('"') {
        return double_quoted(v).map(Value::Str);
    }
    if v.starts_with('\'') {
        if v.len() < 2 || !v.ends_with('\'') {
            return Err(format!("unterminated quote: {v}"));
        }
        return Ok(Value::Str(v[1..v.len() - 1].replace("''", "'")));
    }
    if v.starts_with('[') {
        if !v.ends_with(']') {
            return Err(format!("unterminated list: {v}"));
        }
        return split_flow(&v[1..v.len() - 1])
            .iter()
            .map(|item| scalar(item))
            .collect::<Result<_, _>>()
            .map(Value::List);
    }
    if v.contains(": ") || v.contains(" #") || v.ends_with(':') {
        return Err(format!("unquoted scalar needs quotes: {v}"));
    }
    Ok(Value::Str(v.to_string()))
}

/// The items of a flow list, split at the commas outside quotes and brackets.
fn split_flow(text: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut depth = 0i64;
    let mut quote = None;
    for ch in text.chars() {
        if let Some(open) = quote {
            current.push(ch);
            if ch == open {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '[' => depth += 1,
            ']' => depth -= 1,
            ',' if depth == 0 => {
                items.push(strip(&current).to_string());
                current.clear();
                continue;
            }
            _ => {}
        }
        current.push(ch);
    }
    if !strip(&current).is_empty() {
        items.push(strip(&current).to_string());
    }
    items
}

/// A double-quoted value, read as one JSON string. `v` starts with `"`.
fn double_quoted(v: &str) -> Result<String, String> {
    let chars: Vec<char> = v.chars().collect();
    let at =
        |message: &str, pos: usize| format!("{message}: line 1 column {} (char {pos})", pos + 1);
    let hex = |pos: usize| -> Result<u32, String> {
        chars
            .get(pos..pos + 4)
            .filter(|four| four.iter().all(char::is_ascii_hexdigit))
            .and_then(|four| u32::from_str_radix(&four.iter().collect::<String>(), 16).ok())
            .ok_or_else(|| at("Invalid \\uXXXX escape", pos - 1))
    };
    let mut out = String::new();
    let mut pos = 1;
    loop {
        let Some(&ch) = chars.get(pos) else {
            return Err(at("Unterminated string starting at", 0));
        };
        match ch {
            '"' => break,
            '\\' => {
                let Some(&escape) = chars.get(pos + 1) else {
                    return Err(at("Unterminated string starting at", 0));
                };
                pos += 2;
                match escape {
                    '"' | '\\' | '/' => out.push(escape),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'u' => {
                        let mut code = hex(pos)?;
                        pos += 4;
                        if (0xd800..0xdc00).contains(&code)
                            && chars.get(pos..pos + 2) == Some(&['\\', 'u'][..])
                        {
                            let low = hex(pos + 2)?;
                            if (0xdc00..0xe000).contains(&low) {
                                code = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                                pos += 6;
                            }
                        }
                        out.push(
                            char::from_u32(code)
                                .ok_or_else(|| at("Unpaired surrogate escape", pos - 6))?,
                        );
                    }
                    _ => return Err(at("Invalid \\escape", pos - 2)),
                }
                continue;
            }
            c if (c as u32) < 0x20 => return Err(at("Invalid control character at", pos)),
            c => out.push(c),
        }
        pos += 1;
    }
    let mut end = pos + 1;
    while matches!(chars.get(end), Some(' ' | '\t' | '\n' | '\r')) {
        end += 1;
    }
    if end < chars.len() {
        return Err(at("Extra data", end));
    }
    Ok(out)
}
