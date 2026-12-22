//! Opt-in breach check by k-anonymity range query. Only the first 5 hex characters of the SHA-1 of a password reach a
//! `BreachChecker`; the suffix is compared here. Ranges are cached in memory only and never written anywhere.

use std::collections::HashMap;
use std::sync::Mutex;

use sha1::{Digest, Sha1};
use zeroize::Zeroizing;

use crate::analyze::HealthInput;
use crate::error::BreachError;
use crate::report::HealthReport;

/// Length of the hex prefix a checker receives. The rest of the SHA-1 is compared locally and never sent.
pub const PREFIX_LEN: usize = 5;
const CACHE_LIMIT: usize = 4096;

/// One line of a range answer. `count == 0` is a padding entry and never a match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeEntry {
    /// 35 uppercase hex characters.
    pub suffix: String,
    /// How many times the password appears in the corpus; 0 marks a padding entry.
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
    /// A scanner that asks `checker` for ranges. The cache starts empty and lives only as long as the scanner.
    pub fn new(checker: &'a dyn BreachChecker) -> BreachScanner<'a> {
        BreachScanner {
            checker,
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// Drops every cached range so the next lookup asks the checker again.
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

/// Fill `breached` and `lookups_failed` in a report made from the same `items` (same order). An item whose lookup fails,
/// or that has no password, stays `null`; a `null` is never read as safe. `summary.breached` is `null` unless at least one
/// lookup answered. A `Disabled` answer stops the scan at once with every item and the summary `null`.
pub fn apply_breach_check(
    report: &mut HealthReport,
    items: &[HealthInput],
    scanner: &BreachScanner<'_>,
) {
    let mut answered = 0usize;
    let mut found_count = 0usize;
    let mut failed = 0u32;
    let mut disabled = false;
    for (health, input) in report.items.iter_mut().zip(items.iter()) {
        health.breached = None;
        if input.password.is_empty() {
            continue;
        }
        match scanner.is_breached(&input.password) {
            Ok(found) => {
                answered += 1;
                health.breached = Some(found);
                if found {
                    found_count += 1;
                }
            }
            Err(BreachError::Disabled) => {
                disabled = true;
                break;
            }
            Err(_) => failed = failed.saturating_add(1),
        }
    }
    if disabled {
        for h in report.items.iter_mut() {
            h.breached = None;
        }
        report.summary.breached = None;
        report.summary.lookups_failed = 0;
    } else {
        report.summary.breached = if answered > 0 {
            Some(found_count)
        } else {
            None
        };
        report.summary.lookups_failed = failed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze::{analyze_with, Options};

    fn upper_sha1(password: &str) -> String {
        Sha1::digest(password.as_bytes())
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect()
    }

    fn prefix_of(password: &str) -> String {
        upper_sha1(password)
            .get(..PREFIX_LEN)
            .unwrap_or_default()
            .to_string()
    }

    fn suffix_of(password: &str) -> String {
        upper_sha1(password)
            .get(PREFIX_LEN..)
            .unwrap_or_default()
            .to_string()
    }

    /// Answers for one prefix with one breached suffix; every other prefix fails with a network error.
    struct OnePrefix {
        prefix: String,
        suffix: String,
    }

    impl BreachChecker for OnePrefix {
        fn range(&self, prefix: &str) -> Result<Vec<RangeEntry>, BreachError> {
            if prefix == self.prefix {
                Ok(vec![RangeEntry {
                    suffix: self.suffix.clone(),
                    count: 3,
                }])
            } else {
                Err(BreachError::Network)
            }
        }
    }

    struct AlwaysDown;

    impl BreachChecker for AlwaysDown {
        fn range(&self, _prefix: &str) -> Result<Vec<RangeEntry>, BreachError> {
            Err(BreachError::Network)
        }
    }

    fn inputs(passwords: &[&str]) -> Vec<HealthInput> {
        passwords
            .iter()
            .enumerate()
            .map(|(i, pw)| HealthInput::new(format!("item_{i}"), Zeroizing::new(pw.to_string())))
            .collect()
    }

    fn run(passwords: &[&str], checker: &dyn BreachChecker) -> HealthReport {
        let items = inputs(passwords);
        let mut report = analyze_with(&items, &Options::default());
        apply_breach_check(&mut report, &items, &BreachScanner::new(checker));
        report
    }

    #[test]
    fn one_answer_gives_a_count_and_unanswered_items_stay_null() -> Result<(), BreachError> {
        let checker = OnePrefix {
            prefix: prefix_of("hit-password-1"),
            suffix: suffix_of("hit-password-1"),
        };
        let report = run(&["hit-password-1", "miss-password-2"], &checker);
        let statuses: Vec<Option<bool>> = report.items.iter().map(|h| h.breached).collect();
        assert_eq!(statuses, vec![Some(true), None]);
        assert_eq!(report.summary.breached, Some(1));
        assert_eq!(report.summary.lookups_failed, 1);
        Ok(())
    }

    #[test]
    fn when_no_lookup_succeeds_the_summary_is_null_and_nothing_is_safe() -> Result<(), BreachError>
    {
        let report = run(&["alpha-password-1", "beta-password-2"], &AlwaysDown);
        assert!(report.items.iter().all(|h| h.breached.is_none()));
        assert_eq!(report.summary.breached, None);
        assert_eq!(report.summary.lookups_failed, 2);
        Ok(())
    }

    #[test]
    fn a_disabled_check_leaves_everything_null_and_counts_no_failure() -> Result<(), BreachError> {
        let report = run(&["alpha-password-1"], &DisabledBreachChecker);
        assert!(report.items.iter().all(|h| h.breached.is_none()));
        assert_eq!(report.summary.breached, None);
        assert_eq!(report.summary.lookups_failed, 0);
        Ok(())
    }

    #[test]
    fn an_item_without_a_password_is_not_a_failed_lookup() -> Result<(), BreachError> {
        let checker = OnePrefix {
            prefix: prefix_of("hit-password-1"),
            suffix: suffix_of("hit-password-1"),
        };
        let report = run(&["", "hit-password-1"], &checker);
        let statuses: Vec<Option<bool>> = report.items.iter().map(|h| h.breached).collect();
        assert_eq!(statuses, vec![None, Some(true)]);
        assert_eq!(report.summary.breached, Some(1));
        assert_eq!(report.summary.lookups_failed, 0);
        Ok(())
    }

    #[test]
    fn an_unanswered_lookup_is_not_a_zero_count() -> Result<(), BreachError> {
        let checker = OnePrefix {
            prefix: prefix_of("some-other-password"),
            suffix: suffix_of("some-other-password"),
        };
        let report = run(&["hit-password-1"], &checker);
        assert_eq!(report.summary.breached, None);
        assert_eq!(report.summary.lookups_failed, 1);
        Ok(())
    }

    #[test]
    fn a_range_body_skips_lines_that_do_not_parse() -> Result<(), BreachError> {
        let body = format!("{}:2\nnot-a-line\n{}:x\n", "A".repeat(35), "B".repeat(34));
        let entries = parse_range(&body);
        assert_eq!(entries.len(), 1);
        let first = entries.first().ok_or(BreachError::BadResponse)?;
        assert_eq!(first.count, 2);
        assert_eq!(first.suffix.len(), 35);
        Ok(())
    }
}
