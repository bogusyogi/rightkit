//! Exact claim-number reading for content proof review: a number in copy (`$1,240`, `1.24k`,
//! `12%`, `twelve`) is read as an exact decimal string, never a float, so `1,240` equals
//! `1240.00` and `1.24k` equals `1240`. Periods and units are compared by the caller.

use crate::claims::FLAGGED_NUMBER_WORDS;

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
    ("trillion", "1000000000000"),
    ("lakh", "100000"),
    ("crore", "10000000"),
    ("dozen", "12"),
    ("half", "0.5"),
];

/// Removes grouping commas from an integer part when they are valid: thousands grouping (one to three
/// digits, then groups of three) or Indian grouping (one or two digits, groups of two, then a group of
/// three: `1,00,000`). A grouped number has no leading zero. `1,2`, `12,34` and `0,500` give `None`.
pub(crate) fn ungroup(whole: &str) -> Option<String> {
    if !whole.contains(',') {
        return Some(whole.to_string());
    }
    let parts: Vec<&str> = whole.split(',').collect();
    let (first, rest) = parts.split_first()?;
    let (last, middle) = rest.split_last()?;
    let western = first.len() <= 3 && rest.iter().all(|p| p.len() == 3);
    let indian = first.len() <= 2 && last.len() == 3 && middle.iter().all(|p| p.len() == 2);
    if first.is_empty() || first.starts_with('0') || !(western || indian) {
        return None;
    }
    Some(parts.concat())
}

/// Magnitude abbreviations after a number, lowercase, with the decimal places each shifts. A claim over the
/// whole token (`4K`, `5 M`) can state it.
const ABBREVIATED_MAGNITUDES: &[(&str, usize)] = &[
    ("k", 3),
    ("m", 6),
    ("mm", 6),
    ("mn", 6),
    ("mil", 6),
    ("mio", 6),
    ("mln", 6),
    ("b", 9),
    ("bn", 9),
    ("bil", 9),
    ("bln", 9),
    ("t", 12),
    ("tn", 12),
    ("trn", 12),
    ("lac", 5),
    ("lacs", 5),
    ("cr", 7),
];

/// Magnitude words after a number. They belong to the number's token, and the token has no value: a number
/// written with a word is written in digits to be claimed.
const SPELLED_MAGNITUDES: &[&str] = &[
    "quadrillion",
    "hundred",
    "hundreds",
    "thousand",
    "thousands",
    "lakh",
    "lakhs",
    "crore",
    "crores",
    "million",
    "millions",
    "billion",
    "billions",
    "trillion",
    "trillions",
    "dozen",
    "dozens",
];

/// The ASCII letter or digit a styled Unicode character stands for: fullwidth forms, mathematical
/// alphanumerics (bold, italic, script and the rest), letterlike symbols and circled, parenthesized or
/// squared letters. `None` for every other character.
pub fn styled_as(c: char) -> Option<char> {
    let cp = u32::from(c);
    let at = |base: u8, offset: u32| Some(char::from(base + (offset % 26) as u8));
    match cp {
        0xFF10..=0xFF19 | 0xFF21..=0xFF3A | 0xFF41..=0xFF5A => char::from_u32(cp - 0xFEE0),
        0x1D400..=0x1D6A3 => {
            let offset = (cp - 0x1D400) % 52;
            at(if offset < 26 { b'A' } else { b'a' }, offset)
        }
        0x1D7CE..=0x1D7FF => Some(char::from(b'0' + ((cp - 0x1D7CE) % 10) as u8)),
        0x249C..=0x24B5 => at(b'a', cp - 0x249C),
        0x24B6..=0x24CF => at(b'A', cp - 0x24B6),
        0x24D0..=0x24E9 => at(b'a', cp - 0x24D0),
        0x1F110..=0x1F129 | 0x1F130..=0x1F149 | 0x1F150..=0x1F169 | 0x1F170..=0x1F189 => {
            at(b'A', (cp - 0x1F110) % 0x20)
        }
        0x2102 | 0x212D => Some('C'),
        0x210A => Some('g'),
        0x210B..=0x210D => Some('H'),
        0x210E | 0x210F => Some('h'),
        0x2110 | 0x2111 => Some('I'),
        0x2112 => Some('L'),
        0x2113 => Some('l'),
        0x2115 => Some('N'),
        0x2119 => Some('P'),
        0x211A => Some('Q'),
        0x211B..=0x211D => Some('R'),
        0x2124 | 0x2128 => Some('Z'),
        0x212A => Some('K'),
        0x212C => Some('B'),
        0x212F | 0x2147 => Some('e'),
        0x2130 => Some('E'),
        0x2131 => Some('F'),
        0x2133 => Some('M'),
        0x2134 => Some('o'),
        0x2139 | 0x2148 | 0x1D6A4 => Some('i'),
        0x2145 => Some('D'),
        0x2146 => Some('d'),
        0x2149 | 0x1D6A5 => Some('j'),
        _ => None,
    }
}

