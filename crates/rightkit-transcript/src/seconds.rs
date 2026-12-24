//! Word timing in float seconds, for imports whose engine reports seconds and may overlap words.
//!
//! The millisecond contract in [`crate::contract`] is strict: sorted, no overlaps, integer times.
//! Some transcript engines report float seconds, and a word can start before the previous one
//! ends. [`check_seconds_timing`] is the check for that shape. It applies the rule that the
//! creator-acquisition import has always used: at least one word, every word has a start and an
//! end, starts never move backwards, each word ends at or after it starts, each word has text,
//! and nothing ends past the media duration (plus [`SECONDS_EPSILON`]).
//!
//! It does not replace [`crate::Transcript::validate`], and it does not convert units.

/// Tolerance on float-second comparisons, in seconds.
pub const SECONDS_EPSILON: f64 = 1e-6;

/// One word as an engine reports it in seconds. A field is `None` when the export omitted it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SecondsWord {
    /// Start, in seconds on the media timeline.
    pub start_s: Option<f64>,
    /// End, in seconds on the media timeline.
    pub end_s: Option<f64>,
    /// Whether the word carries a text field.
    pub has_text: bool,
}

/// Why a seconds-timed word list is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecondsTimingError {
    /// The list is empty.
    NoWords,
    /// The word at `index` has no start or no end.
    MissingTiming { index: usize },
    /// The word at `index` has no text, starts before an earlier start, ends before it starts,
    /// starts before zero, or ends after the media duration.
    Unordered { index: usize },
}

impl SecondsTimingError {
    /// The stable reason text for this refusal. It does not name the word.
    pub fn reason(self) -> &'static str {
        match self {
            Self::NoWords => "no words",
            Self::MissingTiming { .. } => "a word lacks start or end",
            Self::Unordered { .. } => "words are unordered or outside the media duration",
        }
    }
}

/// Checks a seconds-timed word list against a media duration in seconds.
///
/// Overlapping words are allowed. Only starts must be non-decreasing.
pub fn check_seconds_timing(
    words: &[SecondsWord],
    duration_s: f64,
) -> Result<(), SecondsTimingError> {
    if words.is_empty() {
        return Err(SecondsTimingError::NoWords);
    }
    let mut last_start = 0.0_f64;
    for (index, word) in words.iter().enumerate() {
        let (Some(start), Some(end)) = (word.start_s, word.end_s) else {
            return Err(SecondsTimingError::MissingTiming { index });
        };
        if !word.has_text
            || start < 0.0
            || end < start
            || start + SECONDS_EPSILON < last_start
            || end > duration_s + SECONDS_EPSILON
        {
            return Err(SecondsTimingError::Unordered { index });
        }
        last_start = start;
    }
    Ok(())
}
