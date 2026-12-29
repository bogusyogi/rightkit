//! Change-feed progress watch: when a partial pull may run again.

use super::*;

/// What the host remembers across passes about the remote feed, in memory only (nothing survives
/// a restart; each process is bounded by the same rule from zero).
#[derive(Default)]
pub(super) struct FeedWatch {
    /// Digests of the cursors recent cut passes ended on, oldest first, at most
    /// `FEED_RECENT_CURSORS`.
    pub(super) recent: VecDeque<u64>,
    /// Consecutive cut passes without real progress.
    pub(super) cut_streak: u32,
    /// Consecutive halted passes; drives the backoff. Reset only by real progress or a pass that
    /// reached the end of the feed.
    pub(super) halt_streak: u32,
    /// Consecutive passes that left work over and were rescheduled immediately; counted whatever
    /// cursors or records they had. At `FEED_MAX_IMMEDIATE_PARTIAL_PASSES` the limit is taken
    /// (`note_immediate`) and the count restarts; a pass that leaves nothing over, a halt, or an
    /// explicit user action also restarts it.
    pub(super) immediate_streak: u32,
}

/// What the window and the report say about one Synced pass.
pub(super) struct FeedFacts<'a> {
    pub(super) stalled: bool,
    pub(super) cut: bool,
    pub(super) end_token: Option<&'a [u8]>,
    /// At least one record or tombstone was applied from the feed.
    pub(super) applied: bool,
}

pub(super) enum FeedVerdict {
    Continue,
    /// The feed is not trustworthy as complete: reason tag (`stalled`, `cycle`, `no_progress`).
    Halt(&'static str),
}

pub(super) fn cursor_digest(token: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    token.hash(&mut hasher);
    hasher.finish()
}

impl FeedWatch {
    pub(super) fn judge(&mut self, facts: &FeedFacts<'_>) -> FeedVerdict {
        if facts.stalled {
            self.halt_streak = self.halt_streak.saturating_add(1);
            return FeedVerdict::Halt("stalled");
        }
        if !facts.cut {
            // The pass reached the end of the feed: nothing is left to loop on. The immediate
            // count is kept: uploads or deletions may still be left over (the caller restarts it
            // when nothing is).
            *self = Self {
                immediate_streak: self.immediate_streak,
                ..Self::default()
            };
            return FeedVerdict::Continue;
        }
        let digest = facts.end_token.map(cursor_digest);
        let fresh = match digest {
            Some(digest) if !self.recent.contains(&digest) => Some(digest),
            _ => None,
        };
        // No cursor, or one a recent pass already ended on: the feed went round (A, B, A ...).
        let Some(digest) = fresh else {
            self.halt_streak = self.halt_streak.saturating_add(1);
            return FeedVerdict::Halt("cycle");
        };
        if self.recent.len() >= FEED_RECENT_CURSORS {
            self.recent.pop_front();
        }
        self.recent.push_back(digest);
        if facts.applied {
            self.cut_streak = 0;
            self.halt_streak = 0;
            return FeedVerdict::Continue;
        }
        self.cut_streak = self.cut_streak.saturating_add(1);
        if self.cut_streak >= FEED_MAX_CUT_PASSES_WITHOUT_PROGRESS {
            self.halt_streak = self.halt_streak.saturating_add(1);
            return FeedVerdict::Halt("no_progress");
        }
        FeedVerdict::Continue
    }

    /// A pass that left work over is about to be rescheduled immediately: count it. `true` when
    /// the limit is reached; the count then restarts (the next immediate pass can only run after
    /// the backoff wait the caller imposes), and the caller must not reschedule immediately.
    pub(super) fn note_immediate(&mut self) -> bool {
        self.immediate_streak = self.immediate_streak.saturating_add(1);
        if self.immediate_streak >= FEED_MAX_IMMEDIATE_PARTIAL_PASSES {
            self.immediate_streak = 0;
            true
        } else {
            false
        }
    }

    /// 60, 120, 240, 480, 960, 1,920, then 3,600 seconds (checked arithmetic, clamped).
    pub(super) fn backoff(&self) -> Duration {
        let exponent = self.halt_streak.saturating_sub(1).min(6);
        let factor = 1u64.checked_shl(exponent).unwrap_or(64);
        let secs = FEED_BACKOFF_BASE_SECS
            .checked_mul(factor)
            .unwrap_or(FEED_BACKOFF_MAX_SECS)
            .clamp(FEED_BACKOFF_BASE_SECS, FEED_BACKOFF_MAX_SECS);
        Duration::from_secs(secs)
    }
}
