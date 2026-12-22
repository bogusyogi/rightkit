//! `analyze`: the pure, local part. Nothing here touches the network, the disk or a clock.

use std::collections::HashMap;
use std::fmt;

use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

use crate::report::{HealthReport, ItemHealth, Summary};
use crate::strength::assess;
use crate::twofa::{site_key, site_label, TwoFactorSites};

/// One item as the engine hands it over. The password is a zeroizing secret that the engine revealed for this call.
pub struct HealthInput {
    /// The id the engine gave the item; it is the only identity that reaches the report.
    pub item_id: String,
    /// The item's site origins, in the order the engine stores them.
    pub origins: Vec<String>,
    /// The login name, if the item has one.
    pub username: Option<String>,
    /// The password for this call only; it is zeroed when the input is dropped.
    pub password: Zeroizing<String>,
    /// Seconds since the current revision was saved; `None` when unknown (never old).
    pub age_secs: Option<u64>,
    /// The item holds a TOTP seed.
    pub has_totp: bool,
}

impl HealthInput {
    /// An item with the given id and password and no origin, username, age or TOTP seed. Set those fields after.
    pub fn new(item_id: impl Into<String>, password: Zeroizing<String>) -> HealthInput {
        HealthInput {
            item_id: item_id.into(),
            origins: Vec::new(),
            username: None,
            password,
            age_secs: None,
            has_totp: false,
        }
    }
}

impl fmt::Debug for HealthInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "HealthInput({}, password {} bytes)",
            self.item_id,
            self.password.len()
        )
    }
}

/// Thresholds for one analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// A revision this old or older is `old`. Default 365 days.
    pub old_after_secs: u64,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            old_after_secs: 365 * 24 * 60 * 60,
        }
    }
}

/// Analyzes the items with the default options and the builtin two-factor list. The breach fields stay `null`.
pub fn analyze(items: &[HealthInput]) -> HealthReport {
    analyze_with(items, &Options::default())
}

fn fingerprint(key: &[u8; 32], password: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(key);
    h.update((password.len() as u64).to_be_bytes());
    h.update(password.as_bytes());
    let digest = h.finalize();
    let mut out = [0u8; 32];
    for (o, b) in out.iter_mut().zip(digest.iter()) {
        *o = *b;
    }
    out
}

fn find(parent: &mut [usize], mut x: usize) -> usize {
    while let Some(&p) = parent.get(x) {
        if p == x {
            break;
        }
        let gp = parent.get(p).copied().unwrap_or(p);
        if let Some(slot) = parent.get_mut(x) {
            *slot = gp;
        }
        x = gp;
    }
    x
}

/// Reuse groups: item index -> ordinal group number (1-based, by first member).
fn reuse_groups(items: &[HealthInput]) -> HashMap<usize, usize> {
    // The key exists only to keep the digests out of reach of an offline guess if they were ever read from memory.
    // If the system generator fails the grouping is still exact; only that extra protection is lost.
    let mut key = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut key[..]).unwrap_or_default();
    let mut prints: Vec<(usize, [u8; 32])> = items
        .iter()
        .enumerate()
        .filter(|(_, it)| !it.password.is_empty())
        .map(|(i, it)| (i, fingerprint(&key, &it.password)))
        .collect();
    let mut by_print: HashMap<[u8; 32], Vec<usize>> = HashMap::new();
    for (i, p) in &prints {
        by_print.entry(*p).or_default().push(*i);
    }
    let mut groups: Vec<Vec<usize>> = by_print.values().filter(|v| v.len() > 1).cloned().collect();
    for (_, p) in prints.iter_mut() {
        p.zeroize();
    }
    for (mut k, _) in by_print.drain() {
        k.zeroize();
    }
    groups.sort_by_key(|g| g.first().copied().unwrap_or(usize::MAX));
    let mut out = HashMap::new();
    for (n, g) in groups.iter().enumerate() {
        for i in g {
            out.insert(*i, n + 1);
        }
    }
    out
}

/// Duplicate groups: same site and username, merged across items that share any (site, username) pair.
fn duplicate_groups(items: &[HealthInput]) -> HashMap<usize, usize> {
    let mut parent: Vec<usize> = (0..items.len()).collect();
    let mut seen: HashMap<(String, String), usize> = HashMap::new();
    for (i, it) in items.iter().enumerate() {
        let user = it.username.as_deref().unwrap_or("").trim().to_lowercase();
        for origin in &it.origins {
            let site = site_key(origin);
            if site.is_empty() {
                continue;
            }
            match seen.get(&(site.clone(), user.clone())) {
                Some(&j) => {
                    let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                    if a != b {
                        let (lo, hi) = (a.min(b), a.max(b));
                        if let Some(slot) = parent.get_mut(hi) {
                            *slot = lo;
                        }
                    }
                }
                None => {
                    seen.insert((site, user.clone()), i);
                }
            }
        }
    }
    let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..items.len() {
        let root = find(&mut parent, i);
        members.entry(root).or_default().push(i);
    }
    let mut groups: Vec<Vec<usize>> = members.into_values().filter(|v| v.len() > 1).collect();
    groups.sort_by_key(|g| g.first().copied().unwrap_or(usize::MAX));
    let mut out = HashMap::new();
    for (n, g) in groups.iter().enumerate() {
        for i in g {
            out.insert(*i, n + 1);
        }
    }
    out
}

