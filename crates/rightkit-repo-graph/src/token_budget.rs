//! Port of `blueprint/src/lib/token-budget.mjs` (Phase 7.4, two-budget tokens): the slice-time
//! estimate from evidence metadata, the resolution-time estimate from real bytes, trim-to-symbol,
//! the mandatory truncation receipt and syntax-aware chunking. Every function is pure except
//! `iso_timestamp`, which reads the system clock; the module never reads a file.

use serde::Serialize;
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

const CHARS_PER_TOKEN: f64 = 3.5;

/// Default cap on the bytes a resolved slice keeps.
pub const MAX_RETAINED_BYTES: usize = 256 * 1024;

/// Port of `charsToTokens`: a token is about 3.5 characters; the result is never below 1.
pub fn chars_to_tokens(chars: usize) -> u64 {
    if chars == 0 {
        return 1;
    }
    ((chars as f64 / CHARS_PER_TOKEN).round() as u64).max(1)
}

/// Port of `sliceTokens`: the line count of the evidence span, at least 1. It reads no file.
pub fn slice_tokens(evidence: Option<&Value>) -> u64 {
    let Some(evidence) = evidence else { return 1 };
    let start = evidence
        .get("startLine")
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    let end = evidence
        .get("endLine")
        .and_then(Value::as_f64)
        .unwrap_or(start);
    ((end - start + 1.0).max(1.0)) as u64
}

/// A line span, 1-based and inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LineSpan {
    pub start_line: usize,
    pub end_line: usize,
}

/// What `resolve_tokens` measured on real bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedTokens {
    pub tokens: u64,
    pub bytes: usize,
    pub lines: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span: Option<LineSpan>,
}

/// Port of `resolveTokens`: tokens, bytes and lines of text the caller has read. `span` is the
/// line range the text came from; it defaults to `1..lines`.
pub fn resolve_tokens(text: &str, span: Option<LineSpan>) -> ResolvedTokens {
    if text.is_empty() {
        return ResolvedTokens {
            tokens: 1,
            bytes: 0,
            lines: 0,
            span: None,
        };
    }
    let bytes = text.len();
    let lines = text.split('\n').count();
    ResolvedTokens {
        tokens: chars_to_tokens(bytes),
        bytes,
        lines,
        span: Some(span.unwrap_or(LineSpan {
            start_line: 1,
            end_line: lines,
        })),
    }
}

/// Result of `trim_to_symbol`: the snapped span and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolTrim {
    pub start_line: usize,
    pub end_line: usize,
    pub trimmed: bool,
    pub reason: &'static str,
}

/// Port of `trimToSymbol`: snaps a span to the nearest enclosing `{` line before it and the next
/// `}` or `;`-ended line after it, so the slice is a complete syntactic unit.
pub fn trim_to_symbol(lines: &[&str], start_line: usize, end_line: usize) -> SymbolTrim {
    if lines.is_empty() {
        return SymbolTrim {
            start_line: 1,
            end_line: 1,
            trimmed: false,
            reason: "no_lines",
        };
    }
    let total = lines.len();
    let in_start = start_line.clamp(1, total);
    let in_end = end_line.clamp(in_start, total);
    let brace_start = (0..in_start)
        .rev()
        .find(|index| lines[*index].contains('{'));
    let brace_end = (in_end - 1..total).find(|index| {
        let line = lines[*index];
        line.contains('}') || line.trim_end().ends_with(';')
    });
    let out_start = brace_start.map_or(in_start, |index| index + 1);
    let out_end = brace_end.map_or(in_end, |index| index + 1);
    let reason = match (brace_start, brace_end) {
        (Some(_), Some(_)) => "snapped_to_braces",
        (Some(_), None) => "snapped_to_open_brace",
        (None, Some(_)) => "snapped_to_close_or_semicolon",
        (None, None) => "no_trim_needed",
    };
    SymbolTrim {
        start_line: out_start,
        end_line: out_end,
        trimmed: out_start != in_start || out_end != in_end,
        reason,
    }
}

/// The proof that retained content is shorter than the original (`blueprint.truncation.v1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TruncationReceipt {
    pub schema: &'static str,
    pub retained_bytes: usize,
    pub original_bytes: usize,
    pub retained_lines: usize,
    pub original_lines: usize,
    pub retained_tokens: u64,
    pub original_tokens: u64,
    pub reason: String,
    pub symbol_boundary: bool,
    pub trimmed_at: String,
}

fn iso_timestamp() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64);
    iso_timestamp_from_millis(millis)
}

fn iso_timestamp_from_millis(millis: i64) -> String {
    let seconds = millis.div_euclid(1000);
    let fraction = millis.rem_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let second_of_day = seconds.rem_euclid(86_400);
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{fraction:03}Z",
        second_of_day / 3600,
        second_of_day % 3600 / 60,
        second_of_day % 60,
    )
}

/// Port of `truncationReceipt`. It is a caller bug to ask for one when nothing was dropped, so
/// that case is `None` here where the legacy function threw.
pub fn truncation_receipt(
    retained: &ResolvedTokens,
    original: &ResolvedTokens,
    reason: &str,
    symbol_boundary: bool,
) -> Option<TruncationReceipt> {
    if retained.bytes >= original.bytes {
        return None;
    }
    Some(TruncationReceipt {
        schema: "blueprint.truncation.v1",
        retained_bytes: retained.bytes,
        original_bytes: original.bytes,
        retained_lines: retained.lines,
        original_lines: original.lines,
        retained_tokens: retained.tokens,
        original_tokens: original.tokens,
        reason: reason.to_owned(),
        symbol_boundary,
        trimmed_at: iso_timestamp(),
    })
}

