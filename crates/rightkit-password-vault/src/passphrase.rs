//! Passphrases from the EFF large wordlist, and usernames, chosen from the OS random source.
//!
//! The words are the Electronic Frontier Foundation's large wordlist (2016), used under CC BY 3.0 US:
//! <https://www.eff.org/deeplinks/2016/07/new-wordlists-random-passphrases>. The dice numbers were left out.

use std::sync::LazyLock;

use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::generator::{pick, uniform};
use crate::secret::{fill_random, SecretString};

/// Words in the list: six dice rolls give one word.
const WORDS: usize = 7776;
static LIST: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    include_str!("../data/eff_large_wordlist.txt")
        .lines()
        .collect()
});
/// The largest multiple of `WORDS` that fits in two bytes: values at or above it are rejected.
const LIMIT: usize = 65_536 - 65_536 % WORDS;
const MIN_WORDS: u8 = 3;
const MAX_WORDS: u8 = 12;
const MAX_SEPARATOR_CHARS: usize = 4;
const USERNAME_CHARS: usize = 12;
const USERNAME_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// How a passphrase is built. The default is six plain words joined by `-`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassphraseOptions {
    /// Words, 3 to 12.
    pub words: u8,
    /// Placed between words. At most 4 printable ASCII characters; may be empty.
    pub separator: String,
    /// Upper-case the first letter of every word.
    pub capitalize: bool,
    /// Append one random digit 0 to 9 after the last word, joined by the separator.
    pub number: bool,
}

impl Default for PassphraseOptions {
    fn default() -> Self {
        PassphraseOptions {
            words: 6,
            separator: "-".into(),
            capitalize: false,
            number: false,
        }
    }
}

/// How a generated username is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsernameStyle {
    /// Two words from the list joined by `.`.
    Words,
    /// Twelve random lowercase letters and digits.
    Random,
}

fn refused(reason: &'static str) -> Error {
    Error::Invalid {
        what: "passphrase options",
        reason,
    }
}

fn check(options: &PassphraseOptions) -> Result<()> {
    if !(MIN_WORDS..=MAX_WORDS).contains(&options.words) {
        return Err(refused("words must be 3 to 12"));
    }
    let separator_ok = options.separator.chars().count() <= MAX_SEPARATOR_CHARS
        && options.separator.bytes().all(|b| b.is_ascii_graphic());
    if !separator_ok {
        return Err(refused(
            "the separator is at most 4 printable ASCII characters",
        ));
    }
    Ok(())
}

/// One word, chosen uniformly by rejecting two-byte values at or above `LIMIT`.
fn word() -> Result<&'static str> {
    loop {
        let mut pair = [0u8; 2];
        fill_random(&mut pair)?;
        let value = usize::from(u16::from_be_bytes(pair));
        if value < LIMIT {
            return LIST.get(value % WORDS).copied().ok_or(Error::Invalid {
                what: "word list",
                reason: "has no entry for the chosen index",
            });
        }
    }
}

fn push_capitalized(text: &mut String, word: &str) {
    let mut chars = word.chars();
    if let Some(first) = chars.next() {
        text.push(first.to_ascii_uppercase());
    }
    text.push_str(chars.as_str());
}

/// A passphrase built from the options. Refused for a word count outside 3 to 12 or a bad separator.
pub fn generate_passphrase(options: &PassphraseOptions) -> Result<SecretString> {
    check(options)?;
    let longest = LIST.iter().map(|text| text.len()).max().unwrap_or(0);
    let separator = options.separator.len();
    // Reserved up front so the buffer never grows, and so no earlier copy of a word is left behind.
    let capacity = usize::from(options.words) * (longest + separator) + separator + 2;
    let mut text: Zeroizing<String> = Zeroizing::new(String::with_capacity(capacity));
    for i in 0..usize::from(options.words) {
        let next = word()?;
        if i > 0 {
            text.push_str(&options.separator);
        }
        if options.capitalize {
            push_capitalized(&mut text, next);
        } else {
            text.push_str(next);
        }
    }
    if options.number {
        let digit = u8::try_from(uniform(10)?).map_err(|_| Error::Random)?;
        text.push_str(&options.separator);
        text.push(char::from(b'0' + digit));
    }
    Ok(SecretString::new(std::mem::take(&mut *text)))
}

/// The bits of entropy in a passphrase from the options: log2 of the passphrases they can make.
/// Zero if the options are refused.
pub fn passphrase_entropy_bits(options: &PassphraseOptions) -> f64 {
    if check(options).is_err() {
        return 0.0;
    }
    let per_word = (WORDS as f64).log2();
    let digit = if options.number { 10f64.log2() } else { 0.0 };
    f64::from(options.words) * per_word + digit
}

/// A username in the given style. It is not secret, so it is returned as a plain string.
pub fn generate_username(style: UsernameStyle) -> Result<String> {
    match style {
        UsernameStyle::Words => {
            let first = word()?;
            let second = word()?;
            Ok(format!("{first}.{second}"))
        }
        UsernameStyle::Random => {
            let mut text = String::with_capacity(USERNAME_CHARS);
            for _ in 0..USERNAME_CHARS {
                text.push(char::from(pick(USERNAME_ALPHABET)?));
            }
            Ok(text)
        }
    }
}

#[cfg(test)]
#[path = "../tests/private/passphrase.rs"]
mod tests;