/// Analyzes the items with the given options and the builtin two-factor list.
pub fn analyze_with(items: &[HealthInput], options: &Options) -> HealthReport {
    analyze_with_sites(items, options, &TwoFactorSites::builtin())
}

/// As [`analyze_with`], with the two-factor site list given by the caller (for example a newer list from JSON).
pub fn analyze_with_sites(
    items: &[HealthInput],
    options: &Options,
    sites: &TwoFactorSites,
) -> HealthReport {
    let reused = reuse_groups(items);
    let dups = duplicate_groups(items);

    let mut out = Vec::with_capacity(items.len());
    for (i, it) in items.iter().enumerate() {
        let mut context: Vec<String> = Vec::new();
        if let Some(u) = it.username.as_deref() {
            let u = u.trim().to_lowercase();
            // An e-mail address contributes its local part as well as the whole.
            if let Some((local, _)) = u.split_once('@') {
                context.push(local.to_string());
            }
            context.push(u);
        }
        context.extend(it.origins.iter().filter_map(|o| site_label(o)));
        let strength = assess(&it.password, &context);
        out.push(ItemHealth {
            item_id: it.item_id.clone(),
            reused_group: reused.get(&i).map(|n| format!("reuse-{n}")),
            duplicate_group: dups.get(&i).map(|n| format!("dup-{n}")),
            weak_score: strength.score,
            weak: strength.score < 2,
            weak_reasons: strength.reasons,
            breached: None,
            old: it.age_secs.is_some_and(|a| a >= options.old_after_secs),
            missing_2fa_hint: !it.has_totp && it.origins.iter().any(|o| sites.offers_2fa(o)),
        });
    }

    let summary = Summary {
        items: out.len(),
        reused_items: reused.len(),
        reused_groups: reused.values().copied().max().unwrap_or(0),
        duplicate_items: dups.len(),
        duplicate_groups: dups.values().copied().max().unwrap_or(0),
        weak: out.iter().filter(|h| h.weak).count(),
        old: out.iter().filter(|h| h.old).count(),
        missing_2fa_hint: out.iter().filter(|h| h.missing_2fa_hint).count(),
        breached: None,
        lookups_failed: 0,
    };
    HealthReport {
        items: out,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::twofa::SiteListError;

    fn login(id: &str, password: &str, origin: &str) -> HealthInput {
        let mut input = HealthInput::new(id, Zeroizing::new(password.to_string()));
        input.origins = vec![origin.to_string()];
        input
    }

    #[test]
    fn an_unchecked_report_has_no_breach_answer_and_no_failures() -> Result<(), SiteListError> {
        let items = vec![login("a", "Xq7!vR2#mT9@pL4$", "https://example.org")];
        let report = analyze(&items);
        assert_eq!(report.summary.breached, None);
        assert_eq!(report.summary.lookups_failed, 0);
        assert!(report.items.iter().all(|h| h.breached.is_none()));
        Ok(())
    }

    #[test]
    fn a_newer_site_list_adds_a_two_factor_hint_the_builtin_list_does_not(
    ) -> Result<(), SiteListError> {
        let items = vec![login("a", "Xq7!vR2#mT9@pL4$", "https://example.org")];
        let builtin = analyze(&items);
        assert_eq!(builtin.summary.missing_2fa_hint, 0);

        let newer = TwoFactorSites::builtin()
            .upgrade_from_json(r#"{"version": 2, "domains": ["example.org"]}"#)?;
        let report = analyze_with_sites(&items, &Options::default(), &newer);
        assert_eq!(report.summary.missing_2fa_hint, 1);
        Ok(())
    }

    #[test]
    fn age_alone_is_reported_as_old_without_any_weakness_flag() -> Result<(), SiteListError> {
        let mut input = login("a", "Xq7!vR2#mT9@pL4$", "https://example.org");
        input.age_secs = Some(400 * 24 * 60 * 60);
        let report = analyze(&[input]);
        let item = report.items.first();
        assert_eq!(item.map(|h| h.old), Some(true));
        assert_eq!(item.map(|h| h.weak), Some(false));
        Ok(())
    }
}
