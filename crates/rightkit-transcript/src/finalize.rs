//! A recogniser's word timings as contract words: an honest `end_source`, inferred ends refined
//! with voice activity, and the sorted, non-overlapping shape cut planning relies on.
//!
//! * A backend that reports real durations keeps its ends: [`EndSource::Model`], unless the end
//!   runs clearly past the detected speech.
//! * A backend that discards durations gets ends inferred from the next word's start:
//!   [`EndSource::NextTokenStart`]. Such an end stretches across the pause that follows, so when
//!   the speech span holding the word's onset closes before it, the end becomes that span's end
//!   and the word is marked [`EndSource::Vad`]. Where no span covers the onset the inferred end
//!   stays: voice activity is evidence, never a guess.
//! * Words are trimmed, non-empty, sorted, non-overlapping, `start < end`, within the duration.

use crate::{EndSource, Span, TimedWord, Word};

/// A word is never clipped by voice activity to shorter than this.
pub const MIN_VAD_WORD_MS: u64 = 40;
/// How far a model-reported word end may run past detected speech before the speech end replaces
/// it (covers soft word tails the detector misses).
pub const MODEL_END_SLACK_MS: u64 = 150;
/// How soon after a word's start a speech span may begin and still be taken as the span holding
/// that word's onset (detector onset lags a consonant by a frame or two).
pub const ONSET_LAG_MS: u64 = 64;

/// Contract words from `raw` (in speech order, source milliseconds). `inferred_ends` says the
/// backend's ends are the next word's start rather than its own.
pub fn finalize_words(
    raw: &[TimedWord],
    inferred_ends: bool,
    vad: &[Span],
    duration_ms: u64,
) -> Vec<Word> {
    let base = if inferred_ends {
        EndSource::NextTokenStart
    } else {
        EndSource::Model
    };
    let mut out: Vec<Word> = Vec::with_capacity(raw.len());
    for w in raw {
        let text = w.text.trim();
        let start = w.start_ms;
        if text.is_empty() || start >= duration_ms {
            continue;
        }
        let mut end = w.end_ms.max(start).min(duration_ms);
        let mut end_source = base;

        // Inferred ends always defer to detected speech. A model's own end is
        // trusted unless it runs clearly past the speech: a sentence-final word
        // can absorb the pause after it, which would hide that pause from cuts.
        if let Some(span_end) = vad_end_for(start, end, vad) {
            let overrun = if inferred_ends {
                span_end < end
            } else {
                span_end + MODEL_END_SLACK_MS < end
            };
            if overrun {
                end = span_end.max(start + MIN_VAD_WORD_MS).min(end);
                end_source = EndSource::Vad;
            }
        }

        // Keep the contract: sorted, non-overlapping, non-empty.
        let mut start = start;
        if let Some(prev) = out.last_mut() {
            if prev.end_ms > start {
                // The previous word overran this word's onset: shorten it,
                // unless that would empty it, in which case push this start.
                if prev.start_ms < start {
                    prev.end_ms = start;
                } else {
                    start = prev.end_ms;
                }
            }
        }
        if start >= duration_ms {
            continue;
        }
        end = end.max(start + 1).min(duration_ms);
        if end <= start {
            continue;
        }
        out.push(Word {
            text: text.to_string(),
            start_ms: start,
            end_ms: end,
            confidence: None,
            end_source,
        });
    }
    out
}

/// End of the speech span holding the onset at `start_ms`, if one does.
fn vad_end_for(start_ms: u64, end_ms: u64, vad: &[Span]) -> Option<u64> {
    vad.iter()
        .find(|s| {
            s.end_ms > start_ms
                && s.start_ms < end_ms
                && s.start_ms <= start_ms.saturating_add(ONSET_LAG_MS)
        })
        .map(|s| s.end_ms)
}
