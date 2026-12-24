//! Claim rules over the numbers of a text. Two readings exist, each with its own stored annotations:
//!
//! - [`number_problems`]: a claim states a number as a literal (`96`, `2,300`, `96%`) and may give its
//!   exact span. Currency signs are outside the literal.
//! - [`span_states_number`] and [`unbound_numbers`]: a claim gives a span that must hold one whole
//!   [`numbers`](crate::numbers) token.
//!
//! In both, a claim over part of a number covers nothing. Positions are Unicode scalar values, end
//! exclusive.

use crate::numbers::{canonical, follows_bare_point, magnitude_suffix_len, tokens, ungroup, Token};

/// Number words [`number_problems`] flags, lowercase: two upward, including the teens, the tens, hundred,
/// thousand, million, billion, dozen and half. `one`, articles and ordinals are not flagged. A number word
/// is never covered by a claim: the number is written as digits and annotated.
pub const FLAGGED_NUMBER_WORDS: &[&str] = &[
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
    "twenty",
    "thirty",
    "forty",
    "fifty",
    "sixty",
    "seventy",
    "eighty",
    "ninety",
    "hundred",
    "thousand",
    "million",
    "billion",
    "dozen",
    "half",
];

/// Canonical form of `-?[0-9]+(\.[0-9]+)?` (ASCII digits): no leading zeros, no trailing fractional zeros,
/// no sign on zero. `None` when the text is not in that grammar. The grammar `rightkit-review` compares
/// claim values with.
pub fn canonical_plain(raw: &str) -> Option<String> {
    let (negative, unsigned) = match raw.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, raw),
    };
    let (whole, fraction) = match unsigned.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (unsigned, None),
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || fraction.is_some_and(|part| !digits(part)) {
        return None;
    }
    let whole = whole.trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let fraction = fraction.unwrap_or("").trim_end_matches('0');
    let zero = whole == "0" && fraction.is_empty();
    let mut out = String::new();
    if negative && !zero {
        out.push('-');
    }
    out.push_str(whole);
    if !fraction.is_empty() {
        out.push('.');
        out.push_str(fraction);
    }
    Some(out)
}

/// The canonical decimal a number literal states: an optional trailing `%` (or U+FF05) is dropped, valid
/// thousands commas are removed, then [`canonical_plain`] applies. `None` for anything else, including
/// non-ASCII digits and two decimal points.
pub fn literal_value(literal: &str) -> Option<String> {
    let body = literal.strip_suffix(['%', '\u{FF05}']).unwrap_or(literal);
    let (whole, fraction) = match body.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (body, None),
    };
    let whole = ungroup(whole)?;
    match fraction {
        Some(fraction) => canonical_plain(&format!("{whole}.{fraction}")),
        None => canonical_plain(&whole),
    }
}

/// One run found in the text, with its span and exact text.
struct Run {
    start: usize,
    end: usize,
    text: String,
}

/// Every digit run. A run starts at a `char::is_numeric` character and continues over numeric characters
/// and over a single `.` or `,` that sits between two numeric characters; one `%` or U+FF05 directly after
/// it belongs to the run.
fn digit_runs(chars: &[char]) -> Vec<Run> {
    let n = chars.len();
    let mut runs = Vec::new();
    let mut index = 0;
    while index < n {
        if !chars[index].is_numeric() {
            index += 1;
            continue;
        }
        let start = index;
        index += 1;
        while index < n {
            let numeric = chars[index].is_numeric();
            let joined = matches!(chars[index], '.' | ',')
                && chars.get(index + 1).is_some_and(|c| c.is_numeric());
            if numeric || joined {
                index += 1;
            } else {
                break;
            }
        }
        if chars
            .get(index)
            .is_some_and(|c| matches!(c, '%' | '\u{FF05}'))
        {
            index += 1;
        }
        runs.push(Run {
            start,
            end: index,
            text: chars[start..index].iter().collect(),
        });
    }
    runs
}

/// Every whole word of ASCII letters that is a flagged number word (case-insensitive).
fn word_runs(chars: &[char]) -> Vec<Run> {
    let mut runs = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if !chars[index].is_ascii_alphabetic() {
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len() && chars[index].is_ascii_alphabetic() {
            index += 1;
        }
        let text: String = chars[start..index].iter().collect();
        if FLAGGED_NUMBER_WORDS.contains(&text.to_ascii_lowercase().as_str()) {
            runs.push(Run {
                start,
                end: index,
                text,
            });
        }
    }
    runs
}

/// What one claim says about a number of the text.
#[derive(Debug, Clone, Copy)]
pub struct NumberClaim<'a> {
    /// The number exactly as written in the text.
    pub literal: &'a str,
    /// The value the claim's proof must state.
    pub value: &'a str,
    /// With `end`, the claim covers only the number at this span; without both, every run equal to `literal`.
    pub start: Option<usize>,
    pub end: Option<usize>,
}

