//! The report: ids, group labels, booleans and scores. No type here can hold a password, a hash or a prefix.

use serde::Serialize;

use crate::strength::WeakReason;

/// The health facts for one item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ItemHealth {
    /// The id the engine gave the item.
    pub item_id: String,
    /// `reuse-N` when another item has the same password; absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reused_group: Option<String>,
    /// `dup-N` when another item has the same site and username; absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duplicate_group: Option<String>,
    /// 0 (trivial) to 4 (strong).
    pub weak_score: u8,
    /// `weak_score` below 2.
    pub weak: bool,
    /// Why the password is weak, each reason once.
    pub weak_reasons: Vec<WeakReason>,
    /// `null` unless the opt-in breach check ran and answered for this item.
    pub breached: Option<bool>,
    /// The revision is at least the old threshold. Age alone is not a weakness.
    pub old: bool,
    /// The site offers two-factor sign-in and the item has no TOTP seed.
    pub missing_2fa_hint: bool,
}

/// Counts over the whole report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Summary {
    /// Items analyzed.
    pub items: usize,
    /// Items that share a password with another item.
    pub reused_items: usize,
    /// Number of reuse groups.
    pub reused_groups: usize,
    /// Items that share a site and username with another item.
    pub duplicate_items: usize,
    /// Number of duplicate groups.
    pub duplicate_groups: usize,
    /// Items with `weak` set.
    pub weak: usize,
    /// Items with `old` set.
    pub old: usize,
    /// Items with `missing_2fa_hint` set.
    pub missing_2fa_hint: usize,
    /// Items in the breach check that were found in the corpus. `null` when no lookup answered, so an unchecked vault is
    /// never reported as safe. A count beside `lookups_failed > 0` does not cover the items whose lookup failed.
    pub breached: Option<usize>,
    /// Lookups that failed for a reason other than the check being off. Those items stay `null`.
    pub lookups_failed: u32,
}

/// The report for a set of items, in the order the items were given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HealthReport {
    /// One entry per input item, in input order.
    pub items: Vec<ItemHealth>,
    /// Counts over `items`.
    pub summary: Summary,
}
