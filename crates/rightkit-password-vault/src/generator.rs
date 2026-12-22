//! Random password generator: rejection sampling, an unbiased shuffle, and site policies.

use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::secret::{fill_random, SecretString};

const LOWER: &[u8] = b"abcdefghijkmnopqrstuvwxyz";
const UPPER: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
const DIGITS: &[u8] = b"23456789";
const SYMBOLS: &[u8] = b"!#$%&*+-=?@^_";
/// Every letter and digit, used when look-alike characters are allowed.
const LOWER_ALL: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
const UPPER_ALL: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS_ALL: &[u8] = b"0123456789";

const MIN_LENGTH: usize = 8;
const MAX_LENGTH: usize = 128;

/// What a generated password is drawn from and must contain. The default is 20 characters from
/// all four classes, without look-alike characters (`l`, `I`, `O`, `0`, `1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordOptions {
    /// Characters, 8 to 128.
    pub length: usize,
    pub lower: bool,
    pub upper: bool,
    pub digits: bool,
    pub symbols: bool,
    /// Characters left out of every class.
    pub exclude: String,
    /// Fewest characters of each class. An enabled class always has at least one.
    pub min_lower: u8,
    pub min_upper: u8,
    pub min_digits: u8,
    pub min_symbols: u8,
    /// Replaces the default symbols. Each character must be ASCII punctuation.
    pub allowed_symbols: Option<String>,
    /// Leave out look-alike characters. Off admits `l I O 0 1`.
    pub avoid_ambiguous: bool,
}

impl Default for PasswordOptions {
    fn default() -> Self {
        PasswordOptions {
            length: 20,
            lower: true,
            upper: true,
            digits: true,
            symbols: true,
            exclude: String::new(),
            min_lower: 0,
            min_upper: 0,
            min_digits: 0,
            min_symbols: 0,
            allowed_symbols: None,
            avoid_ambiguous: true,
        }
    }
}

/// A website's password rules. `apply` checks them against the options before generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SitePolicy {
    pub min_length: usize,
    pub max_length: usize,
    /// The only symbols the site accepts. `None` leaves the symbols as the options have them.
    pub allowed_symbols: Option<String>,
    pub require_lower: bool,
    pub require_upper: bool,
    pub require_digits: bool,
    pub require_symbols: bool,
}

/// One character class after exclusions, and the fewest characters it must contribute.
struct Class {
    chars: Vec<u8>,
    min: usize,
}

fn refused(reason: &'static str) -> Error {
    Error::Invalid {
        what: "password options",
        reason,
    }
}

fn range_error() -> Error {
    Error::Invalid {
        what: "random choice",
        reason: "the range must be 1 to 256",
    }
}

/// A uniformly random index below `bound`, by rejecting the bytes that would favour some indexes.
pub(crate) fn uniform(bound: usize) -> Result<usize> {
    if bound == 0 || bound > 256 {
        return Err(range_error());
    }
    let limit = 256 - (256 % bound);
    loop {
        let mut b = [0u8; 1];
        fill_random(&mut b)?;
        let [byte] = b;
        if usize::from(byte) < limit {
            return Ok(usize::from(byte) % bound);
        }
    }
}

/// One character of `set`, chosen uniformly.
pub(crate) fn pick(set: &[u8]) -> Result<u8> {
    let index = uniform(set.len())?;
    set.get(index).copied().ok_or_else(range_error)
}

fn symbol_set(text: &str) -> Result<Vec<u8>> {
    let mut set: Vec<u8> = Vec::with_capacity(text.len());
    for c in text.chars() {
        let byte = u8::try_from(c)
            .ok()
            .filter(u8::is_ascii_punctuation)
            .ok_or_else(|| refused("allowed symbols must be ASCII punctuation"))?;
        if !set.contains(&byte) {
            set.push(byte);
        }
    }
    Ok(set)
}

fn class_of(set: &[u8], on: bool, min: u8, exclude: &[u8]) -> Result<Option<Class>> {
    if !on {
        if min > 0 {
            return Err(refused("a minimum is set for a class that is off"));
        }
        return Ok(None);
    }
    let chars: Vec<u8> = set
        .iter()
        .copied()
        .filter(|b| !exclude.contains(b))
        .collect();
    if chars.is_empty() {
        return Err(refused(
            "a chosen character class is empty after exclusions",
        ));
    }
    Ok(Some(Class {
        chars,
        min: usize::from(min).max(1),
    }))
}