/// Characters of a magnitude that follows a number ending before `at`, with the space before it; 0 when
/// there is none. The whole following word is read, so `5 mangoes` has none. A magnitude of two letters or
/// more may also be joined by one hyphen.
pub(crate) fn magnitude_suffix_len(chars: &[char], at: usize) -> usize {
    let mut from = at;
    // A magnitude is on the number's own line: `2019` then `B Corp` below it is not 2019B.
    while chars
        .get(from)
        .is_some_and(|c| c.is_whitespace() && !matches!(c, '\n' | '\r'))
    {
        from += 1;
    }
    let spaced = from > at;
    let hyphen = !spaced && chars.get(at) == Some(&'-');
    from += usize::from(hyphen);
    let mut end = from;
    let mut word = String::new();
    while let Some(&c) = chars.get(end) {
        let plain = styled_as(c).unwrap_or(c);
        if !plain.is_alphabetic() {
            break;
        }
        word.extend(plain.to_lowercase());
        end += 1;
    }
    if chars.get(end).is_some_and(|c| c.is_alphanumeric()) {
        return 0;
    }
    let known = SPELLED_MAGNITUDES.contains(&word.as_str())
        || ABBREVIATED_MAGNITUDES.iter().any(|(m, _)| *m == word);
    // `5 t-shirts`, `5 K-pop`, `5 M&Ms`: a lone spaced letter that starts a compound is not a magnitude.
    let compound = spaced && word.len() == 1 && matches!(chars.get(end), Some('-' | '&'));
    if !known || (hyphen && word.len() < 2) || compound {
        return 0;
    }
    end - at
}

/// True when the text at `at`, after any space or hyphen, marks a percentage: a percent sign or the word.
pub(crate) fn percent_follows(chars: &[char], at: usize) -> bool {
    let mut from = at;
    while chars
        .get(from)
        .is_some_and(|c| c.is_whitespace() || *c == '-')
    {
        from += 1;
    }
    if chars
        .get(from)
        .is_some_and(|c| matches!(c, '%' | '\u{FF05}' | '\u{FE6A}' | '\u{066A}'))
    {
        return true;
    }
    let rest: String = chars
        .iter()
        .skip(from)
        .take(11)
        .map(|&c| match styled_as(c).unwrap_or(c) {
            space if space.is_whitespace() => ' ',
            other => other.to_ascii_lowercase(),
        })
        .collect();
    [
        "percentage",
        "percents",
        "percent",
        "per cent",
        "per-cent",
        "pct",
    ]
    .iter()
    .any(|word| {
        rest.strip_prefix(word)
            .is_some_and(|after| !after.starts_with(char::is_alphanumeric))
    })
}

/// True when the digits at `start` follow a bare decimal point (`.5`, `$.50`): reading them alone would
/// drop the point. A point after a letter or digit (`No.5`) or another point (`...5`) is punctuation.
pub(crate) fn follows_bare_point(chars: &[char], start: usize) -> bool {
    start >= 1
        && chars[start - 1] == '.'
        && (start < 2 || !(chars[start - 2].is_alphanumeric() || chars[start - 2] == '.'))
}

