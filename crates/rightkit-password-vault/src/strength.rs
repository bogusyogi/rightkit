//! The master password strength floor (contract C1). Since there is no Secret Key, the password is the only thing
//! between a copied vault and its contents, so it is checked before any key derivation at sign-up and on change.
//!
//! The floor: 12 to 1,024 characters after NFC, not blank, not one pattern of 1 to 4 characters repeated, and either
//! an estimate of 56 bits or more, or 20 or more characters with 10 or more different ones.
//!
//! The estimate is deliberately pessimistic and small: a password is read as the cheapest run of common words,
//! straight sequences (`abcd`, `4321`, `qwerty`), repeats and years, and what is left costs one draw each from the
//! character classes in use. It is a floor, not a promise that a password which passes is strong.

use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

use crate::error::{Error, Result};

pub const MIN_CHARS: usize = 12;
pub const MAX_CHARS: usize = 1024;
pub const MIN_BITS: f64 = 56.0;
const LONG_CHARS: usize = 20;
const LONG_DISTINCT: usize = 10;

/// Words and passwords that head public breach lists. Matched without case and with the usual digit and symbol
/// substitutions undone.
const COMMON: &[&str] = &[
    "password",
    "passw0rd",
    "iloveyou",
    "princess",
    "sunshine",
    "football",
    "baseball",
    "welcome",
    "monkey",
    "dragon",
    "master",
    "letmein",
    "login",
    "admin",
    "qwerty",
    "abc",
    "trustno",
    "starwars",
    "whatever",
    "freedom",
    "shadow",
    "superman",
    "batman",
    "michael",
    "jennifer",
    "jordan",
    "hunter",
    "summer",
    "winter",
    "spring",
    "autumn",
    "secret",
    "love",
    "money",
    "computer",
    "internet",
    "soccer",
    "hockey",
    "killer",
    "george",
    "charlie",
    "andrew",
    "michelle",
    "jessica",
    "pepper",
    "daniel",
    "access",
    "flower",
    "hello",
    "cookie",
    "cheese",
    "purple",
    "orange",
    "yellow",
    "silver",
    "golden",
    "diamond",
    "forever",
    "angel",
    "tigger",
    "ginger",
    "buster",
    "thomas",
    "robert",
    "matrix",
    "banana",
    "apple",
    "google",
    "family",
    "friend",
    "mother",
    "father",
    "asshole",
    "fuckyou",
    "pass",
    "word",
    "test",
    "temp",
    "change",
    "default",
    "guest",
    "root",
    "user",
    "vault",
    "ward",
    "master",
    "manager",
    "january",
    "february",
    "march",
    "april",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
    "monday",
    "friday",
    "sunday",
];

const ROWS: &[&str] = &[
    "abcdefghijklmnopqrstuvwxyz",
    "01234567890",
    "qwertyuiop",
    "asdfghjkl",
    "zxcvbnm",
    "1qaz2wsx3edc4rfv5tgb6yhn7ujm",
];

/// The password as the key derivation sees it: Unicode NFC.
pub fn normalize(password: &str) -> Zeroizing<String> {
    Zeroizing::new(password.nfc().collect())
}

fn refuse(reason: &'static str) -> Error {
    Error::Invalid {
        what: "password",
        reason,
    }
}

/// Refuse a master password below the floor. Normalises first, so two encodings of one password get one answer.
pub fn check_master_password(password: &str) -> Result<()> {
    let normal = normalize(password);
    let chars: Zeroizing<Vec<char>> = Zeroizing::new(normal.chars().collect());
    if chars.len() < MIN_CHARS {
        return Err(refuse("must be at least 12 characters"));
    }
    if chars.len() > MAX_CHARS {
        return Err(refuse("must be at most 1024 characters"));
    }
    if chars.iter().all(|c| c.is_whitespace()) {
        return Err(refuse("must not be blank"));
    }
    if (1..=4).any(|period| repeats_every(&chars, period)) {
        return Err(refuse("is a short pattern repeated"));
    }
    let mut distinct: Zeroizing<Vec<char>> = Zeroizing::new(chars.to_vec());
    distinct.sort_unstable();
    distinct.dedup();
    let long = chars.len() >= LONG_CHARS && distinct.len() >= LONG_DISTINCT;
    if !long && estimate_bits(&normal) < MIN_BITS {
        return Err(refuse(
            "is too easy to guess; use a longer password or several unrelated words",
        ));
    }
    Ok(())
}

fn repeats_every(chars: &[char], period: usize) -> bool {
    chars.iter().skip(period).zip(chars).all(|(a, b)| a == b)
}

