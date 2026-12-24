use super::{SkillCategory, SkillError, SkillGateMode, SkillLifecycle};

pub(super) fn default_skill_priority() -> i32 {
    100
}

pub(super) fn parse_skill_category(value: &str) -> SkillCategory {
    if value.eq_ignore_ascii_case("behavioral") {
        SkillCategory::Behavioral
    } else {
        SkillCategory::Tool
    }
}

pub(super) fn parse_known_lifecycle(value: &str) -> Option<SkillLifecycle> {
    match value.trim().replace('-', "_").to_ascii_lowercase().as_str() {
        "active" => Some(SkillLifecycle::Active),
        "proposed" => Some(SkillLifecycle::Proposed),
        "quarantined" | "quarantine" => Some(SkillLifecycle::Quarantined),
        "benchmarked" => Some(SkillLifecycle::Benchmarked),
        "approved" => Some(SkillLifecycle::Approved),
        "retired" => Some(SkillLifecycle::Retired),
        _ => None,
    }
}

/// Fail closed: an unrecognised lifecycle must never load into model context.
pub(super) fn parse_skill_lifecycle(value: &str) -> SkillLifecycle {
    parse_known_lifecycle(value).unwrap_or(SkillLifecycle::Quarantined)
}

pub(super) fn parse_gate_mode(value: &str) -> Option<SkillGateMode> {
    match value.trim().replace('-', "_").to_ascii_lowercase().as_str() {
        "hard" => Some(SkillGateMode::Hard),
        "soft" => Some(SkillGateMode::Soft),
        "mixed" => Some(SkillGateMode::Mixed),
        _ => None,
    }
}

/// Strip one layer of matching surrounding quotes from a YAML scalar.
pub(super) fn unquote(s: &str) -> String {
    let s = s.trim();
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

/// Where the quotes and brackets of a YAML value stand, over as many lines as it takes. A quote
/// opens only where a name starts, so an apostrophe inside a plain value hides nothing.
#[derive(Default)]
struct Scan {
    first: Option<char>,
    last: Option<char>,
    quote: Option<char>,
    depth: usize,
    spaced: bool,
    after_quote: bool,
    /// The quote or `[` that opens the value has closed.
    closed: bool,
    /// Something follows that close.
    trailing: bool,
    /// Something that cannot follow a closing quote does.
    junk: bool,
}

impl Scan {
    /// Read the next part of the value and give it back up to its `# comment`.
    fn read<'a>(&mut self, part: &'a str) -> &'a str {
        let mut chars = part.char_indices().peekable();
        while let Some((at, ch)) = chars.next() {
            if let Some(open) = self.quote {
                if open == '"' && ch == '\\' {
                    chars.next();
                } else if ch == open
                    && !(open == '\'' && chars.next_if(|&(_, next)| next == '\'').is_some())
                {
                    self.quote = None;
                    self.last = Some(ch);
                    self.after_quote = true;
                    self.spaced = false;
                    self.closed |= self.depth == 0 && self.first == Some(open);
                }
                continue;
            }
            if ch.is_whitespace() {
                self.spaced = true;
                continue;
            }
            if ch == '#' && (self.spaced || self.last.is_none()) {
                return &part[..at];
            }
            self.junk |= self.after_quote && !matches!(ch, ',' | ']' | '}' | ':' | ')');
            self.after_quote = false;
            self.trailing |= self.closed;
            self.first.get_or_insert(ch);
            match ch {
                '"' | '\'' if matches!(self.last, None | Some('[' | '{' | ',')) => {
                    self.quote = Some(ch);
                }
                '[' => self.depth += 1,
                ']' => {
                    self.depth = self.depth.saturating_sub(1);
                    self.closed |= self.depth == 0 && self.first == Some('[');
                }
                _ => {}
            }
            self.last = Some(ch);
            self.spaced = false;
        }
        part
    }

    /// The quote or bracket closes, and ends the value.
    fn is_whole(&self) -> bool {
        self.closed && !self.trailing && !self.junk
    }
}

/// A YAML value without its trailing `# comment`. A `#` inside quotes is text.
pub(super) fn strip_comment(value: &str) -> &str {
    Scan::default().read(value.trim()).trim_end()
}

/// Whether a quoted or bracketed value closes, and at its end. A plain value has nothing to close.
pub(super) fn is_whole(value: &str) -> bool {
    let mut scan = Scan::default();
    scan.read(value);
    !value.starts_with(['"', '\'', '[']) || scan.is_whole()
}

