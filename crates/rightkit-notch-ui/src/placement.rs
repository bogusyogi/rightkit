//! Which settings move the docked windows: two snapshots that differ need the windows placed
//! again, and a change to anything else needs only a repaint.

use std::collections::BTreeMap;

use crate::layout::Edge;

/// `P` and `M` are the host's saved positions and per-display settings.
#[derive(PartialEq)]
pub struct PlacementInputs<'a, P, M> {
    pub edges: &'a BTreeMap<String, Edge>,
    pub edge_default: Edge,
    pub positions: &'a P,
    pub monitors: &'a M,
    pub folds: bool,
    pub visible: bool,
    pub size: &'a str,
    pub shows_readings: bool,
    pub hidden_providers: &'a [String],
    pub shows_all_accounts: bool,
    pub provider_order: &'a [String],
    pub custom_scale_on: bool,
    pub custom_scale_milli: u16,
    pub accent: &'a str,
    pub watch_limit_milli: u16,
    pub critical_limit_milli: u16,
    pub language: &'a str,
}