fn pool(chars: &[char]) -> f64 {
    let has = |f: fn(&char) -> bool| chars.iter().any(f);
    let mut size = 0u32;
    for (found, add) in [
        (has(char::is_ascii_lowercase), 26),
        (has(char::is_ascii_uppercase), 26),
        (has(char::is_ascii_digit), 10),
        (has(|c| c.is_ascii() && !c.is_ascii_alphanumeric()), 33),
        (has(|c| !c.is_ascii()), 100),
    ] {
        if found {
            size += add;
        }
    }
    f64::from(size.max(2))
}

fn plain(c: char) -> char {
    match c.to_ascii_lowercase() {
        '@' | '4' => 'a',
        '0' => 'o',
        '1' | '!' => 'i',
        '3' => 'e',
        '$' | '5' => 's',
        '7' => 't',
        other => other,
    }
}

/// Characters at the start of `rest` that are a common word, the longest one.
fn word_len(rest: &[char]) -> usize {
    COMMON
        .iter()
        .filter(|word| {
            let mut left = rest.iter();
            word.chars().all(|w| {
                left.next()
                    .is_some_and(|c| c.to_ascii_lowercase() == w || plain(*c) == w)
            })
        })
        .map(|word| word.chars().count())
        .max()
        .unwrap_or(0)
}

/// Characters at the start of `rest` that walk one of `ROWS` forwards or backwards.
fn sequence_len(rest: &[char]) -> usize {
    let mut best = 0;
    for row in ROWS {
        let row: Vec<char> = row.chars().collect();
        let reversed: Vec<char> = row.iter().rev().copied().collect();
        for line in [&row, &reversed] {
            for start in 0..line.len() {
                let run = line
                    .iter()
                    .skip(start)
                    .zip(rest)
                    .take_while(|(a, b)| **a == b.to_ascii_lowercase())
                    .count();
                best = best.max(run);
            }
        }
    }
    best
}

fn year_len(rest: &[char]) -> usize {
    match rest {
        ['1', '9', a, b, ..] | ['2', '0', a, b, ..] if a.is_ascii_digit() && b.is_ascii_digit() => {
            4
        }
        _ => 0,
    }
}

/// The estimated strength of an already normalised password in bits.
pub fn estimate_bits(password: &str) -> f64 {
    let chars: Zeroizing<Vec<char>> = Zeroizing::new(password.chars().collect());
    // A whole unit said again is worth the unit and the count.
    let len = chars.len();
    for unit in 1..=len / 2 {
        if len.is_multiple_of(unit) && repeats_every(&chars, unit) {
            let head: Zeroizing<String> = Zeroizing::new(chars.iter().take(unit).collect());
            return estimate_bits(&head) + ((len / unit) as f64).log2();
        }
    }
    let each = pool(&chars).log2();
    let mut bits = 0.0;
    let mut at = 0;
    while at < len {
        let rest = chars.get(at..).unwrap_or_default();
        let repeat = rest.iter().take_while(|c| Some(*c) == rest.first()).count();
        let word = word_len(rest);
        let sequence = sequence_len(rest);
        let year = year_len(rest);
        let (used, cost) = if word >= 3 && word >= sequence {
            let capital = rest.iter().take(word).any(|c| c.is_ascii_uppercase());
            (
                word,
                (COMMON.len() as f64).log2() + f64::from(u8::from(capital)) + 1.0,
            )
        } else if sequence >= 3 {
            (sequence, each + (sequence as f64).log2())
        } else if year == 4 {
            (year, 7.0)
        } else if repeat >= 3 {
            (repeat, each + (repeat as f64).log2())
        } else {
            (1, each)
        };
        bits += cost;
        at += used;
    }
    bits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weak_passwords_are_refused() {
        for weak in [
            "",
            "short1!A",
            "elevenchars",
            "            ",
            "aaaaaaaaaaaa",
            "abababababab",
            "abcabcabcabca",
            "1234123412341234",
            "Password123!",
            "P@ssw0rd2024",
            "qwertyuiop12",
            "abcdefgh1234",
            "Sunshine1999!",
            "monkeymonkey",
            "123456789012",
        ] {
            assert!(check_master_password(weak).is_err(), "accepted {weak:?}");
        }
    }

    #[test]
    fn strong_passwords_are_accepted() {
        for strong in [
            "tR7#kq9!Lm2z",
            "correct horse battery staple",
            "qzkvmwpxrtbn",
            "violet-anchor-pudding-41",
            "Žluťoučký kůň úpěl ódy",
        ] {
            assert!(check_master_password(strong).is_ok(), "refused {strong:?}");
        }
    }

    #[test]
    fn length_bounds_count_characters_after_nfc() {
        let long: String = ('a'..='z').cycle().take(1025).collect();
        assert!(check_master_password(&long).is_err());
        // Six characters written as letter plus combining accent: twelve code points, six after NFC.
        let decomposed = "e\u{301}a\u{301}o\u{301}u\u{301}i\u{301}y\u{301}";
        assert_eq!(normalize(decomposed).chars().count(), 6);
        assert!(check_master_password(decomposed).is_err());
    }
}
