//! Password strength: a zxcvbn-like 0 to 4 score from an estimate of guesses, with reasons.
//!
//! The estimate is the cheapest cover of the password by tokens: one character from the classes present, a repeat,
//! sequence or keyboard run (charged as two characters), a plausible date or a year, a word from the embedded common
//! list (also with common leet substitutions undone), or the account name. Anything left uncovered costs one character.

use std::collections::HashSet;
use std::sync::OnceLock;

use serde::Serialize;

use crate::common::COMMON;

/// A reason a password is weak. Each reason appears at most once in a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WeakReason {
    /// Fewer than 8 characters.
    TooShort,
    /// Under 16 characters with fewer than two character classes.
    FewCharacterClasses,
    /// The password is, or is a leet or suffixed form of, a word on the common list.
    CommonPassword,
    /// A run along a keyboard row.
    KeyboardPattern,
    /// A run of consecutive characters such as `abcd` or `7531`.
    Sequence,
    /// A character repeated three or more times in a row.
    Repetition,
    /// Eight or more characters, fewer than half of them distinct.
    LowVariety,
    /// The password contains the account name or site label.
    ContainsAccountName,
}

/// The strength of one password.
#[derive(Debug, Clone, PartialEq)]
pub struct Strength {
    /// 0 (trivial) to 4 (strong).
    pub score: u8,
    /// Base-2 logarithm of the estimated number of guesses; 0.0 for an empty password.
    pub estimate: f64,
    /// The weak reasons found, in the order they were checked.
    pub reasons: Vec<WeakReason>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunKind {
    Repeat,
    Sequence,
    Keyboard,
}

const ROWS: [&str; 4] = ["qwertyuiop", "asdfghjkl", "zxcvbnm", "1234567890"];

/// Only this many leading characters are covered by tokens; the rest cost one character each.
const MAX_PATTERN_CHARS: usize = 256;
const MIN_WORD_CHARS: usize = 3;
/// A date (DDMMYY, MMDDYY, YYMMDD, DDMMYYYY, MMDDYYYY, YYYYMMDD) in 1900 to 2039.
const DATE_BITS: f64 = 14.0;
/// A year from 1900 to 2039.
const YEAR_BITS: f64 = 7.13;
/// The account name is one of a few known words.
const ACCOUNT_BITS: f64 = 8.0;

struct Dict {
    words: HashSet<&'static str>,
    max_len: usize,
}

fn dictionary() -> &'static Dict {
    static DICT: OnceLock<Dict> = OnceLock::new();
    DICT.get_or_init(|| Dict {
        words: COMMON.iter().copied().collect(),
        max_len: COMMON.iter().map(|w| w.chars().count()).max().unwrap_or(0),
    })
}

fn run_at(lc: &[char], i: usize) -> Option<(usize, RunKind)> {
    let first = *lc.get(i)?;
    let mut best: Option<(usize, RunKind)> = None;
    let mut consider = |len: usize, min: usize, kind: RunKind| {
        if len >= min && best.is_none_or(|(b, _)| len > b) {
            best = Some((len, kind));
        }
    };

    let mut j = i + 1;
    while lc.get(j) == Some(&first) {
        j += 1;
    }
    consider(j - i, 3, RunKind::Repeat);

    if let Some(&second) = lc.get(i + 1) {
        let d = second as i64 - first as i64;
        if (d == 1 || d == -1) && first.is_ascii_alphanumeric() {
            let mut j = i + 1;
            while let (Some(&a), Some(&b)) = (lc.get(j), lc.get(j + 1)) {
                if b as i64 - a as i64 == d && b.is_ascii_alphanumeric() {
                    j += 1;
                } else {
                    break;
                }
            }
            consider(j - i + 1, 4, RunKind::Sequence);
        }
        for row in ROWS {
            let cells: Vec<char> = row.chars().collect();
            let (Some(p), Some(q)) = (
                cells.iter().position(|c| *c == first),
                cells.iter().position(|c| *c == second),
            ) else {
                continue;
            };
            let step = q as i64 - p as i64;
            if step != 1 && step != -1 {
                continue;
            }
            let mut j = i + 1;
            let mut pos = q as i64;
            while let Some(&next) = lc.get(j + 1) {
                let np = pos + step;
                let hit = usize::try_from(np).ok().and_then(|u| cells.get(u));
                if hit == Some(&next) {
                    pos = np;
                    j += 1;
                } else {
                    break;
                }
            }
            consider(j - i + 1, 4, RunKind::Keyboard);
        }
    }
    best
}