/// The classes the options select, or the reason they cannot be generated.
fn plan(options: &PasswordOptions) -> Result<Vec<Class>> {
    if !(MIN_LENGTH..=MAX_LENGTH).contains(&options.length) {
        return Err(refused("length must be 8 to 128"));
    }
    let exclude = options.exclude.as_bytes();
    let (lower, upper, digits) = if options.avoid_ambiguous {
        (LOWER, UPPER, DIGITS)
    } else {
        (LOWER_ALL, UPPER_ALL, DIGITS_ALL)
    };
    let symbols = match &options.allowed_symbols {
        Some(text) => symbol_set(text)?,
        None => SYMBOLS.to_vec(),
    };
    let found = [
        class_of(lower, options.lower, options.min_lower, exclude)?,
        class_of(upper, options.upper, options.min_upper, exclude)?,
        class_of(digits, options.digits, options.min_digits, exclude)?,
        class_of(&symbols, options.symbols, options.min_symbols, exclude)?,
    ];
    let classes: Vec<Class> = found.into_iter().flatten().collect();
    if classes.is_empty() {
        return Err(refused("choose at least one character class"));
    }
    let minimum: usize = classes.iter().map(|c| c.min).sum();
    if minimum > options.length {
        return Err(refused("the minimums add up to more than the length"));
    }
    Ok(classes)
}

/// Whole-password draws tried before the minimums are refused as too rare to meet.
const MAX_DRAWS: usize = 4096;

/// A password drawn uniformly from the strings the options allow. Each draw is a whole password,
/// kept only when every class reaches its minimum, so no placement of the minimums is favoured.
pub fn generate_password(options: PasswordOptions) -> Result<SecretString> {
    let classes = plan(&options)?;
    let alphabet: Vec<u8> = classes
        .iter()
        .flat_map(|c| c.chars.iter().copied())
        .collect();
    for _ in 0..MAX_DRAWS {
        let mut bytes: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::with_capacity(options.length));
        for _ in 0..options.length {
            bytes.push(pick(&alphabet)?);
        }
        let met = classes
            .iter()
            .all(|class| bytes.iter().filter(|b| class.chars.contains(*b)).count() >= class.min);
        if met {
            let mut text = String::with_capacity(options.length);
            for byte in bytes.iter() {
                text.push(char::from(*byte));
            }
            return Ok(SecretString::new(text));
        }
    }
    Err(refused(
        "the minimums are too rare to meet within the draw limit",
    ))
}

/// Rows of Pascal's triangle up to `size`, as `f64`.
fn pascal_rows(size: usize) -> Vec<Vec<f64>> {
    let mut rows: Vec<Vec<f64>> = vec![vec![1.0]];
    for n in 1..=size {
        let mut row = vec![1.0_f64; n + 1];
        if let Some(prev) = rows.last() {
            for k in 1..n {
                let left = prev.get(k - 1).copied().unwrap_or(0.0);
                let up = prev.get(k).copied().unwrap_or(0.0);
                if let Some(slot) = row.get_mut(k) {
                    *slot = left + up;
                }
            }
        }
        rows.push(row);
    }
    rows
}

fn choose(rows: &[Vec<f64>], n: usize, k: usize) -> f64 {
    rows.get(n)
        .and_then(|row| row.get(k))
        .copied()
        .unwrap_or(0.0)
}

/// The bits of entropy in the options: log2 of the strings they can produce. Zero if refused.
pub fn entropy_bits(options: &PasswordOptions) -> f64 {
    let Ok(classes) = plan(options) else {
        return 0.0;
    };
    let length = options.length;
    let rows = pascal_rows(length);
    // ways[used]: strings placing the classes so far in `used` positions.
    let mut ways = vec![0.0_f64; length + 1];
    if let Some(first) = ways.first_mut() {
        *first = 1.0;
    }
    for class in &classes {
        let size = class.chars.len() as f64;
        let mut next = vec![0.0_f64; length + 1];
        for (used, &count) in ways.iter().enumerate() {
            if count <= 0.0 {
                continue;
            }
            let free = length - used;
            for n in class.min..=free {
                let placed = choose(&rows, free, n) * size.powi(n as i32);
                if let Some(slot) = next.get_mut(used + n) {
                    *slot += count * placed;
                }
            }
        }
        ways = next;
    }
    let total = ways.last().copied().unwrap_or(0.0);
    if total > 0.0 {
        total.log2()
    } else {
        0.0
    }
}

