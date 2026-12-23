use std::path::Path;

use rightkit_repo_graph::diagnostic_problem::{normalize_message, Problem};
use serde_json::Value;

const MESSAGE_CHARS: usize = 300;

pub fn relative_path(root: &Path, path: &str) -> String {
    let strip = |text: &str| text.trim().replace('\\', "/").replace("//?/", "");
    let path = strip(path);
    let root_text = strip(&root.to_string_lossy());
    let root_text = root_text.trim_end_matches('/');
    let prefix = root_text.len();
    if !root_text.is_empty()
        && path.len() > prefix
        && path.is_char_boundary(prefix)
        && path[..prefix].eq_ignore_ascii_case(root_text)
        && path.as_bytes().get(prefix) == Some(&b'/')
    {
        return path[prefix + 1..].to_owned();
    }
    path.trim_start_matches("./").to_owned()
}

fn colon_location(line: &str) -> Option<(&str, u32, &str)> {
    for (index, _) in line.match_indices(':') {
        if index < 2 {
            continue;
        }
        let tail = &line[index + 1..];
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            continue;
        }
        let number = tail[..digits].parse().ok()?;
        let mut after = &tail[digits..];
        if let Some(column) = after.strip_prefix(':') {
            let column_digits = column.bytes().take_while(u8::is_ascii_digit).count();
            after = &column[column_digits..];
        }
        return Some((
            &line[..index],
            number,
            after.trim_start_matches([':', ' ', '-']),
        ));
    }
    None
}

fn paren_location(line: &str) -> Option<(&str, u32, &str)> {
    let open = line.find('(')?;
    let close = open + line[open..].find(')')?;
    let (row, column) = line[open + 1..close].split_once(',')?;
    let number = row.trim().parse().ok()?;
    column.trim().parse::<u32>().ok()?;
    let path = &line[..open];
    if !path.contains('.') {
        return None;
    }
    Some((
        path,
        number,
        line[close + 1..].trim_start_matches([':', ' ', '-']),
    ))
}

fn is_code(word: &str) -> bool {
    word.len() >= 2
        && word.chars().all(|c| c.is_ascii_alphanumeric())
        && word.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && word.chars().next_back().is_some_and(|c| c.is_ascii_digit())
}

fn trailing_rule(message: &str) -> Option<(String, String)> {
    let trimmed = message.trim_end();
    for (open, close) in [('(', ')'), ('[', ']')] {
        if let Some(body) = trimmed.strip_suffix(close) {
            if let Some(index) = body.rfind(open) {
                let rule = &body[index + 1..];
                if !rule.is_empty()
                    && rule
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '/' | '.'))
                {
                    return Some((rule.to_owned(), body[..index].trim_end().to_owned()));
                }
            }
        }
    }
    None
}

fn describe(rest: &str) -> Option<(String, String)> {
    let lower = rest.to_ascii_lowercase();
    let severity = ["error", "warning", "warn"]
        .iter()
        .find(|name| lower.starts_with(**name))
        .map(|name| name.len());
    let first = rest.split_whitespace().next().unwrap_or_default();
    let (mut code, mut message) = match severity {
        Some(length) => {
            let after = rest[length..].trim_start();
            if let Some(bracketed) = after.strip_prefix('[') {
                let (code, tail) = bracketed.split_once(']')?;
                (
                    code.to_owned(),
                    tail.trim_start_matches([':', ' ']).to_owned(),
                )
            } else {
                let after = after.trim_start_matches([':', ' ', '-']);
                let word = after.split_whitespace().next().unwrap_or_default();
                let bare = word.trim_end_matches(':');
                if is_code(bare) {
                    (
                        bare.to_owned(),
                        after[word.len()..]
                            .trim_start_matches([':', ' '])
                            .to_owned(),
                    )
                } else {
                    (String::new(), after.to_owned())
                }
            }
        }
        None if is_code(first.trim_end_matches(':')) => (
            first.trim_end_matches(':').to_owned(),
            rest[first.len()..].trim_start().to_owned(),
        ),
        None => return None,
    };
    if let Some((rule, stripped)) = trailing_rule(&message) {
        if code.is_empty() {
            code = rule;
        }
        message = stripped;
    }
    if message.is_empty() && code.is_empty() {
        return None;
    }
    Some((code, message.chars().take(MESSAGE_CHARS).collect()))
}

struct Found {
    code: String,
    message: String,
    path: String,
    line: u32,
}

fn diff_header(line: &str) -> Option<(&str, u32)> {
    let located = line
        .strip_prefix("Diff in ")?
        .trim_end()
        .strip_suffix(':')?;
    let (path, number) = located.rsplit_once(':')?;
    Some((path, number.parse().ok()?))
}