/// Why the numbers of `text` are not all claimed; empty when they are.
///
/// A claim covers a digit run when its literal equals the run's text exactly and states the claim's own
/// value; with a span it covers only the run at exactly that span. A claim whose literal does not state its
/// value, whose span holds another text, or whose literal is not a plain number, is a problem too: the
/// number in the text must be the number the proof is checked against. A run that is only part of a number
/// (followed by `k`, `m` or `bn`, or after a bare decimal point) is a problem whatever claims it. Every
/// flagged number word is a problem. Roman numerals and digits `char::is_numeric` does not know are not
/// detected.
pub fn number_problems(text: &str, claims: &[NumberClaim<'_>]) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let runs = digit_runs(&chars);
    let mut problems = Vec::new();
    let mut covers: Vec<(&str, Option<(usize, usize)>)> = Vec::new();
    for (index, claim) in claims.iter().enumerate() {
        let literal = claim.literal;
        let span = match (claim.start, claim.end) {
            (Some(start), Some(end)) => Some((start, end)),
            (None, None) => None,
            _ => {
                problems.push(format!("claim {index} gives only one of start and end"));
                continue;
            }
        };
        match (literal_value(literal), canonical_plain(claim.value)) {
            (Some(stated), Some(claimed)) if stated == claimed => {}
            (Some(stated), Some(claimed)) => {
                problems.push(format!(
                    "claim {index} literal `{literal}` is {stated} but its value is {claimed}"
                ));
                continue;
            }
            _ => {
                problems.push(format!(
                    "claim {index} literal `{literal}` or value `{}` is not a plain decimal",
                    claim.value
                ));
                continue;
            }
        }
        if let Some((start, end)) = span {
            match runs.iter().find(|r| r.start == start && r.end == end) {
                None => {
                    problems.push(format!(
                        "claim {index} span {start}..{end} holds no number in the text"
                    ));
                    continue;
                }
                Some(run) if run.text != literal => {
                    problems.push(format!(
                        "claim {index} span {start}..{end} holds `{}`, not its literal `{literal}`",
                        run.text
                    ));
                    continue;
                }
                Some(_) => {}
            }
        }
        covers.push((literal, span));
    }
    for run in &runs {
        let suffix = magnitude_suffix_len(&chars, run.end);
        if suffix > 0 || follows_bare_point(&chars, run.start) {
            let start = if suffix > 0 { run.start } else { run.start - 1 };
            let whole: String = chars[start..run.end + suffix].iter().collect();
            problems.push(format!(
                "number `{whole}` at {start}..{} cannot be claimed by its digits alone; write it in full digits",
                run.end + suffix
            ));
            continue;
        }
        let covered = covers.iter().any(|(literal, span)| match span {
            Some(span) => *span == (run.start, run.end),
            None => *literal == run.text,
        });
        if !covered {
            problems.push(format!(
                "number `{}` at {}..{} has no claim annotation covering it",
                run.text, run.start, run.end
            ));
        }
    }
    for word in word_runs(&chars) {
        problems.push(format!(
            "number word `{}` at {}..{} is a number with no claim annotation; write it as digits and annotate it",
            word.text, word.start, word.end
        ));
    }
    problems
}

/// The span a claim must contain to cover `token`: the token without a leading currency sign or a trailing
/// `%`, neither of which changes its value.
fn core(token: &Token) -> (usize, usize) {
    let sign = usize::from(token.text.starts_with(['$', '£', '€']));
    let percent = usize::from(token.text.ends_with('%'));
    (token.start + sign, token.end - percent)
}

/// True when `start..end` of `text` states `value`: the span touches exactly one numeric token, holds that
/// whole token and the token's value equals `value`. `1,240` over `21,240`, `96` over `96 of 120` and `1.2`
/// over `1.2k` are all false. The token is read from the whole text, never from the slice.
pub fn span_states_number(text: &str, start: usize, end: usize, value: &str) -> bool {
    if start >= end || end > text.chars().count() {
        return false;
    }
    let all = tokens(text);
    let mut touched = all.iter().filter(|t| t.start < end && start < t.end);
    let (Some(token), None) = (touched.next(), touched.next()) else {
        return false;
    };
    let (from, to) = core(token);
    start <= from && to <= end && token.value.is_some() && token.value == canonical(value)
}

/// The numeric tokens of `text` that no span holds whole, in order. Overlapping a token is not holding it.
pub fn unbound_numbers(text: &str, spans: &[(usize, usize)]) -> Vec<Token> {
    tokens(text)
        .into_iter()
        .filter(|token| {
            let (from, to) = core(token);
            !spans.iter().any(|&(start, end)| start <= from && to <= end)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_over_part_of_a_number_states_nothing() {
        // `21,240`, `96 of 120`, `1.2k`, `.5`, `ninety` and `someone`.
        assert!(!span_states_number("21,240", 1, 6, "1240"));
        assert!(!span_states_number("96 of 120", 0, 9, "96"));
        assert!(!span_states_number("1.2k", 0, 3, "1.2"));
        assert!(!span_states_number(".5", 1, 2, "5"));
        assert!(!span_states_number("ninety", 0, 4, "9"));
        assert!(!span_states_number("someone", 4, 7, "1"));
        assert!(!span_states_number("12,34", 0, 5, "1234"));
        assert!(span_states_number("21,240", 0, 6, "21240"));
        assert!(span_states_number("$1,240 up", 1, 9, "1240"));
        assert!(span_states_number("12%", 0, 2, "12"));
    }

    #[test]
    fn overlap_does_not_bind_a_number() {
        let unbound = unbound_numbers("21,240 and ９", &[(1, 6)]);
        let found: Vec<&str> = unbound.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(found, ["21,240", "９"]);
    }

    #[test]
    fn digits_of_a_longer_number_are_not_claimable() {
        for (text, literal) in [("made $5m", "5"), ("1.2k views", "1.2"), ("$.5 each", "5")] {
            let claim = NumberClaim {
                literal,
                value: literal,
                start: None,
                end: None,
            };
            assert_eq!(number_problems(text, &[claim]).len(), 1, "{text}");
        }
        let claim = NumberClaim {
            literal: "5",
            value: "5",
            start: None,
            end: None,
        };
        assert!(number_problems("No.5 in 5 min", &[claim]).is_empty());
    }
}
