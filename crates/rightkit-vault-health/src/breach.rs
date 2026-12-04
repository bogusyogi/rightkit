//! Opt-in breach check by k-anonymity range query. Only the first 5 hex characters of the SHA-1 of a password reach a
//! `BreachChecker`; the suffix is compared here. Ranges are cached in memory only and never written anywhere.

use std::collections::HashMap;
use std::sync::Mutex;

use sha1::{Digest, Sha1};
use zeroize::Zeroizing;

use crate::analyze::HealthInput;
use crate::error::BreachError;
use crate::report::HealthReport;

pub const PREFIX_LEN: usize = 5;
const CACHE_LIMIT: usize = 4096;

/// One line of a range answer. `count == 0` is a padding entry and never a match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeEntry {
    /// 35 uppercase hex characters.
    pub suffix: String,
    pub count: u64,
}

/// Where range answers come from. The engine passes `DisabledBreachChecker` (or no scanner) to keep the network off.
pub trait BreachChecker: Send + Sync {
    /// The entries for one 5-character uppercase hex prefix.
    fn range(&self, prefix: &str) -> Result<Vec<RangeEntry>, BreachError>;
}

/// Refuses every query: the breach check is off and no network code runs.
#[derive(Debug, Clone, Copy, Default)]
pub struct DisabledBreachChecker;

impl BreachChecker for DisabledBreachChecker {
    fn range(&self, _prefix: &str) -> Result<Vec<RangeEntry>, BreachError> {
        Err(BreachError::Disabled)
    }
}

/// Parse a Pwned Passwords range body (`SUFFIX:COUNT` per line). Lines that do not parse are skipped.
pub fn parse_range(body: &str) -> Vec<RangeEntry> {
    body.lines()
        .filter_map(|line| {
            let (suffix, count) = line.trim().split_once(':')?;
            let suffix = suffix.trim();
            if suffix.len() != 40 - PREFIX_LEN || !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            Some(RangeEntry {
                suffix: suffix.to_ascii_uppercase(),
                count: count.trim().parse().ok()?,
            })
        })
        .collect()
}

fn sha1_hex_upper(password: &str) -> Zeroizing<String> {
    let digest = Sha1::digest(password.as_bytes());
    let mut s = String::with_capacity(40);
    for b in digest.iter() {
        s.push_str(&format!("{b:02X}"));
    }
    Zeroizing::new(s)
}

/// Looks passwords up through a checker with an in-memory range cache.
pub struct BreachScanner<'a> {
    checker: &'a dyn BreachChecker,
    cache: Mutex<HashMap<String, Vec<String>>>,
}

impl<'a> BreachScanner<'a> {
    pub fn new(checker: &'a dyn BreachChecker) -> BreachScanner<'a> {
        BreachScanner {
            checker,
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn clear_cache(&self) {
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// `Ok(true)` when the password is in the corpus. Asks the checker for the prefix only if it is not cached.
    pub fn is_breached(&self, password: &str) -> Result<bool, BreachError> {
        let hash = sha1_hex_upper(password);
        let (prefix, suffix) = match (hash.get(..PREFIX_LEN), hash.get(PREFIX_LEN..)) {
            (Some(p), Some(s)) => (p, s),
            _ => return Err(BreachError::BadResponse),
        };
        {
            let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(hits) = cache.get(prefix) {
                return Ok(hits.iter().any(|h| h == suffix));
            }
        }
        let entries = self.checker.range(prefix)?;
        let hits: Vec<String> = entries
            .into_iter()
            .filter(|e| e.count > 0)
            .map(|e| e.suffix.to_ascii_uppercase())
            .collect();
        let found = hits.iter().any(|h| h == suffix);
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if cache.len() >= CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(prefix.to_string(), hits);
        Ok(found)
    }
}

/// Fill `breached` in a report made from the same `items` (same order). An item whose lookup fails, or that has no
/// password, stays `null`. A `Disabled` answer stops the scan at once with every item `null`.
pub fn apply_breach_check(
    report: &mut HealthReport,
    items: &[HealthInput],
    scanner: &BreachScanner<'_>,
) {
    let mut count = 0usize;
    let mut disabled = false;
    for (health, input) in report.items.iter_mut().zip(items.iter()) {
        health.breached = None;
        if input.password.is_empty() {
            continue;
        }
        match scanner.is_breached(&input.password) {
            Ok(found) => {
                health.breached = Some(found);
                if found {
                    count += 1;
                }
            }
            Err(BreachError::Disabled) => {
                disabled = true;
                break;
            }
            Err(_) => {}
        }
    }
    if disabled {
        for h in report.items.iter_mut() {
            h.breached = None;
        }
        report.summary.breached = None;
    } else {
        report.summary.breached = Some(count);
    }
}