fn json_findings(tool: &str, value: &Value, root: &Path) -> Option<Vec<Found>> {
    let found = |path: &Value, line: u64, code: &Value, message: &Value| -> Option<Found> {
        Some(Found {
            code: code.as_str().unwrap_or_default().to_owned(),
            message: message.as_str()?.chars().take(MESSAGE_CHARS).collect(),
            path: relative_path(root, path.as_str()?),
            line: u32::try_from(line).unwrap_or(u32::MAX),
        })
    };
    match tool {
        "pyright" => value["generalDiagnostics"]
            .as_array()?
            .iter()
            .map(|item| {
                let line = item["range"]["start"]["line"].as_u64()?;
                found(
                    &item["file"],
                    line.saturating_add(1),
                    &item["rule"],
                    &item["message"],
                )
            })
            .collect(),
        "ruff" => value
            .as_array()?
            .iter()
            .map(|item| {
                found(
                    &item["filename"],
                    item["location"]["row"].as_u64()?,
                    &item["code"],
                    &item["message"],
                )
            })
            .collect(),
        "swiftlint" => value
            .as_array()?
            .iter()
            .map(|item| {
                found(
                    &item["file"],
                    item["line"].as_u64().unwrap_or(0),
                    &item["rule_id"],
                    &item["reason"],
                )
            })
            .collect(),
        "eslint" => {
            let mut all = Vec::new();
            for file in value.as_array()? {
                for item in file["messages"].as_array()? {
                    all.push(found(
                        &file["filePath"],
                        item["line"].as_u64().unwrap_or(0),
                        &item["ruleId"],
                        &item["message"],
                    )?);
                }
            }
            Some(all)
        }
        _ => None,
    }
}

fn text_findings(output: &str, root: &Path) -> Vec<Found> {
    let mut found: Vec<Found> = Vec::new();
    let mut held: Option<(String, String)> = None;
    let mut in_diff = false;
    for raw in output.lines() {
        if let Some((path, number)) = diff_header(raw) {
            in_diff = true;
            found.push(Found {
                code: "fmt".to_owned(),
                message: "formatting differs from rustfmt".to_owned(),
                path: relative_path(root, path),
                line: number,
            });
            continue;
        }
        if in_diff && (raw.is_empty() || raw.starts_with(['-', '+', ' '])) {
            continue;
        }
        in_diff = false;
        let line = raw.trim();
        if let Some(arrow) = line.strip_prefix("-->") {
            if let (Some((code, message)), Some((path, number, _))) =
                (held.take(), colon_location(arrow.trim()))
            {
                found.push(Found {
                    code,
                    message,
                    path: relative_path(root, path),
                    line: number,
                });
            }
            continue;
        }
        let located = colon_location(line).or_else(|| paren_location(line));
        match located {
            Some((path, number, rest)) => {
                if let Some((code, message)) = describe(rest) {
                    found.push(Found {
                        code,
                        message,
                        path: relative_path(root, path),
                        line: number,
                    });
                }
            }
            None => {
                let lower = line.to_ascii_lowercase();
                if lower.starts_with("error") || lower.starts_with("warning") {
                    held = describe(line);
                }
            }
        }
    }
    found
}

pub fn parse_problems(
    tool: &str,
    output: &str,
    exit_code: Option<i32>,
    root: &Path,
) -> Option<Vec<Problem>> {
    let found = match tool {
        "pyright" | "ruff" | "eslint" | "swiftlint" => {
            json_findings(tool, &serde_json::from_str::<Value>(output).ok()?, root)?
        }
        _ => text_findings(output, root),
    };
    if found.is_empty() && exit_code != Some(0) {
        return None;
    }
    let mut seen: Vec<(String, String, String)> = Vec::new();
    let problems = found
        .into_iter()
        .map(|item| {
            let key = (
                item.path.clone(),
                item.code.clone(),
                normalize_message(&item.message),
            );
            let ordinal = seen.iter().filter(|prior| **prior == key).count();
            seen.push(key);
            let symbol = item.path.rsplit('/').next().unwrap_or_default().to_owned();
            Problem {
                tool: tool.to_owned(),
                code: item.code,
                enclosing_symbol: symbol,
                message: item.message,
                path: item.path,
                line: item.line,
                ordinal: u32::try_from(ordinal).unwrap_or(u32::MAX),
            }
        })
        .collect();
    Some(problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_under_the_root_is_made_relative() {
        let root = Path::new("/repo");
        assert_eq!(relative_path(root, "/repo/src/a.rs"), "src/a.rs");
        assert_eq!(relative_path(root, "./src/a.rs"), "src/a.rs");
        assert_eq!(relative_path(root, "/repository/a.rs"), "/repository/a.rs");
    }
}