impl SitePolicy {
    /// The options with the site's rules applied. A length outside the site's range is refused.
    pub fn apply(&self, mut options: PasswordOptions) -> Result<PasswordOptions> {
        if self.min_length > self.max_length {
            return Err(refused("the site's length range is empty"));
        }
        if !(self.min_length..=self.max_length).contains(&options.length) {
            return Err(refused("the length is outside the site's range"));
        }
        if let Some(site) = &self.allowed_symbols {
            symbol_set(site)?;
            let narrowed = match &options.allowed_symbols {
                Some(own) => own.chars().filter(|c| site.contains(*c)).collect(),
                None => site.clone(),
            };
            options.allowed_symbols = Some(narrowed);
        }
        options.lower |= self.require_lower;
        options.upper |= self.require_upper;
        options.digits |= self.require_digits;
        options.symbols |= self.require_symbols;
        Ok(options)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn only_lower(length: usize) -> PasswordOptions {
        PasswordOptions {
            length,
            upper: false,
            digits: false,
            symbols: false,
            ..PasswordOptions::default()
        }
    }

    #[test]
    fn minimums_hold_over_500_draws() -> Result<()> {
        let options = PasswordOptions {
            length: 16,
            min_lower: 3,
            min_upper: 2,
            min_digits: 4,
            min_symbols: 2,
            ..PasswordOptions::default()
        };
        for _ in 0..500 {
            let password = generate_password(options.clone())?;
            let text = password.expose();
            assert_eq!(text.len(), 16);
            assert!(text.bytes().filter(u8::is_ascii_lowercase).count() >= 3);
            assert!(text.bytes().filter(u8::is_ascii_uppercase).count() >= 2);
            assert!(text.bytes().filter(u8::is_ascii_digit).count() >= 4);
            assert!(text.bytes().filter(|b| SYMBOLS.contains(b)).count() >= 2);
        }
        Ok(())
    }

    #[test]
    fn every_enabled_class_appears_by_default() -> Result<()> {
        for _ in 0..200 {
            let password = generate_password(PasswordOptions::default())?;
            let text = password.expose();
            assert_eq!(text.len(), 20);
            assert!(text.bytes().any(|b| b.is_ascii_lowercase()));
            assert!(text.bytes().any(|b| b.is_ascii_uppercase()));
            assert!(text.bytes().any(|b| b.is_ascii_digit()));
            assert!(text.bytes().any(|b| SYMBOLS.contains(&b)));
            assert!(text.bytes().all(|b| !b"lIO01".contains(&b)));
        }
        Ok(())
    }

    #[test]
    fn excluded_characters_never_appear() -> Result<()> {
        let options = PasswordOptions {
            length: 40,
            exclude: "abcABC2345!#".into(),
            ..PasswordOptions::default()
        };
        for _ in 0..100 {
            let password = generate_password(options.clone())?;
            assert!(password
                .expose()
                .bytes()
                .all(|b| !options.exclude.as_bytes().contains(&b)));
        }
        Ok(())
    }

    #[test]
    fn characters_are_spread_evenly() -> Result<()> {
        let mut counts: BTreeMap<u8, usize> = BTreeMap::new();
        for _ in 0..1_000 {
            let password = generate_password(only_lower(16))?;
            for b in password.expose().bytes() {
                *counts.entry(b).or_insert(0) += 1;
            }
        }
        // 16,000 draws over 25 letters: an expected 640 each, with a generous band.
        assert_eq!(counts.len(), 25);
        for (byte, count) in &counts {
            assert!(
                (480..=800).contains(count),
                "{} drawn {count} times",
                char::from(*byte)
            );
        }
        Ok(())
    }

    #[test]
    fn impossible_options_are_refused() {
        let refused_options = |options: PasswordOptions| generate_password(options).is_err();
        assert!(refused_options(PasswordOptions {
            length: 7,
            ..PasswordOptions::default()
        }));
        assert!(refused_options(PasswordOptions {
            length: 129,
            ..PasswordOptions::default()
        }));
        assert!(refused_options(PasswordOptions {
            lower: false,
            upper: false,
            digits: false,
            symbols: false,
            ..PasswordOptions::default()
        }));
        assert!(refused_options(PasswordOptions {
            digits: false,
            min_digits: 1,
            ..PasswordOptions::default()
        }));
        assert!(refused_options(PasswordOptions {
            exclude: "23456789".into(),
            ..PasswordOptions::default()
        }));
        assert!(refused_options(PasswordOptions {
            exclude: "abcdefghijkmnopqrstuvwxyz".into(),
            ..only_lower(12)
        }));
        assert!(refused_options(PasswordOptions {
            min_lower: 15,
            min_upper: 15,
            ..PasswordOptions::default()
        }));
        assert!(refused_options(PasswordOptions {
            length: 8,
            min_digits: 9,
            ..PasswordOptions::default()
        }));
        assert!(refused_options(PasswordOptions {
            allowed_symbols: Some("a1".into()),
            ..PasswordOptions::default()
        }));
        assert!(refused_options(PasswordOptions {
            allowed_symbols: Some(String::new()),
            ..PasswordOptions::default()
        }));
    }

    #[test]
    fn entropy_counts_the_strings_the_options_allow() {
        // Lower case only: 25 letters without `l`, eight places.
        let bits = entropy_bits(&only_lower(8));
        assert!((bits - 8.0 * 25f64.log2()).abs() < 1e-6, "{bits}");
        // Eight digits, all of them minimums: exactly 8^8 strings.
        let digits = PasswordOptions {
            length: 8,
            lower: false,
            upper: false,
            symbols: false,
            min_digits: 8,
            ..PasswordOptions::default()
        };
        assert!((entropy_bits(&digits) - 24.0).abs() < 1e-6);
        let default = entropy_bits(&PasswordOptions::default());
        assert!(
            default > 120.0 && default < 20.0 * 70f64.log2(),
            "{default}"
        );
        let refused = PasswordOptions {
            length: 4,
            ..PasswordOptions::default()
        };
        assert_eq!(entropy_bits(&refused), 0.0);
    }

    #[test]
    fn site_policy_applies_its_rules_and_refuses_what_it_cannot_meet() -> Result<()> {
        let site = SitePolicy {
            min_length: 8,
            max_length: 16,
            allowed_symbols: Some("!@#".into()),
            require_lower: true,
            require_upper: true,
            require_digits: true,
            require_symbols: true,
        };
        let applied = site.apply(PasswordOptions {
            length: 12,
            lower: false,
            ..PasswordOptions::default()
        })?;
        assert!(applied.lower);
        assert_eq!(applied.allowed_symbols.as_deref(), Some("!@#"));
        for _ in 0..50 {
            let password = generate_password(applied.clone())?;
            let text = password.expose();
            assert!(text
                .chars()
                .all(|c| !c.is_ascii_punctuation() || "!@#".contains(c)));
            assert!(text.bytes().any(|b| b.is_ascii_lowercase()));
        }
        let narrowed = site.apply(PasswordOptions {
            length: 12,
            allowed_symbols: Some("@%".into()),
            ..PasswordOptions::default()
        })?;
        assert_eq!(narrowed.allowed_symbols.as_deref(), Some("@"));
        assert!(site
            .apply(PasswordOptions {
                length: 20,
                ..PasswordOptions::default()
            })
            .is_err());
        let inverted = SitePolicy {
            min_length: 16,
            max_length: 8,
            ..site.clone()
        };
        assert!(inverted
            .apply(PasswordOptions {
                length: 12,
                ..PasswordOptions::default()
            })
            .is_err());
        let not_punctuation = SitePolicy {
            allowed_symbols: Some("a!".into()),
            ..site
        };
        assert!(not_punctuation
            .apply(PasswordOptions {
                length: 12,
                ..PasswordOptions::default()
            })
            .is_err());
        Ok(())
    }

    #[test]
    fn a_generated_password_does_not_print() -> Result<()> {
        let password = generate_password(PasswordOptions::default())?;
        assert_eq!(format!("{password:?}"), "SecretString(20 bytes)");
        Ok(())
    }
}
