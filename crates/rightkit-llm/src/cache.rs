//! Prompt-cache discipline. Ported from CodeRight `providers::prompt_cache`
//! (breakpoint planner + cache-token ledger).
//!
//! Rules enforced for Anthropic `cache_control`:
//! 1. At most [`MAX_BREAKPOINTS`] markers per request.
//! 2. The stable prefix order is tools, then system, then messages; markers go on
//!    the LAST block of each stable section so prefix lookups hit.
//! 3. Remaining slots go to the last large stable message blocks; volatile
//!    blocks and blocks under [`MIN_BREAKPOINT_TOKENS`] are never marked.
//! 4. Request JSON is built deterministically so identical prefixes serialize
//!    byte-identically across turns.

use crate::types::Usage;

pub const MAX_BREAKPOINTS: usize = 4;
pub const MIN_BREAKPOINT_TOKENS: u32 = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheableBlock {
    pub id: String,
    pub approx_tokens: u32,
    pub volatile: bool,
}

/// Rough token estimate (~4 bytes/token); only used to rank breakpoint candidates.
pub fn estimate_tokens(text: &str) -> u32 {
    (text.len() as u32).div_ceil(4)
}

/// Indices of blocks that get a breakpoint, ascending: the most recent stable,
/// sufficiently large blocks, up to `max`.
pub fn plan_breakpoints(blocks: &[CacheableBlock], max: usize) -> Vec<usize> {
    let cap = max.min(MAX_BREAKPOINTS);
    let mut chosen: Vec<usize> = Vec::new();
    for (i, b) in blocks.iter().enumerate().rev() {
        if chosen.len() >= cap {
            break;
        }
        if b.volatile || b.approx_tokens < MIN_BREAKPOINT_TOKENS {
            continue;
        }
        chosen.push(i);
    }
    chosen.sort_unstable();
    chosen
}

/// Session-scoped planner: keeps anchors stable while history only appends and
/// replans when topology changes, so warm cache entries are not invalidated by
/// moving a marker needlessly.
#[derive(Debug, Clone, Default)]
pub struct CacheBreakpointPlanner {
    max: usize,
    ids: Vec<String>,
    plan: Vec<usize>,
}

impl CacheBreakpointPlanner {
    pub fn new(max: usize) -> Self {
        Self {
            max,
            ..Self::default()
        }
    }

    pub fn plan_for(&mut self, blocks: &[CacheableBlock]) -> &[usize] {
        let cap = self.max.min(MAX_BREAKPOINTS);
        let topology_changed = self.ids.len() > blocks.len()
            || self.ids.iter().zip(blocks).any(|(k, c)| k != &c.id)
            || (self.ids.is_empty() && !blocks.is_empty());
        if topology_changed {
            self.plan = plan_breakpoints(blocks, self.max);
        } else {
            let mut kept: Vec<usize> = self
                .plan
                .iter()
                .copied()
                .filter(|&i| {
                    blocks
                        .get(i)
                        .is_some_and(|b| !b.volatile && b.approx_tokens >= MIN_BREAKPOINT_TOKENS)
                })
                .take(cap)
                .collect();
            if kept.len() < cap {
                for (i, b) in blocks.iter().enumerate().rev() {
                    if kept.len() >= cap {
                        break;
                    }
                    if b.volatile || b.approx_tokens < MIN_BREAKPOINT_TOKENS || kept.contains(&i) {
                        continue;
                    }
                    kept.push(i);
                }
                kept.sort_unstable();
            }
            self.plan = kept;
        }
        self.ids = blocks.iter().map(|b| b.id.clone()).collect();
        &self.plan
    }
}

/// Session cache accounting.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CacheLedger {
    pub write_tokens: u64,
    pub read_tokens: u64,
    pub input_tokens: u64,
}

impl CacheLedger {
    pub fn record(&mut self, usage: &Usage) {
        self.write_tokens += usage.cache_write_tokens;
        self.read_tokens += usage.cache_read_tokens;
        self.input_tokens += usage.input_tokens;
    }
    /// Fraction of prompt tokens served from cache (0 when nothing was sent).
    pub fn hit_ratio(&self) -> f64 {
        let total = self.read_tokens + self.write_tokens + self.input_tokens;
        if total == 0 {
            0.0
        } else {
            self.read_tokens as f64 / total as f64
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(id: &str, approx_tokens: u32, volatile: bool) -> CacheableBlock {
        CacheableBlock {
            id: id.into(),
            approx_tokens,
            volatile,
        }
    }

    #[test]
    fn initially_empty_plan_fills_when_eligible_block_is_appended_or_grows() {
        let mut planner = CacheBreakpointPlanner::new(2);
        let initial = vec![block("b0", 128, false)];
        assert_eq!(planner.plan_for(&initial), &[] as &[usize]);

        // Growing the short block above MIN_BREAKPOINT_TOKENS fills an available slot.
        let grown = vec![block("b0", MIN_BREAKPOINT_TOKENS, false)];
        assert_eq!(planner.plan_for(&grown), &[0]);

        // Starting from an empty plan again, appending a new eligible block selects it.
        let mut planner2 = CacheBreakpointPlanner::new(2);
        assert_eq!(planner2.plan_for(&initial), &[] as &[usize]);
        let appended = vec![block("b0", 128, false), block("b1", 600, false)];
        assert_eq!(planner2.plan_for(&appended), &[1]);
    }

    #[test]
    fn partly_full_plan_preserves_existing_anchors_and_fills_remaining_slots() {
        let mut planner = CacheBreakpointPlanner::new(2);
        let turn1 = vec![block("b0", 600, false), block("b1", 100, false)];
        assert_eq!(planner.plan_for(&turn1), &[0]);

        // Appending an eligible block keeps anchor 0 and fills the second slot with index 2.
        let turn2 = vec![
            block("b0", 600, false),
            block("b1", 100, false),
            block("b2", 700, false),
        ];
        assert_eq!(planner.plan_for(&turn2), &[0, 2]);

        // Once at cap, appending more eligible blocks keeps the warm anchors [0, 2] stable.
        let turn3 = vec![
            block("b0", 600, false),
            block("b1", 100, false),
            block("b2", 700, false),
            block("b3", 800, false),
        ];
        assert_eq!(planner.plan_for(&turn3), &[0, 2]);
    }
}
