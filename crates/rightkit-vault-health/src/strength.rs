//! Password strength: a zxcvbn-like 0 to 4 score from a bounded heuristic, with reasons.
//!
//! Length and character classes give a brute-force estimate; a keyboard run, a sequence or a repetition is charged as two
//! characters instead of its length; a password in the embedded common list (also with trailing digits/symbols stripped
//! or common leet substitutions undone) scores 0.

use serde::Serialize;

use crate::common::COMMON;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WeakReason {
    TooShort,
    FewCharacterClasses,
    CommonPassword,
    KeyboardPattern,
    Sequence,
    Repetition,
    LowVariety,
    ContainsAccountName,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Strength {
    pub score: u8,
    pub reasons: Vec<WeakReason>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunKind {
    Repeat,
    Sequence,
    Keyboard,
}

const ROWS: [&str; 4] = ["qwertyuiop", "asdfghjkl", "zxcvbnm", "1234567890"];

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

fn is_common(lower: &str) -> bool {
    let mut candidates: Vec<String> = vec![lower.to_string(), leet(lower, 'i'), leet(lower, 'l')];
    let stripped = lower.trim_end_matches(|c: char| !c.is_alphabetic());
    if !stripped.is_empty() && stripped.len() != lower.len() {
        candidates.push(stripped.to_string());
        candidates.push(leet(stripped, 'i'));
    }
    candidates.iter().any(|c| COMMON.contains(&c.as_str()))
}

/// Score one password. `context` holds lowercase account words (the username, the site label); a password that contains
/// one of them (3 characters or more) gets `ContainsAccountName` and a score of at most 2.
pub fn assess(password: &str, context: &[String]) -> Strength {
    let chars: Vec<char> = password.chars().collect();
    let n = chars.len();
    if n == 0 {
        return Strength {
            score: 0,
            reasons: vec![WeakReason::TooShort],
        };
    }
    let mut reasons = Vec::new();
    fn push(r: WeakReason, v: &mut Vec<WeakReason>) {
        if !v.contains(&r) {
            v.push(r);
        }
    }

    let lc: Vec<char> = password.to_lowercase().chars().collect();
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
    let common = is_common(&lower_text);
    if common {
        push(WeakReason::CommonPassword, &mut reasons);
    }

    let mut eff = 0.0_f64;
    let mut i = 0;
    while i < n {
        match run_at(&lc, i) {
            Some((len, kind)) => {
                eff += 2.0;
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
            None => {
                eff += 1.0;
                i += 1;
            }
        }
    }
    let mut unique = lc.clone();
    unique.sort_unstable();
    unique.dedup();
    if n >= 8 && unique.len() * 2 < n {
        push(WeakReason::LowVariety, &mut reasons);
    }
    eff = eff.min(unique.len() as f64 * 2.0);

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
    let bits = eff * pool.max(10.0).log2();

    let mut score: u8 = match bits {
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
    Strength { score, reasons }
}
