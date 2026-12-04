//! A bounded RFC 4180 reader written for this crate so that every cell is a zeroizing string made with exactly one
//! copy (no growth reallocations that would leave secret bytes behind) and every error names a line.

use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::model::Limits;

pub(crate) type Cell = Zeroizing<String>;

const MAX_COLUMNS: usize = 512;

pub(crate) struct Row {
    /// The line the row starts on (1-based).
    pub line: usize,
    pub cells: Vec<Cell>,
}

impl Row {
    pub fn record(&self) -> String {
        format!("line {}", self.line)
    }
}

/// Parse the whole input. Blank lines are skipped. The first row is returned with the rest.
pub(crate) fn parse(bytes: &[u8], limits: &Limits) -> Result<Vec<Row>> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooLarge {
            limit: limits.max_bytes,
        });
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(bytes);
    let text = match std::str::from_utf8(bytes) {
        Ok(t) => t,
        Err(e) => {
            let upto = bytes.get(..e.valid_up_to()).unwrap_or(&[]);
            let line = 1 + upto.iter().filter(|b| **b == b'\n').count();
            return Err(Error::format(
                format!("line {line}"),
                "the file is not UTF-8 text",
            ));
        }
    };
    let b = text.as_bytes();
    let mut rows: Vec<Row> = Vec::new();
    let mut i = 0usize;
    let mut line = 1usize;
    while i < b.len() {
        match (b.get(i), b.get(i + 1)) {
            (Some(b'\n'), _) => {
                i += 1;
                line += 1;
                continue;
            }
            (Some(b'\r'), Some(b'\n')) => {
                i += 2;
                line += 1;
                continue;
            }
            _ => {}
        }
        // One more row than max_items is allowed: the header.
        if rows.len() > limits.max_items.saturating_add(1) {
            return Err(Error::TooManyItems {
                limit: limits.max_items,
                at: format!("line {line}"),
            });
        }
        let row_line = line;
        let mut cells: Vec<Cell> = Vec::new();
        loop {
            if cells.len() >= MAX_COLUMNS {
                return Err(Error::format(
                    format!("line {row_line}"),
                    "more than 512 columns",
                ));
            }
            if b.get(i) == Some(&b'"') {
                let start = i + 1;
                let mut j = start;
                let mut escaped = false;
                loop {
                    match b.get(j) {
                        None => {
                            return Err(Error::format(
                                format!("line {row_line}"),
                                "a quoted field is never closed",
                            ))
                        }
                        Some(b'"') => {
                            if b.get(j + 1) == Some(&b'"') {
                                escaped = true;
                                j += 2;
                            } else {
                                break;
                            }
                        }
                        Some(b'\n') => {
                            line += 1;
                            j += 1;
                        }
                        Some(_) => j += 1,
                    }
                }
                if j - start > limits.max_field_len {
                    return Err(Error::format(
                        format!("line {row_line}"),
                        "a field is longer than the field limit",
                    ));
                }
                let inner = text
                    .get(start..j)
                    .ok_or_else(|| Error::format(format!("line {row_line}"), "bad quoting"))?;
                let cell = if escaped {
                    let mut out = String::with_capacity(inner.len());
                    let mut chars = inner.chars().peekable();
                    while let Some(c) = chars.next() {
                        out.push(c);
                        if c == '"' && chars.peek() == Some(&'"') {
                            chars.next();
                        }
                    }
                    out
                } else {
                    inner.to_string()
                };
                cells.push(Zeroizing::new(cell));
                i = j + 1;
                match (b.get(i), b.get(i + 1)) {
                    (Some(b','), _) => {
                        i += 1;
                        continue;
                    }
                    (Some(b'\n'), _) => {
                        i += 1;
                        line += 1;
                        break;
                    }
                    (Some(b'\r'), Some(b'\n')) => {
                        i += 2;
                        line += 1;
                        break;
                    }
                    (None, _) => break,
                    _ => {
                        return Err(Error::format(
                            format!("line {line}"),
                            "unexpected character after a closing quote",
                        ))
                    }
                }
            } else {
                let start = i;
                let mut j = i;
                while let Some(c) = b.get(j) {
                    if *c == b',' || *c == b'\n' {
                        break;
                    }
                    j += 1;
                }
                let mut end = j;
                if b.get(j) != Some(&b',') && end > start && b.get(end - 1) == Some(&b'\r') {
                    end -= 1;
                }
                if end - start > limits.max_field_len {
                    return Err(Error::format(
                        format!("line {row_line}"),
                        "a field is longer than the field limit",
                    ));
                }
                let raw = text
                    .get(start..end)
                    .ok_or_else(|| Error::format(format!("line {row_line}"), "bad field"))?;
                cells.push(Zeroizing::new(raw.to_string()));
                i = j;
                match b.get(i) {
                    Some(b',') => {
                        i += 1;
                        continue;
                    }
                    Some(_) => {
                        i += 1;
                        line += 1;
                        break;
                    }
                    None => break,
                }
            }
        }
        rows.push(Row {
            line: row_line,
            cells,
        });
    }
    Ok(rows)
}

/// The header row: which column is which. A column a format reads is marked used; any other column that holds
/// data in a row is reported as unmapped by its header name.
pub(crate) struct Header {
    names: Vec<String>,
    raw: Vec<String>,
    used: Vec<bool>,
}

impl Header {
    pub fn new(row: &Row) -> Header {
        let raw: Vec<String> = row
            .cells
            .iter()
            .map(|c| c.trim().chars().take(60).collect::<String>())
            .collect();
        let names = raw.iter().map(|r| r.to_lowercase()).collect();
        let used = vec![false; raw.len()];
        Header { names, raw, used }
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// The first unused column whose header is one of `aliases`; marks it used.
    pub fn find(&mut self, aliases: &[&str]) -> Option<usize> {
        let at = self.names.iter().enumerate().position(|(i, n)| {
            !self.used.get(i).copied().unwrap_or(true) && aliases.contains(&n.as_str())
        })?;
        if let Some(slot) = self.used.get_mut(at) {
            *slot = true;
        }
        Some(at)
    }

    /// Headers of unread columns that hold data in `row`.
    pub fn unmapped_in(&self, row: &Row) -> Vec<String> {
        self.used
            .iter()
            .enumerate()
            .filter(|(_, used)| !**used)
            .filter(|(i, _)| row.cells.get(*i).is_some_and(|c| !c.is_empty()))
            .map(|(i, _)| {
                let name = self.raw.get(i).map(String::as_str).unwrap_or("");
                if name.is_empty() {
                    format!("column {}", i + 1)
                } else {
                    format!("column `{name}`")
                }
            })
            .collect()
    }
}

/// The cell at `idx`, or the empty string.
pub(crate) fn cell(row: &Row, idx: Option<usize>) -> &str {
    idx.and_then(|i| row.cells.get(i))
        .map(|c| c.as_str())
        .unwrap_or("")
}

/// Split a URL list: a JSON array of strings, or text split on commas, semicolons and whitespace.
pub(crate) fn split_urls(text: &str) -> Vec<String> {
    let t = text.trim();
    if t.is_empty() {
        return Vec::new();
    }
    if t.starts_with('[') {
        if let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(t) {
            let all: Option<Vec<String>> = items
                .iter()
                .map(|v| v.as_str().map(str::to_string))
                .collect();
            if let Some(all) = all {
                return all.into_iter().filter(|u| !u.trim().is_empty()).collect();
            }
        }
    }
    t.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|u| !u.is_empty())
        .map(str::to_string)
        .collect()
}
