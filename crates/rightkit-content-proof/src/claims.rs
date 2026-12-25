//! Claim rules over the numbers of a text. Two readings exist, each with its own stored annotations:
//!
//! - [`number_problems`]: a claim states a number as a literal (`96`, `2,300`, `96%`) and may give its
//!   exact span. Currency signs are outside the literal.
//! - [`span_states_number`] and [`unbound_numbers`]: a claim gives a span that must hold one whole
//!   [`numbers`](crate::numbers) token.
//!
//! In both, a claim over part of a number covers nothing: a magnitude (`4K`, `5 M`) is part of its number.
//! In both, a percentage is covered only by a claim whose unit is a percent unit of the host, and such a
//! claim covers only a percentage. Positions are Unicode scalar values, end exclusive.

use crate::numbers::{
    canonical, follows_bare_point, magnitude_suffix_len, percent_follows, styled_as, tokens,
    ungroup, Token,
};

/// Number words [`number_problems`] flags, lowercase: two upward, including the teens, the tens, hundred,
/// thousand, million, billion, trillion, lakh, crore, dozen, half, their plurals, `twice` and `thrice`.
/// `one`, articles and ordinals are not flagged. A number word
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
    "trillion",
    "lakh",
    "crore",
    "hundreds",
    "thousands",
    "millions",
    "billions",
    "trillions",
    "lakhs",
    "crores",
    "dozens",
    "twice",
    "thrice",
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