/// Parse a simple inline YAML list `[a, b, c]` into its elements. A comma inside quotes or
/// brackets belongs to its element.
pub(super) fn parse_inline_list(s: &str) -> Vec<String> {
    split_list(strip_comment(s))
        .into_iter()
        .map(unquote)
        .filter(|item| !item.is_empty())
        .collect()
}

/// The tool names of a YAML list value.
pub(super) fn parse_tool_list(s: &str) -> Option<Vec<String>> {
    split_tool_names(&parse_inline_list(s))
}

/// The names in the items of a tool list. Spaces and commas both separate them (`Read Grep`),
/// except inside `( )`, where they belong to the rule (`Bash(git add:*)`). `None` when the
/// parentheses do not pair up or stand apart from a name, since splitting `Bash (git *)` would
/// allow all of `Bash`.
pub(super) fn split_tool_names(items: &[String]) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for item in items {
        let mut depth = 0usize;
        let mut name = String::new();
        for ch in item.chars() {
            match ch {
                '(' if name.is_empty() => return None,
                '(' => depth += 1,
                ')' => depth = depth.checked_sub(1)?,
                _ => {}
            }
            if depth == 0 && (ch == ',' || ch.is_whitespace()) {
                if !name.is_empty() {
                    names.push(std::mem::take(&mut name));
                }
            } else {
                name.push(ch);
            }
        }
        if depth != 0 {
            return None;
        }
        if !name.is_empty() {
            names.push(name);
        }
    }
    Some(names)
}

/// The `{…}` and `[…]` collections still open after the lines read so far.
#[derive(Default)]
pub(super) struct Flow {
    /// `{` for a mapping; `[` for a list, and for a brace inside plain text.
    open: Vec<char>,
    quote: Option<char>,
}

impl Flow {
    /// Read the next line. `true` when any of it lies inside a `{…}` mapping.
    pub(super) fn read(&mut self, line: &str) -> bool {
        let mut in_map = self.open.contains(&'{');
        // Whether a value can start at the next character, and whether the line's `key:` is past.
        let (mut node, mut keyed, mut spaced) = (true, false, true);
        let mut chars = line.chars();
        while let Some(ch) = chars.next() {
            if let Some(open) = self.quote {
                if open == '"' && ch == '\\' {
                    chars.next();
                } else if ch == open {
                    self.quote = None;
                }
                continue;
            }
            if ch.is_whitespace() {
                spaced = true;
                continue;
            }
            if ch == '#' && spaced {
                break;
            }
            spaced = false;
            match ch {
                // A tag or anchor stands before its value.
                '!' | '&' if node => {
                    chars.find(|ch| ch.is_whitespace());
                    spaced = true;
                    continue;
                }
                '"' | '\'' if node => self.quote = Some(ch),
                '{' if node => {
                    self.open.push('{');
                    in_map = true;
                }
                '{' | '[' if node || !self.open.is_empty() => self.open.push('['),
                '}' | ']' => {
                    self.open.pop();
                }
                _ => {}
            }
            let inside = !self.open.is_empty();
            node = matches!(ch, '{' | '[')
                || (ch == ':' && (inside || !keyed))
                || (ch == ',' && inside)
                || (node && matches!(ch, '-' | '?'));
            keyed |= ch == ':';
        }
        // Outside a collection, a quote left open is plain text: whole ones were joined to a line.
        if self.open.is_empty() {
            self.quote = None;
        }
        in_map
    }
}

/// The items of a list as they are written, with or without its brackets.
fn split_list(s: &str) -> Vec<&str> {
    let inner = s
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(s);
    let mut items = Vec::new();
    let (mut start, mut depth, mut quote) = (0, 0usize, None);
    for (at, ch) in inner.char_indices() {
        match (quote, ch) {
            (Some(open), _) if ch == open => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') if inner[start..at].trim().is_empty() => quote = Some(ch),
            (None, '(' | '{' | '[') => depth += 1,
            (None, ')' | '}' | ']') => depth = depth.saturating_sub(1),
            (None, ',') if depth == 0 => {
                items.push(inner[start..at].trim());
                start = at + 1;
            }
            _ => {}
        }
    }
    items.push(inner[start..].trim());
    items
}

/// Whether a whole quoted text holds `\` or `''`, which this reader does not decode.
fn has_escape(quoted: &str) -> bool {
    let inner = &quoted[1..quoted.len() - 1];
    if quoted.starts_with('"') {
        inner.contains('\\')
    } else {
        inner.contains('\'')
    }
}

