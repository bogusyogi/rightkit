//! The report: ids, group labels, booleans and scores. No type here can hold a password, a hash or a prefix.

use serde::Serialize;

use crate::strength::WeakReason;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ItemHealth {
    pub item_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reused_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duplicate_group: Option<String>,
    /// 0 (trivial) to 4 (strong).
    pub weak_score: u8,
    /// `weak_score` below 2.
    pub weak: bool,
    pub weak_reasons: Vec<WeakReason>,
    /// `null` unless the opt-in breach check ran and answered for this item.
    pub breached: Option<bool>,
    pub old: bool,
    pub missing_2fa_hint: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub items: usize,
    pub reused_items: usize,
    pub reused_groups: usize,
    pub duplicate_items: usize,
    pub duplicate_groups: usize,
    pub weak: usize,
    pub old: usize,
    pub missing_2fa_hint: usize,
    /// `null` unless the breach check ran.
    pub breached: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HealthReport {
    pub items: Vec<ItemHealth>,
    pub summary: Summary,
}