/// The canonical decimal a number literal states: an optional trailing `%` (or U+FF05) is dropped, then
/// either a magnitude abbreviation is applied (`4K` is 4000) or valid grouping commas are removed and
/// [`canonical_plain`] applies. `None` for anything else, including non-ASCII digits and two decimal points.
pub fn literal_value(literal: &str) -> Option<String> {
    let body = literal.strip_suffix(['%', '\u{FF05}']).unwrap_or(literal);
    if body.ends_with(char::is_alphabetic) {
        return body
            .starts_with(|c: char| c.is_ascii_digit())
            .then(|| canonical(body))
            .flatten();
    }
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
/// and over a single `.` or `,` that sits between two numeric characters; a magnitude and then one `%` or
/// U+FF05 directly after it belong to the run.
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
        index += magnitude_suffix_len(chars, index);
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

/// Every whole word of ASCII or styled letters that is a flagged number word (case-insensitive).
fn word_runs(chars: &[char]) -> Vec<Run> {
    let letter = |c: char| styled_as(c).unwrap_or(c).is_ascii_alphabetic();
    let mut runs = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if !letter(chars[index]) {
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len() && letter(chars[index]) {
            index += 1;
        }
        let text: String = chars[start..index].iter().collect();
        let plain: String = text
            .chars()
            .map(|c| styled_as(c).unwrap_or(c).to_ascii_lowercase())
            .collect();
        if FLAGGED_NUMBER_WORDS.contains(&plain.as_str()) {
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
    /// The claim's unit is one of the host's percent units.
    pub percent: bool,
}

/// A claim that holds: its literal, its span when it names one, and whether it is a percent claim.
type Cover<'a> = (&'a str, Option<(usize, usize)>, bool);

/// Why the numbers of `text` are not all claimed; empty when they are.
///
/// A claim covers a digit run when its literal equals the run's text exactly and states the claim's own
/// value; with a span it covers only the run at exactly that span. A claim whose literal does not state its
/// value, whose span holds another text, or whose literal is not a plain number, is a problem too: the
/// number in the text must be the number the proof is checked against. A magnitude is part of its run, so
/// `4K` is covered by the literal `4K` (value 4000) and never by `4`. A percentage (`%` or the word) is
/// covered only by a percent claim, and a percent claim covers nothing else. A run after a bare decimal
/// point is a problem whatever claims it. Every flagged number word is a problem. Roman numerals and digits
/// `char::is_numeric` does not know are not detected.
pub fn number_problems(text: &str, claims: &[NumberClaim<'_>]) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let runs = digit_runs(&chars);
    let mut problems = Vec::new();
    let mut covers: Vec<Cover<'_>> = Vec::new();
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
        covers.push((literal, span, claim.percent));
    }
    for run in &runs {
        if follows_bare_point(&chars, run.start) {
            let start = run.start - 1;
            let whole: String = chars[start..run.end].iter().collect();
            problems.push(format!(
                "number `{whole}` at {start}..{} cannot be claimed by its digits alone; write it in full digits",
                run.end
            ));
            continue;
        }
        let marked = run.text.ends_with(['%', '\u{FF05}']) || percent_follows(&chars, run.end);
        let mut units = covers
            .iter()
            .filter(|(literal, span, _)| match span {
                Some(span) => *span == (run.start, run.end),
                None => *literal == run.text,
            })
            .map(|cover| cover.2)
            .peekable();
        if units.peek().is_none() {
            let hint = if !run.text.contains(char::is_alphabetic) {
                String::new()
            } else if literal_value(&run.text).is_some() {
                format!(
                    "; claim the whole token `{}` with its suffix, a claim for its digits alone does not cover it",
                    run.text
                )
            } else {
                "; write it in full digits".to_string()
            };
            problems.push(format!(
                "number `{}` at {}..{} has no claim annotation covering it{hint}",
                run.text, run.start, run.end
            ));
        } else if !units.any(|percent| percent == marked) {
            let why = if marked {
                "is a percentage, and its claim's unit is not a percent unit"
            } else {
                "is not a percentage, and its claim's unit is a percent unit"
            };
            problems.push(format!(
                "number `{}` at {}..{} {why}",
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
/// over `1.2k` are all false. The token is read from the whole text, never from the slice. `percent` says the
/// annotation's unit is a percent unit of the host: it must be true for a percentage and false otherwise.
pub fn span_states_number(
    text: &str,
    start: usize,
    end: usize,
    value: &str,
    percent: bool,
) -> bool {
    if start >= end || end > text.chars().count() {
        return false;
    }
    let all = tokens(text);
    let mut touched = all.iter().filter(|t| t.start < end && start < t.end);
    let (Some(token), None) = (touched.next(), touched.next()) else {
        return false;
    };
    let (from, to) = core(token);
    let chars: Vec<char> = text.chars().collect();
    let marked = token.text.ends_with('%') || percent_follows(&chars, token.end);
    start <= from
        && to <= end
        && percent == marked
        && token.value.is_some()
        && token.value == canonical(value)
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
        assert!(!span_states_number("21,240", 1, 6, "1240", false));
        assert!(!span_states_number("96 of 120", 0, 9, "96", false));
        assert!(!span_states_number("1.2k", 0, 3, "1.2", false));
        assert!(!span_states_number(".5", 1, 2, "5", false));
        assert!(!span_states_number("ninety", 0, 4, "9", false));
        assert!(!span_states_number("someone", 4, 7, "1", false));
        assert!(!span_states_number("12,34", 0, 5, "1234", false));
        assert!(!span_states_number("$5 M", 1, 2, "5", false));
        assert!(!span_states_number("5 crore", 0, 1, "5", false));
        assert!(!span_states_number("96%", 0, 2, "96", false));
        assert!(!span_states_number("96 percent", 0, 2, "96", false));
        assert!(!span_states_number("96 users", 0, 2, "96", true));
        assert!(span_states_number("21,240", 0, 6, "21240", false));
        assert!(span_states_number("$1,240 up", 1, 9, "1240", false));
        assert!(span_states_number("$5 M", 1, 4, "5000000", false));
        assert!(span_states_number("12%", 0, 2, "12", true));
    }

    #[test]
    fn overlap_does_not_bind_a_number() {
        let unbound = unbound_numbers("21,240 and ９", &[(1, 6)]);
        let found: Vec<&str> = unbound.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(found, ["21,240", "９"]);
    }

    fn claim<'a>(literal: &'a str, value: &'a str, percent: bool) -> NumberClaim<'a> {
        NumberClaim {
            literal,
            value,
            start: None,
            end: None,
            percent,
        }
    }

    #[test]
    fn digits_of_a_longer_number_are_not_claimable() {
        for (text, literal) in [
            ("made $5m", "5"),
            ("1.2k views", "1.2"),
            ("$.5 each", "5"),
            ("5 trillion", "5"),
            ("5 crore", "5"),
            ("5 lakh", "5"),
            ("5mn", "5"),
            ("5mil", "5"),
            ("5B", "5"),
            ("5MM", "5"),
            ("$5 M", "5"),
        ] {
            assert!(
                !number_problems(text, &[claim(literal, literal, false)]).is_empty(),
                "{text}"
            );
        }
        assert!(number_problems("No.5 in 5 min", &[claim("5", "5", false)]).is_empty());
        assert!(number_problems("5 mangoes", &[claim("5", "5", false)]).is_empty());
    }

    #[test]
    fn a_suffixed_number_is_claimed_as_its_whole_token() {
        for (text, literal, value) in [
            ("Shot in 4K", "4K", "4000"),
            ("100m sprint", "100m", "100000000"),
            ("ready in 5m", "5m", "5000000"),
            ("3M tape", "3M", "3000000"),
            ("raised $5 M", "5 M", "5000000"),
        ] {
            let found = number_problems(text, &[claim(literal, value, false)]);
            assert!(found.is_empty(), "{text}: {found:?}");
        }
        let found = number_problems("Shot in 4K", &[claim("4", "4", false)]);
        assert!(found[0].contains("claim the whole token `4K`"), "{found:?}");
    }

    #[test]
    fn a_percentage_and_its_unit_agree() {
        for text in ["96%", "96 %", "96 percent", "96 per cent"] {
            let literal = if text == "96%" { "96%" } else { "96" };
            let users = number_problems(text, &[claim(literal, "96", false)]);
            assert_eq!(users.len(), 1, "{text}: {users:?}");
            let percent = number_problems(text, &[claim(literal, "96", true)]);
            assert!(percent.is_empty(), "{text}: {percent:?}");
        }
        assert_eq!(
            number_problems("96 users", &[claim("96", "96", true)]).len(),
            1
        );
    }

    #[test]
    fn vague_number_words_need_digits() {
        for text in ["millions", "hundreds", "thousands", "twice"] {
            assert_eq!(number_problems(text, &[]).len(), 1, "{text}");
        }
    }
}