/// One name of a limit: quoted text without escapes, or plain text that YAML reads as that text,
/// so no nesting, anchor, alias, tag, block scalar or mapping.
fn is_name(item: &str) -> bool {
    if item.starts_with(['"', '\'']) {
        return is_whole(item) && !has_escape(item);
    }
    !item.starts_with(['[', '{', '&', '*', '!', '|', '>', '%', '@', '`'])
        && !item.starts_with("- ")
        && !item.starts_with("? ")
        && !item.contains(": ")
        && !item.ends_with(':')
}

/// Whether every name of a tool or path limit is written in a way this reader takes as YAML means
/// it. `written` is the value without its comment.
pub(super) fn is_readable_limit(written: &str) -> bool {
    if !is_whole(written) {
        return false;
    }
    if written.starts_with(['"', '\'']) {
        let inner = written[1..written.len() - 1].trim();
        // A ` #` inside the quotes would be cut as a comment when the names are split.
        if has_escape(written) || strip_comment(inner) != inner {
            return false;
        }
        if !inner.starts_with('[') {
            return split_list(inner).into_iter().all(is_whole);
        }
        if inner.ends_with(']') {
            return is_readable_limit(inner);
        }
        // A glob such as `[ab]/**`.
        let mut scan = Scan::default();
        scan.read(inner);
        return scan.closed;
    }
    let items = split_list(written);
    let last = items.len() - 1;
    // `[]` and an empty value name nothing; a comma may trail the last name.
    items == [""]
        || items.into_iter().enumerate().all(|(at, item)| {
            if item.is_empty() {
                at == last && at > 0
            } else {
                is_name(item)
            }
        })
}

/// The `- item` lines under a key, as one inline list, and how many lines they take. `None` when
/// there are none or one is not a plain name; the lines then stay as they are.
fn block_list(lines: &[&str], key_indent: usize) -> Option<(String, usize)> {
    let mut items = Vec::new();
    let mut used = 0;
    for (at, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.chars().take_while(|ch| ch.is_whitespace()).count();
        let item = trimmed.strip_prefix("- ").filter(|_| indent >= key_indent);
        let Some(item) = item else {
            // A deeper line continues the last item, so the list is not one of plain names.
            if indent > key_indent {
                return None;
            }
            break;
        };
        let item = strip_comment(item);
        if !is_name(item) {
            return None;
        }
        let item = unquote(item);
        // Double quotes would read a `\` as an escape.
        let quote = if item.contains(['"', '\\']) {
            '\''
        } else {
            '"'
        };
        items.push(format!("{quote}{item}{quote}"));
        used = at + 1;
    }
    (!items.is_empty()).then(|| (format!("[{}]", items.join(", ")), used))
}

