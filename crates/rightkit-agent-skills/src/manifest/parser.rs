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

/// A plain YAML value without its trailing `# comment`. A quoted value ends at its closing quote.
pub(super) fn strip_comment(value: &str) -> &str {
    let value = value.trim();
    if let Some(quote @ ('"' | '\'')) = value.chars().next() {
        return value[1..]
            .find(quote)
            .map_or(value, |close| &value[..close + 2]);
    }
    if value.starts_with('#') {
        return "";
    }
    value.find(" #").map_or(value, |at| value[..at].trim_end())
}

/// Parse a simple inline YAML list `[a, b, c]` into its elements. A comma inside quotes or
/// brackets belongs to its element.
pub(super) fn parse_inline_list(s: &str) -> Vec<String> {
    let s = s.trim();
    // A comment follows the closing bracket of a bracketed list, or a plain value.
    let s = match s.rfind(']') {
        Some(end) if s.starts_with('[') && s[end + 1..].trim_start().starts_with('#') => {
            &s[..=end]
        }
        _ if !s.starts_with(['[', '"', '\'']) => strip_comment(s),
        _ => s,
    };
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
                items.push(&inner[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    items.push(&inner[start..]);
    items
        .into_iter()
        .map(|item| unquote(item.trim()))
        .filter(|item| !item.is_empty())
        .collect()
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
        let item = trimmed
            .strip_prefix("- ")
            .filter(|_| indent >= key_indent);
        let Some(item) = item else {
            // A deeper line continues the last item, so the list is not one of plain names.
            if indent > key_indent {
                return None;
            }
            break;
        };
        let item = strip_comment(item);
        if item.starts_with(['{', '[']) || item.ends_with(':') {
            return None;
        }
        if !item.starts_with(['"', '\'']) && item.contains(": ") {
            return None;
        }
        let item = unquote(item);
        let quote = if item.contains('"') { '\'' } else { '"' };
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
        if is_block {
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
        if value.starts_with('[') && !strip_comment(value).ends_with(']') {
            let mut joined = strip_comment(value).to_string();
            let mut j = i;
            while j < lines.len() && !joined.ends_with(']') {
                joined.push(' ');
                joined.push_str(strip_comment(lines[j]));
                j += 1;
                joined.truncate(joined.trim_end().len());
            }
            if joined.ends_with(']') {
                i = j;
                out.push(format!("{key}: {joined}"));
                continue;
            }
        }
        if let Some(quote) = value.chars().next().filter(|ch| matches!(*ch, '"' | '\'')) {
            if !(value.len() >= 2 && value.ends_with(quote)) {
                let mut joined = value.to_string();
                let mut j = i;
                let mut closed = false;
                while j < lines.len() {
                    let piece = lines[j].trim();
                    j += 1;
                    joined.push(' ');
                    joined.push_str(piece);
                    if piece.ends_with(quote) {
                        closed = true;
                        break;
                    }
                }
                if closed {
                    i = j;
                    out.push(format!("{key}: {joined}"));
                    continue;
                }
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