/// A resolved slice: the kept text, its span, what it measured and the receipt when bytes were
/// dropped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrimmedSlice {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_text: Option<String>,
    pub start_line: usize,
    pub end_line: usize,
    pub resolve: ResolvedTokens,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original: Option<ResolvedTokens>,
    pub receipt: Option<TruncationReceipt>,
    pub symbol_boundary: bool,
}

fn byte_capped(
    lines: &[&str],
    span: LineSpan,
    max_bytes: usize,
    reason: &str,
    symbol_boundary: bool,
    text: String,
    original: ResolvedTokens,
) -> TrimmedSlice {
    let LineSpan {
        start_line,
        end_line,
    } = span;
    let mut retained_bytes = 0usize;
    let mut retained_end = start_line - 1;
    for (index, line) in lines.iter().enumerate().take(end_line).skip(start_line - 1) {
        let line_bytes = line.len() + 1;
        if retained_bytes + line_bytes > max_bytes {
            break;
        }
        retained_bytes += line_bytes;
        retained_end = index + 1;
    }
    let trimmed_text =
        lines[(start_line - 1).min(lines.len())..retained_end.min(lines.len())].join("\n");
    let retained = resolve_tokens(
        &trimmed_text,
        Some(LineSpan {
            start_line,
            end_line: retained_end,
        }),
    );
    let receipt = truncation_receipt(&retained, &original, reason, symbol_boundary);
    TrimmedSlice {
        text: trimmed_text,
        original_text: Some(text),
        start_line,
        end_line: retained_end,
        resolve: retained,
        original: Some(original),
        receipt,
        symbol_boundary,
    }
}

/// Port of `applyTrimToSymbol`: snap a span to its symbol, then keep at most `max_bytes` of whole
/// lines, with a truncation receipt when bytes were dropped.
pub fn apply_trim_to_symbol(
    lines: &[&str],
    start_line: usize,
    end_line: usize,
    max_bytes: Option<usize>,
) -> TrimmedSlice {
    let max_bytes = max_bytes.unwrap_or(MAX_RETAINED_BYTES);
    let snapped = trim_to_symbol(lines, start_line, end_line);
    let from = (snapped.start_line - 1).min(lines.len());
    let to = snapped.end_line.min(lines.len()).max(from);
    let text = lines[from..to].join("\n");
    let original = resolve_tokens(
        &text,
        Some(LineSpan {
            start_line: snapped.start_line,
            end_line: snapped.end_line,
        }),
    );
    if original.bytes <= max_bytes {
        return TrimmedSlice {
            text,
            original_text: None,
            start_line: snapped.start_line,
            end_line: snapped.end_line,
            resolve: original,
            original: None,
            receipt: None,
            symbol_boundary: snapped.trimmed,
        };
    }
    byte_capped(
        lines,
        LineSpan {
            start_line: snapped.start_line,
            end_line: snapped.end_line,
        },
        max_bytes,
        "byte_cap",
        snapped.trimmed,
        text,
        original,
    )
}

/// A symbol span and, optionally, its parent's, for [`chunk_by_syntax`].
#[derive(Debug, Clone, Copy, Default)]
pub struct SymbolSpans {
    pub symbol: Option<LineSpan>,
    pub parent: Option<LineSpan>,
}

/// Port of `chunkBySyntax`: the text of the enclosing symbol's exact span (else its parent's,
/// else the whole text), trimmed only at line boundaries, with a mandatory receipt when bytes
/// are dropped.
pub fn chunk_by_syntax(text: &str, spans: SymbolSpans, max_bytes: Option<usize>) -> TrimmedSlice {
    let max_bytes = max_bytes.unwrap_or(MAX_RETAINED_BYTES);
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let span = spans.symbol.or(spans.parent).unwrap_or(LineSpan {
        start_line: 1,
        end_line: lines.len(),
    });
    let start_line = span.start_line.clamp(1, lines.len());
    let end_line = span.end_line.min(lines.len()).max(start_line);
    let chunk = lines[start_line - 1..end_line].join("\n");
    let original = resolve_tokens(
        &chunk,
        Some(LineSpan {
            start_line,
            end_line,
        }),
    );
    let symbol_boundary = spans.symbol.is_some();
    if original.bytes <= max_bytes {
        return TrimmedSlice {
            text: chunk,
            original_text: None,
            start_line,
            end_line,
            resolve: original,
            original: None,
            receipt: None,
            symbol_boundary,
        };
    }
    byte_capped(
        &lines,
        LineSpan {
            start_line,
            end_line,
        },
        max_bytes,
        "syntax_chunk_byte_cap",
        symbol_boundary,
        chunk,
        original,
    )
}

#[cfg(test)]
mod one_line_cap_tests {
    use super::*;

    #[test]
    fn a_single_line_over_the_cap_is_dropped_with_a_receipt() {
        let long = "x".repeat(300_000);
        let trimmed = apply_trim_to_symbol(&[long.as_str()], 1, 1, None);
        assert!(trimmed.text.len() <= MAX_RETAINED_BYTES);
        assert!(trimmed.receipt.is_some());
    }

    #[test]
    fn iso_timestamp_formats_epoch_millis_with_milliseconds() {
        assert_eq!(
            iso_timestamp_from_millis(1_700_000_000_000),
            "2023-11-14T22:13:20.000Z"
        );
        assert_eq!(iso_timestamp_from_millis(1_234), "1970-01-01T00:00:01.234Z");
    }
}