/// Join YAML block scalars (`>`, `|`, with chomp/indent markers), block lists, and quoted or
/// bracketed values that span lines into one logical line each (`key: text`; a literal block keeps its newlines), so the
/// line-based frontmatter reader sees the value instead of its continuation lines.
pub(super) fn fold_yaml_multiline(front: &str) -> Vec<String> {
    fn indent_of(line: &str) -> usize {
        line.chars().take_while(|ch| ch.is_whitespace()).count()
    }
    let lines: Vec<&str> = front.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        let trimmed = line.trim();
        let Some((key, value)) = line.split_once(':') else {
            out.push(line.to_string());
            continue;
        };
        if trimmed.is_empty() || trimmed.starts_with('#') {
            out.push(line.to_string());
            continue;
        }
        let value = value.trim();
        let key_indent = indent_of(line);
        let is_block = (value.starts_with('>') || value.starts_with('|'))
            && value.len() <= 3
            && value[1..]
                .chars()
                .all(|ch| matches!(ch, '+' | '-' | '0'..='9'));
        // A limit is a list of names, so its block scalar stays unread and rejects the skill.
        if is_block && !super::names_limit(line) {
            let literal = value.starts_with('|');
            let mut body: Vec<&str> = Vec::new();
            while i < lines.len() {
                let next = lines[i];
                if !next.trim().is_empty() && indent_of(next) <= key_indent {
                    break;
                }
                body.push(next);
                i += 1;
            }
            let min_indent = body
                .iter()
                .filter(|l| !l.trim().is_empty())
                .map(|l| indent_of(l))
                .min()
                .unwrap_or(0);
            let stripped: Vec<String> = body
                .iter()
                .map(|l| {
                    l.chars()
                        .skip(min_indent)
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .collect();
            let text = if literal {
                stripped.join("\n")
            } else {
                let mut folded = String::new();
                for l in &stripped {
                    if l.is_empty() {
                        folded.push('\n');
                    } else {
                        if !folded.is_empty() && !folded.ends_with('\n') {
                            folded.push(' ');
                        }
                        folded.push_str(l);
                    }
                }
                folded
            };
            out.push(format!("{key}: {}", text.trim()));
            continue;
        }
        if strip_comment(value).is_empty() {
            if let Some((list, used)) = block_list(&lines[i..], key_indent) {
                i += used;
                out.push(format!("{key}: {list}"));
                continue;
            }
        }
        // A quoted or bracketed value that has not closed on its line goes on in the next ones.
        if value.starts_with(['[', '"', '\'']) {
            let mut scan = Scan::default();
            let mut joined = scan.read(value).trim_end().to_string();
            let mut j = i;
            // A line that names a limit is never taken into the value above it.
            while !scan.closed && j < lines.len() && !super::names_limit(lines[j]) {
                let part = format!(" {}", lines[j].trim());
                joined.push_str(scan.read(&part).trim_end());
                j += 1;
            }
            if j > i && scan.is_whole() {
                i = j;
                out.push(format!("{key}: {joined}"));
                continue;
            }
        }
        out.push(line.to_string());
    }
    out
}

/// The text from its first character that can open a frontmatter block: past a byte-order mark and
/// blank lines.
pub(crate) fn frontmatter_head(text: &str) -> &str {
    text.trim_start_matches(['\u{feff}', '\n', '\r', ' '])
}

/// Split a `---`-delimited YAML frontmatter block from the markdown body.
pub(super) fn split_yaml(text: &str) -> Result<(&str, &str), SkillError> {
    let trimmed = frontmatter_head(text);
    let after_open = trimmed.strip_prefix("---").ok_or_else(|| {
        SkillError::Frontmatter("missing opening '---' frontmatter delimiter".to_string())
    })?;
    let after_open_line = match after_open.find('\n') {
        Some(idx) => &after_open[idx + 1..],
        None => {
            return Err(SkillError::Frontmatter(
                "missing closing '---' frontmatter delimiter".to_string(),
            ))
        }
    };
    // Find a line that is exactly `---`.
    let mut offset = 0;
    for line in after_open_line.split_inclusive('\n') {
        if line.trim_end_matches(['\n', '\r']).trim() == "---" {
            // YAML ends the block only at an unindented `---`; cutting here could drop a limit.
            if !line.starts_with('-') {
                return Err(SkillError::Frontmatter(
                    "an indented '---' line inside the frontmatter".to_string(),
                ));
            }
            let front = &after_open_line[..offset];
            let body = &after_open_line[offset + line.len()..];
            return Ok((front, body));
        }
        offset += line.len();
    }
    Err(SkillError::Frontmatter(
        "missing closing '---' frontmatter delimiter".to_string(),
    ))
}

/// Extract the TOML frontmatter delimited by `+++` lines from a markdown file.
pub(super) fn extract_frontmatter(text: &str) -> Result<&str, SkillError> {
    // Find the opening delimiter (allowing leading whitespace/blank lines).
    let trimmed_start = frontmatter_head(text);
    let after_open = trimmed_start.strip_prefix("+++").ok_or_else(|| {
        SkillError::Frontmatter("missing opening '+++' frontmatter delimiter".to_string())
    })?;
    // The opening +++ should be on its own line; skip to the next newline.
    let after_open_line = match after_open.find('\n') {
        Some(idx) => &after_open[idx + 1..],
        None => {
            return Err(SkillError::Frontmatter(
                "missing closing '+++' frontmatter delimiter".to_string(),
            ))
        }
    };

    // Find the closing delimiter line.
    let close_rel = find_closing_delim(after_open_line).ok_or_else(|| {
        SkillError::Frontmatter("missing closing '+++' frontmatter delimiter".to_string())
    })?;

    Ok(&after_open_line[..close_rel])
}

/// Find the byte offset of a line that consists solely of `+++` (ignoring
/// surrounding whitespace). Returns the offset where the frontmatter content
/// ends.
pub(super) fn find_closing_delim(body: &str) -> Option<usize> {
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        if line.trim_end_matches(['\n', '\r']).trim() == "+++" {
            return Some(offset);
        }
        offset += line.len();
    }
    None
}
