//! Exact claim-number reading for content proof review: a number in copy (`$1,240`, `1.24k`,
//! `12%`, `twelve`) is read as an exact decimal string, never a float, so `1,240` equals
//! `1240.00` and `1.24k` equals `1240`. Periods and units are compared by the caller.

/// Number words read as values, with their exact decimal.
pub const WORD_VALUES: &[(&str, &str)] = &[
    ("zero", "0"),
    ("one", "1"),
    ("two", "2"),
    ("three", "3"),
    ("four", "4"),
    ("five", "5"),
    ("six", "6"),
    ("seven", "7"),
    ("eight", "8"),
    ("nine", "9"),
    ("ten", "10"),
    ("eleven", "11"),
    ("twelve", "12"),
    ("thirteen", "13"),
    ("fourteen", "14"),
    ("fifteen", "15"),
    ("sixteen", "16"),
    ("seventeen", "17"),
    ("eighteen", "18"),
    ("nineteen", "19"),
    ("twenty", "20"),
    ("thirty", "30"),
    ("forty", "40"),
    ("fifty", "50"),
    ("sixty", "60"),
    ("seventy", "70"),
    ("eighty", "80"),
    ("ninety", "90"),
    ("hundred", "100"),
    ("thousand", "1000"),
    ("million", "1000000"),
    ("billion", "1000000000"),
    ("dozen", "12"),
    ("half", "0.5"),
];

/// Removes thousands commas from an integer part when they are valid grouping (one to three digits, then
/// groups of exactly three). `1,2` and `12,34` are not grouping and give `None`.
pub(crate) fn ungroup(whole: &str) -> Option<String> {
    if !whole.contains(',') {
        return Some(whole.to_string());
    }
    let parts: Vec<&str> = whole.split(',').collect();
    let first = parts.first()?;
    if first.is_empty() || first.len() > 3 || parts[1..].iter().any(|p| p.len() != 3) {
        return None;
    }
    Some(parts.concat())
}

/// Characters of a `k`, `m` or `bn` suffix starting at `at` and not followed by a letter or digit; 0 when
/// there is none.
pub(crate) fn magnitude_suffix_len(chars: &[char], at: usize) -> usize {
    let lower = |i: usize| chars.get(i).and_then(|c| c.to_lowercase().next());
    let len = match (lower(at), lower(at + 1)) {
        (Some('b'), Some('n')) => 2,
        (Some('k' | 'm'), _) => 1,
        _ => return 0,
    };
    if chars.get(at + len).is_some_and(|c| c.is_alphanumeric()) {
        0
    } else {
        len
    }
}

/// True when the digits at `start` follow a bare decimal point (`.5`, `$.50`): reading them alone would
/// drop the point. A point after a letter or digit (`No.5`) or another point (`...5`) is punctuation.
pub(crate) fn follows_bare_point(chars: &[char], start: usize) -> bool {
    start >= 1
        && chars[start - 1] == '.'
        && (start < 2 || !(chars[start - 2].is_alphanumeric() || chars[start - 2] == '.'))
}

/// Canonical exact decimal of a token as §5.2 reads it: optional currency sign, thousands commas in groups
/// of three, a decimal point, a `k`, `m` or `bn` suffix and `%`; or a listed number word. `None` when it is
/// not a number.
/// No rounding: the digits are shifted as text.
pub fn canonical(raw: &str) -> Option<String> {
    let lower = raw.trim().to_lowercase();
    if let Some((_, v)) = WORD_VALUES.iter().find(|(w, _)| *w == lower) {
        return Some((*v).to_string());
    }
    let mut s: &str = &lower;
    s = s.strip_prefix(['$', '£', '€']).unwrap_or(s);
    s = s.strip_suffix('%').unwrap_or(s);
    let (digits, shift) = if let Some(d) = s.strip_suffix("bn") {
        (d, 9)
    } else if let Some(d) = s.strip_suffix('k') {
        (d, 3)
    } else if let Some(d) = s.strip_suffix('m') {
        (d, 6)
    } else {
        (s, 0)
    };
    let (int, frac) = match digits.split_once('.') {
        Some((i, f)) => (i, f.to_string()),
        None => (digits, String::new()),
    };
    let int = ungroup(int)?;
    if int.is_empty()
        || !int.chars().all(|c| c.is_ascii_digit())
        || !frac.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let all = format!("{int}{frac}");
    let point = int.len() + shift;
    let (head, tail) = if point >= all.len() {
        (
            format!("{all}{}", "0".repeat(point - all.len())),
            String::new(),
        )
    } else {
        (all[..point].to_string(), all[point..].to_string())
    };
    let head = head.trim_start_matches('0');
    let head = if head.is_empty() { "0" } else { head };
    let tail = tail.trim_end_matches('0');
    Some(if tail.is_empty() {
        head.to_string()
    } else {
        format!("{head}.{tail}")
    })
}