fn leet(s: &str, one_as: char) -> String {
    s.chars()
        .map(|c| match c {
            '0' => 'o',
            '1' => one_as,
            '3' => 'e',
            '4' => 'a',
            '5' => 's',
            '7' => 't',
            '@' => 'a',
            '$' => 's',
            '!' => 'i',
            other => other,
        })
        .collect()
}

fn is_common(lower: &str, dict: &Dict) -> bool {
    let mut candidates: Vec<String> = vec![lower.to_string(), leet(lower, 'i'), leet(lower, 'l')];
    let stripped = lower.trim_end_matches(|c: char| !c.is_alphabetic());
    if !stripped.is_empty() && stripped.len() != lower.len() {
        candidates.push(stripped.to_string());
        candidates.push(leet(stripped, 'i'));
    }
    candidates.iter().any(|c| dict.words.contains(c.as_str()))
}

fn text(window: &[char]) -> String {
    window.iter().collect()
}

fn dict_hit(dict: &Dict, window: &[char]) -> bool {
    let word = text(window);
    dict.words.contains(word.as_str())
        || dict.words.contains(leet(&word, 'i').as_str())
        || dict.words.contains(leet(&word, 'l').as_str())
}

fn part(s: &str, a: usize, b: usize) -> Option<u32> {
    s.get(a..b)?.parse().ok()
}

fn valid_md(m: Option<u32>, d: Option<u32>) -> bool {
    matches!((m, d), (Some(m), Some(d)) if (1..=12).contains(&m) && (1..=31).contains(&d))
}

fn valid_year(y: Option<u32>) -> bool {
    y.is_some_and(|y| (1900..=2039).contains(&y))
}

/// `s` is all ASCII digits. True when it reads as a date in one of the common orders.
fn date_like(s: &str) -> bool {
    match s.len() {
        6 => {
            let (a, b, c) = (part(s, 0, 2), part(s, 2, 4), part(s, 4, 6));
            valid_md(b, c) || valid_md(a, b) || valid_md(b, a)
        }
        8 => {
            let year_first = valid_year(part(s, 0, 4)) && valid_md(part(s, 4, 6), part(s, 6, 8));
            let year_last = valid_year(part(s, 4, 8))
                && (valid_md(part(s, 2, 4), part(s, 0, 2))
                    || valid_md(part(s, 0, 2), part(s, 2, 4)));
            year_first || year_last
        }
        _ => false,
    }
}

fn is_digits(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit())
}

/// Cheapest cover of `p` by tokens, in bits. Every position can always be covered by one character.
fn cover(p: &[char], dict: &Dict, names: &[Vec<char>], char_bits: f64) -> f64 {
    let m = p.len();
    let word_bits = (dict.words.len().max(2) as f64).log2();
    let mut best = vec![f64::INFINITY; m + 1];
    if let Some(start) = best.first_mut() {
        *start = 0.0;
    }
    for k in 0..m {
        let base = match best.get(k) {
            Some(b) => *b,
            None => continue,
        };
        let mut relax = |end: usize, cost: f64| {
            if let Some(slot) = best.get_mut(end) {
                if base + cost < *slot {
                    *slot = base + cost;
                }
            }
        };
        relax(k + 1, char_bits);
        if let Some((len, _)) = run_at(p, k) {
            relax(k + len, 2.0 * char_bits);
        }
        for len in [6usize, 8] {
            if let Some(w) = p.get(k..k + len) {
                let s = text(w);
                if is_digits(&s) && date_like(&s) {
                    relax(k + len, DATE_BITS);
                }
            }
        }
        if let Some(w) = p.get(k..k + 4) {
            let s = text(w);
            if is_digits(&s) && valid_year(s.parse::<u32>().ok()) {
                relax(k + 4, YEAR_BITS);
            }
        }
        for len in MIN_WORD_CHARS..=dict.max_len.min(m - k) {
            if let Some(w) = p.get(k..k + len) {
                if dict_hit(dict, w) {
                    relax(k + len, word_bits);
                }
            }
        }
        for name in names {
            let len = name.len();
            if p.get(k..k + len) == Some(name.as_slice()) {
                relax(k + len, ACCOUNT_BITS);
            }
        }
    }
    best.get(m).copied().unwrap_or(f64::INFINITY)
}

