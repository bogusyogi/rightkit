//! Random password generator: uniform choice by rejection sampling, at least one character of every chosen class.

use crate::error::{Error, Result};
use crate::secret::{fill_random, SecretString};

const LOWER: &[u8] = b"abcdefghijkmnopqrstuvwxyz";
const UPPER: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
const DIGITS: &[u8] = b"23456789";
const SYMBOLS: &[u8] = b"!#$%&*+-=?@^_";

/// Which character classes a generated password draws from. Look-alike characters (`l`, `I`, `O`, `0`, `1`) are left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PasswordOptions {
    pub length: usize,
    pub lower: bool,
    pub upper: bool,
    pub digits: bool,
    pub symbols: bool,
}

impl Default for PasswordOptions {
    fn default() -> Self {
        PasswordOptions {
            length: 20,
            lower: true,
            upper: true,
            digits: true,
            symbols: true,
        }
    }
}

fn uniform(bound: usize) -> Result<usize> {
    // bound is at most 70: one byte, rejecting the tail that would bias the result.
    let limit = 256 - (256 % bound);
    loop {
        let mut b = [0u8; 1];
        fill_random(&mut b)?;
        if usize::from(b[0]) < limit {
            return Ok(usize::from(b[0]) % bound);
        }
    }
}

pub fn generate_password(options: PasswordOptions) -> Result<SecretString> {
    let classes: Vec<&[u8]> = [
        (options.lower, LOWER),
        (options.upper, UPPER),
        (options.digits, DIGITS),
        (options.symbols, SYMBOLS),
    ]
    .into_iter()
    .filter_map(|(on, set)| on.then_some(set))
    .collect();
    if classes.is_empty() {
        return Err(Error::Invalid {
            what: "password options",
            reason: "choose at least one character class",
        });
    }
    if !(8..=128).contains(&options.length) {
        return Err(Error::Invalid {
            what: "password options",
            reason: "length must be 8 to 128",
        });
    }
    let alphabet: Vec<u8> = classes.iter().flat_map(|c| c.iter().copied()).collect();
    loop {
        let mut out = String::with_capacity(options.length);
        for _ in 0..options.length {
            out.push(alphabet[uniform(alphabet.len())?] as char);
        }
        let candidate = SecretString::new(out);
        if classes
            .iter()
            .all(|c| candidate.expose().bytes().any(|b| c.contains(&b)))
        {
            return Ok(candidate);
        }
    }
}