/// One numeric token in the text: character range, the text of it and its canonical value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// First character index (in `char`s, not bytes).
    pub start: usize,
    /// One past the last character index.
    pub end: usize,
    /// The token as written.
    pub text: String,
    /// Its canonical exact decimal, when it reads as a number.
    pub value: Option<String>,
}

/// Every numeric token of `text`, in order: digits with an optional currency sign, thousands
/// commas, a decimal point, a `k`, `m` or `bn` suffix and `%`, plus listed number words. A digit is any
/// `char::is_numeric`; a run that is not a plain ASCII number, or that follows a bare decimal point, is a
/// token with no value.
pub fn tokens(text: &str) -> Vec<Token> {
    let c: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let currency =
            matches!(c[i], '$' | '£' | '€') && c.get(i + 1).is_some_and(|d| d.is_numeric());
        if c[i].is_numeric() || currency {
            let start = i;
            if currency {
                i += 1;
            }
            let digits_start = i;
            while i < c.len() {
                let next_is_digit = c.get(i + 1).is_some_and(|d| d.is_numeric());
                if c[i].is_numeric() || (matches!(c[i], ',' | '.') && next_is_digit) {
                    i += 1;
                } else {
                    break;
                }
            }
            i += magnitude_suffix_len(&c, i);
            if c.get(i) == Some(&'%') {
                i += 1;
            }
            let raw: String = c[start..i].iter().collect();
            out.push(Token {
                start,
                end: i,
                value: canonical(&raw).filter(|_| !follows_bare_point(&c, digits_start)),
                text: raw,
            });
        } else if c[i].is_alphabetic() {
            let start = i;
            while i < c.len() && c[i].is_alphabetic() {
                i += 1;
            }
            let word: String = c[start..i].iter().collect();
            if let Some(value) = canonical(&word)
                .filter(|_| WORD_VALUES.iter().any(|(w, _)| *w == word.to_lowercase()))
            {
                out.push(Token {
                    start,
                    end: i,
                    value: Some(value),
                    text: word,
                });
            }
        } else {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals_are_exact() {
        assert_eq!(canonical("1,240").as_deref(), Some("1240"));
        assert_eq!(canonical("1240.00").as_deref(), Some("1240"));
        assert_eq!(canonical("$1,240").as_deref(), Some("1240"));
        assert_eq!(canonical("1.24k").as_deref(), Some("1240"));
        assert_eq!(canonical("2.5m").as_deref(), Some("2500000"));
        assert_eq!(canonical("0.5").as_deref(), Some("0.5"));
        assert_eq!(canonical("12%").as_deref(), Some("12"));
        assert_eq!(canonical("twelve").as_deref(), Some("12"));
        assert_ne!(canonical("1420"), canonical("1240.00"));
        assert_eq!(canonical("abc"), None);
    }

    #[test]
    fn tokens_cover_signs_suffixes_and_words() {
        let t = tokens("Made $1,240 in 7 days, up 12% and 1.2k views, nine wins.");
        let found: Vec<&str> = t.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(found, ["$1,240", "7", "12%", "1.2k", "nine"]);
    }
}