/// Canonical exact decimal of a token as §5.2 reads it: optional currency sign, grouping commas, a decimal
/// point, a magnitude abbreviation (`k`, `M`, `bn`, `cr` and the rest) with an optional space and
/// `%`; or a listed number word. `None` when it is not a number, and for digits followed by a magnitude
/// word (`5 million`).
/// No rounding: the digits are shifted as text.
pub fn canonical(raw: &str) -> Option<String> {
    let lower = raw.trim().to_lowercase();
    if let Some((_, v)) = WORD_VALUES.iter().find(|(w, _)| *w == lower) {
        return Some((*v).to_string());
    }
    let mut s: &str = &lower;
    s = s.strip_prefix(['$', '£', '€']).unwrap_or(s);
    s = s.strip_suffix('%').unwrap_or(s);
    let (number, suffix) = s.split_at(s.trim_end_matches(char::is_alphabetic).len());
    let (digits, shift) = if suffix.is_empty() {
        (number, 0)
    } else {
        let (_, shift) = ABBREVIATED_MAGNITUDES.iter().find(|(m, _)| *m == suffix)?;
        let joined = number.strip_suffix('-').filter(|_| suffix.len() > 1);
        (joined.unwrap_or_else(|| number.trim_end()), *shift)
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

/// A character of a word in [`tokens`]. A numeric character never is: a styled digit stays a number.
fn letter(c: char) -> bool {
    !c.is_numeric() && (c.is_alphabetic() || styled_as(c).is_some())
}

/// Every numeric token of `text`, in order: digits with an optional currency sign, grouping commas, a
/// decimal point, a magnitude (optionally spaced) and `%`, plus number words. A digit is any
/// `char::is_numeric`; a run that is not a plain ASCII number, that follows a bare decimal point or that
/// carries a magnitude word is a token with no value, and so are a plural or multiplier word (`millions`,
/// `twice`) and a number word in styled letters.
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
        } else if letter(c[i]) {
            let start = i;
            while i < c.len() && letter(c[i]) {
                i += 1;
            }
            let word: String = c[start..i].iter().collect();
            let styled = word.chars().any(|c| styled_as(c).is_some());
            let plain: String = word
                .chars()
                .map(|c| styled_as(c).unwrap_or(c))
                .collect::<String>()
                .to_lowercase();
            let value = WORD_VALUES.iter().find(|(w, _)| *w == plain);
            if value.is_some() || FLAGGED_NUMBER_WORDS.contains(&plain.as_str()) {
                out.push(Token {
                    start,
                    end: i,
                    value: value.filter(|_| !styled).map(|(_, v)| (*v).to_string()),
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

    #[test]
    fn a_magnitude_belongs_to_its_number() {
        for (text, value) in [
            ("5 trillion", None),
            ("5 crore", None),
            ("5 lakh", None),
            ("5mn", Some("5000000")),
            ("5mil", Some("5000000")),
            ("5B", Some("5000000000")),
            ("5MM", Some("5000000")),
            ("$5 M", Some("5000000")),
            ("5-bn", Some("5000000000")),
            ("$5 T", Some("5000000000000")),
        ] {
            let found = tokens(text);
            assert_eq!(found.len(), 1, "{text}");
            assert_eq!(found[0].text, text);
            assert_eq!(found[0].value.as_deref(), value, "{text}");
        }
        for text in [
            "5 mangoes",
            "5 miles",
            "5 minutes",
            "5 t-shirts",
            "5 K-pop",
            "5 M&Ms",
            "5\nB Corp",
            "5GB",
        ] {
            assert_eq!(tokens(text)[0].text, "5", "{text}");
        }
    }

    #[test]
    fn vague_and_styled_number_words_have_tokens_without_a_value() {
        let styled = "\u{1D41F}\u{1D422}\u{1D42F}\u{1D41E}";
        for text in ["millions", "hundreds", "thousands", "twice", styled] {
            let found = tokens(text);
            assert_eq!(found.len(), 1, "{text}");
            assert_eq!(found[0].value, None, "{text}");
        }
        assert_eq!(tokens("x\u{FF15}")[0].text, "\u{FF15}");
    }

    #[test]
    fn grouping_is_thousands_or_indian_without_a_leading_zero() {
        assert_eq!(canonical("1,00,000").as_deref(), Some("100000"));
        assert_eq!(canonical("12,34,567").as_deref(), Some("1234567"));
        assert_eq!(canonical("100,000").as_deref(), Some("100000"));
        for bad in ["0,500", "0,00,000", "12,34", "1,00,00", "100,00,000"] {
            assert_eq!(canonical(bad), None, "{bad}");
        }
    }
}