/// Score one password. `context` holds lowercase account words (the username, the site label); a password that contains
/// one of them (3 characters or more) gets `ContainsAccountName` and a score of at most 2.
pub fn assess(password: &str, context: &[String]) -> Strength {
    let chars: Vec<char> = password.chars().collect();
    let n = chars.len();
    if n == 0 {
        return Strength {
            score: 0,
            estimate: 0.0,
            reasons: vec![WeakReason::TooShort],
        };
    }
    let mut reasons = Vec::new();
    fn push(r: WeakReason, v: &mut Vec<WeakReason>) {
        if !v.contains(&r) {
            v.push(r);
        }
    }

    let lc: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let lower_text: String = lc.iter().collect();

    let has_lower = chars.iter().any(|c| c.is_lowercase());
    let has_upper = chars.iter().any(|c| c.is_uppercase());
    let has_digit = chars.iter().any(|c| c.is_ascii_digit());
    let has_other = chars.iter().any(|c| !c.is_alphanumeric());
    let classes = [has_lower, has_upper, has_digit, has_other]
        .iter()
        .filter(|b| **b)
        .count();

    if n < 8 {
        push(WeakReason::TooShort, &mut reasons);
    }
    if n < 16 && classes < 2 {
        push(WeakReason::FewCharacterClasses, &mut reasons);
    }
    let dict = dictionary();
    let common = is_common(&lower_text, dict);
    if common {
        push(WeakReason::CommonPassword, &mut reasons);
    }

    let mut i = 0;
    while i < n {
        match run_at(&lc, i) {
            Some((len, kind)) => {
                i += len.max(1);
                push(
                    match kind {
                        RunKind::Repeat => WeakReason::Repetition,
                        RunKind::Sequence => WeakReason::Sequence,
                        RunKind::Keyboard => WeakReason::KeyboardPattern,
                    },
                    &mut reasons,
                );
            }
            None => i += 1,
        }
    }
    let mut unique = lc.clone();
    unique.sort_unstable();
    unique.dedup();
    if n >= 8 && unique.len() * 2 < n {
        push(WeakReason::LowVariety, &mut reasons);
    }

    let mut pool = 0.0_f64;
    if has_lower {
        pool += 26.0;
    }
    if has_upper {
        pool += 26.0;
    }
    if has_digit {
        pool += 10.0;
    }
    if has_other {
        pool += 33.0;
    }
    let char_bits = pool.max(10.0).log2();

    let names: Vec<Vec<char>> = context
        .iter()
        .map(|w| w.to_lowercase())
        .filter(|w| w.chars().count() >= MIN_WORD_CHARS)
        .map(|w| w.chars().collect())
        .collect();
    let cut = n.min(MAX_PATTERN_CHARS);
    let prefix = lc.get(..cut).unwrap_or_default();
    let covered = cover(prefix, dict, &names, char_bits);
    let tail = (n - cut) as f64 * char_bits;
    // A password with few distinct characters is never estimated above twice its distinct count.
    let cap = unique.len() as f64 * 2.0 * char_bits;
    let mut estimate = (covered + tail).min(cap);
    if common {
        estimate = estimate.min((dict.words.len().max(2) as f64).log2());
    }

    let mut score: u8 = match estimate {
        b if b < 28.0 => 0,
        b if b < 36.0 => 1,
        b if b < 60.0 => 2,
        b if b < 80.0 => 3,
        _ => 4,
    };
    if common {
        score = 0;
    }
    if n < 8 {
        score = score.min(1);
    }
    if context
        .iter()
        .any(|w| w.chars().count() >= 3 && lower_text.contains(w.as_str()))
    {
        push(WeakReason::ContainsAccountName, &mut reasons);
        score = score.min(2);
    }
    Strength {
        score,
        estimate,
        reasons,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lower_name(name: &str) -> Vec<String> {
        vec![name.to_string()]
    }

    #[test]
    fn an_empty_password_is_refused_with_zero_estimate() -> Result<(), Box<dyn std::error::Error>> {
        let s = assess("", &[]);
        assert_eq!(s.score, 0);
        assert_eq!(s.estimate, 0.0);
        assert_eq!(s.reasons, vec![WeakReason::TooShort]);
        Ok(())
    }

    #[test]
    fn estimates_are_finite_and_non_negative_even_for_long_input(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let long = "a1".repeat(400);
        for pw in ["a", "aaaaaaaa", "xK9#mQ2!vL7@", long.as_str()] {
            let s = assess(pw, &[]);
            assert!(s.estimate.is_finite());
            assert!(s.estimate >= 0.0);
        }
        Ok(())
    }

    #[test]
    fn a_date_costs_fewer_bits_than_random_digits_of_the_same_length(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let date = assess("19991231", &[]);
        let random = assess("83920571", &[]);
        assert!(date.estimate < random.estimate);
        assert!(date.estimate < 20.0);
        Ok(())
    }

    #[test]
    fn a_year_inside_a_password_lowers_its_estimate() -> Result<(), Box<dyn std::error::Error>> {
        let with_year = assess("zq1999xw", &[]);
        let without = assess("zq8402xw", &[]);
        assert!(with_year.estimate < without.estimate);
        Ok(())
    }

    #[test]
    fn a_repeat_is_cheaper_than_a_spread_of_distinct_letters(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let repeat = assess("aaaaaaaa", &[]);
        let spread = assess("hjmtqwrb", &[]);
        assert!(repeat.reasons.contains(&WeakReason::Repetition));
        assert!(repeat.estimate < spread.estimate);
        Ok(())
    }

    #[test]
    fn a_keyboard_run_is_reported_and_cheaper_than_a_random_string(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let run = assess("qwertyui", &[]);
        let random = assess("xkqzvbmp", &[]);
        assert!(run.reasons.contains(&WeakReason::KeyboardPattern));
        assert!(run.estimate < random.estimate);
        Ok(())
    }

    #[test]
    fn a_common_word_with_leet_substitutions_scores_zero() -> Result<(), Box<dyn std::error::Error>>
    {
        let s = assess("p@ssw0rd", &[]);
        assert_eq!(s.score, 0);
        assert!(s.reasons.contains(&WeakReason::CommonPassword));
        assert!(s.estimate < 20.0);
        Ok(())
    }

    #[test]
    fn the_account_name_caps_the_score_and_is_reported() -> Result<(), Box<dyn std::error::Error>> {
        let s = assess("alice-2026-ok", &lower_name("alice"));
        assert!(s.score <= 2);
        assert!(s.reasons.contains(&WeakReason::ContainsAccountName));
        Ok(())
    }

    #[test]
    fn a_short_account_word_is_not_matched() -> Result<(), Box<dyn std::error::Error>> {
        let s = assess("xq-zv-9kb-pm", &lower_name("xq"));
        assert!(!s.reasons.contains(&WeakReason::ContainsAccountName));
        Ok(())
    }

    #[test]
    fn a_long_random_password_scores_strong() -> Result<(), Box<dyn std::error::Error>> {
        let s = assess("Xq7!vR2#mT9@pL4$", &[]);
        assert_eq!(s.score, 4);
        assert!(s.estimate >= 80.0);
        Ok(())
    }
}
