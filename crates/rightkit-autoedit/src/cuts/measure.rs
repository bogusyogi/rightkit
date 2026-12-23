//! Measures an [`EditingStyle`] from a finished reference edit (#93).
//!
//! Inputs are the transcript of one source and the kept source ranges (ms) of
//! the reference edit. A word is kept when it lies wholly inside a kept range.
//! Measured values carry [`Provenance::Measured`] with the transcript's source
//! BLAKE3 hash. Values this measurement cannot observe (release and attack pads,
//! min cut, filler isolation) keep their authored preset value.
//!
//! Percentiles use nearest rank over the sorted samples; the median is the
//! nearest-rank 50th percentile.

use rightkit_transcript::Transcript;
use serde::Serialize;

use crate::cuts::config::{CutConfig, Preset};
use crate::cuts::style::{EditingStyle, FillerPolicy, GapMs, Pace, Provenance, StyleValue};
use crate::cuts::text::{ends_sentence, find_fillers, normalize, W};

pub const METHOD_MAX_PAUSE: &str = "reference-kept-pause-p90-v1";
pub const METHOD_SENTENCE_PAUSE: &str = "reference-kept-sentence-pause-p90-v1";
pub const METHOD_LEAD_IN: &str = "reference-kept-lead-in-median-v1";
pub const METHOD_TAIL_OUT: &str = "reference-kept-tail-out-median-v1";
pub const METHOD_FILLERS: &str = "reference-kept-filler-policy-v1";
pub const METHOD_PACE: &str = "reference-kept-words-per-minute-v1";

/// Why a reference edit cannot be measured.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MeasureError {
    #[error("the reference edit keeps no ranges")]
    NoKeptRanges,
    #[error("the reference edit keeps no transcript words")]
    NoKeptWords,
    #[error("invalid transcript: {0}")]
    InvalidTranscript(String),
}

/// The raw distributions behind a measured style. Fields are `None` where the
/// reference edit gave no samples.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Measurement {
    pub source_hash: String,
    pub kept_words: usize,
    pub kept_ranges: usize,
    pub kept_duration_ms: i64,
    /// Pauses between consecutive kept words that sit inside one kept range.
    pub kept_gap_count: usize,
    pub median_gap_ms: Option<i64>,
    pub p90_gap_ms: Option<i64>,
    /// Kept pauses that follow a sentence-final word.
    pub sentence_gap_count: usize,
    pub p90_sentence_gap_ms: Option<i64>,
    pub median_lead_in_ms: Option<i64>,
    pub median_lead_out_ms: Option<i64>,
    /// Filler words in the whole transcript, kept or cut.
    pub filler_hits_total: usize,
    /// Filler words kept in the reference edit.
    pub filler_hits_kept: usize,
    pub filler_rate_per_100_kept_words: f64,
    pub wpm: Option<u32>,
}

/// Nearest-rank percentile of `sorted` (ascending). `None` when empty.
fn nearest_rank(sorted: &[i64], pct: f64) -> Option<i64> {
    if sorted.is_empty() {
        return None;
    }
    let n = sorted.len();
    let rank = ((pct * n as f64).ceil() as usize).clamp(1, n);
    Some(sorted[rank - 1])
}

fn sorted(mut v: Vec<i64>) -> Vec<i64> {
    v.sort_unstable();
    v
}

pub(crate) fn measure(
    transcript: &Transcript,
    kept_ms: &[(i64, i64)],
    base: Preset,
) -> Result<(EditingStyle, Measurement), MeasureError> {
    transcript
        .validate()
        .map_err(|e| MeasureError::InvalidTranscript(e.to_string()))?;

    let mut ranges: Vec<(i64, i64)> = kept_ms.iter().copied().filter(|(s, e)| e > s).collect();
    ranges.sort_unstable();
    if ranges.is_empty() {
        return Err(MeasureError::NoKeptRanges);
    }

    let cfg = CutConfig::for_preset(base);
    let words = &transcript.words;

    // Range index for each word wholly inside a kept range; `None` means cut.
    let owner: Vec<Option<usize>> = words
        .iter()
        .map(|w| {
            ranges
                .iter()
                .position(|&(s, e)| (w.start_ms as i64) >= s && (w.end_ms as i64) <= e)
        })
        .collect();
    let kept_words = owner.iter().filter(|o| o.is_some()).count();
    if kept_words == 0 {
        return Err(MeasureError::NoKeptWords);
    }

    // Pauses between consecutive kept words inside the same kept range.
    let mut gaps = Vec::new();
    let mut sentence_gaps = Vec::new();
    for i in 0..words.len().saturating_sub(1) {
        if let (Some(a), Some(b)) = (owner[i], owner[i + 1]) {
            if a == b {
                let gap = ((words[i + 1].start_ms as i64) - (words[i].end_ms as i64)).max(0);
                gaps.push(gap);
                if ends_sentence(&words[i].text) {
                    sentence_gaps.push(gap);
                }
            }
        }
    }

    // Lead-in and lead-out: silence between each kept range edge and the first
    // or last kept word inside it.
    let mut bounds: Vec<Option<(i64, i64)>> = vec![None; ranges.len()];
    for (w, o) in words.iter().zip(&owner) {
        if let Some(r) = *o {
            bounds[r] = Some(match bounds[r] {
                None => ((w.start_ms as i64), (w.end_ms as i64)),
                Some((s, e)) => (s.min(w.start_ms as i64), e.max(w.end_ms as i64)),
            });
        }
    }
    let mut lead_in = Vec::new();
    let mut lead_out = Vec::new();
    for (r, b) in bounds.iter().enumerate() {
        if let Some((first, last)) = *b {
            lead_in.push((first - ranges[r].0).max(0));
            lead_out.push((ranges[r].1 - last).max(0));
        }
    }

    // Fillers, counted against the cut mask of the reference edit.
    let norm_words: Vec<W> = words
        .iter()
        .map(|w| W {
            start: (w.start_ms as i64),
            end: (w.end_ms as i64),
            text: w.text.clone(),
            norm: normalize(&w.text),
        })
        .collect();
    let none_removed = vec![false; words.len()];
    let cut_mask: Vec<bool> = owner.iter().map(|o| o.is_none()).collect();
    let filler_total = find_fillers(&norm_words, &none_removed, &cfg).len();
    let filler_kept = find_fillers(&norm_words, &cut_mask, &cfg).len();

    let kept_duration_ms: i64 = ranges.iter().map(|(s, e)| e - s).sum();
    let wpm = if kept_duration_ms > 0 {
        let num = kept_words as i64 * 60_000;
        Some(((num + kept_duration_ms / 2) / kept_duration_ms) as u32)
    } else {
        None
    };

    let gaps_sorted = sorted(gaps.clone());
    let sentence_sorted = sorted(sentence_gaps.clone());
    let lead_in_sorted = sorted(lead_in.clone());
    let lead_out_sorted = sorted(lead_out.clone());

    let measurement = Measurement {
        source_hash: transcript.source_blake3.clone(),
        kept_words,
        kept_ranges: ranges.len(),
        kept_duration_ms,
        kept_gap_count: gaps.len(),
        median_gap_ms: nearest_rank(&gaps_sorted, 0.5),
        p90_gap_ms: nearest_rank(&gaps_sorted, 0.9),
        sentence_gap_count: sentence_gaps.len(),
        p90_sentence_gap_ms: nearest_rank(&sentence_sorted, 0.9),
        median_lead_in_ms: nearest_rank(&lead_in_sorted, 0.5),
        median_lead_out_ms: nearest_rank(&lead_out_sorted, 0.5),
        filler_hits_total: filler_total,
        filler_hits_kept: filler_kept,
        filler_rate_per_100_kept_words: filler_kept as f64 * 100.0 / kept_words as f64,
        wpm,
    };

    let mut style = EditingStyle::from_config(&cfg);
    let measured = |method: &str| Provenance::Measured {
        method: method.to_string(),
        source_hash: transcript.source_blake3.clone(),
    };
    if let Some(v) = measurement.p90_gap_ms {
        style.max_pause = StyleValue {
            value: GapMs(v),
            provenance: measured(METHOD_MAX_PAUSE),
        };
    }
    if let Some(v) = measurement.p90_sentence_gap_ms {
        style.sentence_pause = StyleValue {
            value: GapMs(v),
            provenance: measured(METHOD_SENTENCE_PAUSE),
        };
    }
    if let Some(v) = measurement.median_lead_in_ms {
        style.lead_in = StyleValue {
            value: GapMs(v),
            provenance: measured(METHOD_LEAD_IN),
        };
    }
    if let Some(v) = measurement.median_lead_out_ms {
        style.tail_out = StyleValue {
            value: GapMs(v),
            provenance: measured(METHOD_TAIL_OUT),
        };
    }
    if filler_total > 0 {
        style.fillers = StyleValue {
            value: if filler_kept > 0 {
                FillerPolicy::Keep
            } else {
                FillerPolicy::Remove
            },
            provenance: measured(METHOD_FILLERS),
        };
    }
    if let Some(v) = wpm {
        style.pace = Some(StyleValue {
            value: Pace(v),
            provenance: measured(METHOD_PACE),
        });
    }
    Ok((style, measurement))
}

#[cfg(test)]
mod tests {
    use crate::cuts::{EditingStyle, FillerPolicy, GapMs, Pace, Preset, Provenance};
    use rightkit_transcript::{
        EndSource, ModelRef, Span, Transcript, Word, LEGACY_SCHEMA as SCHEMA,
    };

    const SOURCE_BLAKE3: &str = "7a1c0f3b9e2d4a60c5b8f1e7d3a9c2b40f6e8d1a2c3b4e5f6a7b8c9d0e1f2a3b";

    fn word(text: &str, start_ms: u64, end_ms: u64) -> Word {
        Word {
            text: text.into(),
            start_ms,
            end_ms,
            confidence: None,
            end_source: EndSource::Model,
        }
    }

    /// Synthetic talk. Kept words and gaps between them (ms):
    ///   "Hello"[100-400] gap 100 "there."[500-900] gap 200 "um"[1100-1300]
    ///   gap 300 "this"[1600-1800] gap 400 "is"[2200-2300] gap 500 "great."[2800-3200]
    /// Then "uh"[3500-3700] is outside the kept range and is cut.
    fn synthetic() -> Transcript {
        Transcript {
            schema: SCHEMA.into(),
            source_blake3: SOURCE_BLAKE3.into(),
            language: "en".into(),
            duration_ms: 10_000,
            words: vec![
                word("Hello", 100, 400),
                word("there.", 500, 900),
                word("um", 1100, 1300),
                word("this", 1600, 1800),
                word("is", 2200, 2300),
                word("great.", 2800, 3200),
                word("uh", 3500, 3700),
            ],
            vad: vec![Span {
                start_ms: 0,
                end_ms: 5_000,
            }],
            model: ModelRef {
                id: "m".into(),
                revision: "r".into(),
                backend: "coreml".into(),
            },
        }
    }

    /// One kept range from 50 ms to 3400 ms: lead-in 50 ms, lead-out 200 ms.
    const KEPT: [(i64, i64); 1] = [(50, 3400)];

    fn measured_method(prov: &Provenance) -> (&str, &str) {
        match prov {
            Provenance::Measured {
                method,
                source_hash,
            } => (method.as_str(), source_hash.as_str()),
            other => panic!("expected measured provenance, got {other:?}"),
        }
    }

    #[test]
    fn known_gaps_measure_to_expected_values() {
        let (style, m) = EditingStyle::measure(&synthetic(), &KEPT, Preset::Natural).unwrap();

        // Five kept pauses: 100, 200, 300, 400, 500 ms.
        assert_eq!(m.kept_gap_count, 5);
        assert_eq!(m.median_gap_ms, Some(300));
        assert_eq!(m.p90_gap_ms, Some(500));
        assert_eq!(style.max_pause.value, GapMs(500));

        // Only "there." ends a sentence inside the kept range; its pause is 200 ms.
        assert_eq!(m.sentence_gap_count, 1);
        assert_eq!(style.sentence_pause.value, GapMs(200));

        // Lead-in 100 - 50 = 50 ms; lead-out 3400 - 3200 = 200 ms.
        assert_eq!(m.median_lead_in_ms, Some(50));
        assert_eq!(m.median_lead_out_ms, Some(200));
        assert_eq!(style.lead_in.value, GapMs(50));
        assert_eq!(style.tail_out.value, GapMs(200));

        // Six kept words over 3350 ms: 6 * 60000 / 3350 = 107.46, rounds to 107.
        assert_eq!(m.kept_words, 6);
        assert_eq!(m.kept_duration_ms, 3350);
        assert_eq!(m.wpm, Some(107));
        assert_eq!(style.pace.as_ref().unwrap().value, Pace(107));
    }

    #[test]
    fn filler_rate_and_policy_follow_the_reference_edit() {
        let (style, m) = EditingStyle::measure(&synthetic(), &KEPT, Preset::Natural).unwrap();

        // "um" is kept, "uh" is cut: one kept filler in six kept words.
        assert_eq!(m.filler_hits_total, 2);
        assert_eq!(m.filler_hits_kept, 1);
        let rate = m.filler_rate_per_100_kept_words;
        assert!((rate - 100.0 / 6.0).abs() < 1e-9, "rate was {rate}");
        assert_eq!(style.fillers.value, FillerPolicy::Keep);
    }

    #[test]
    fn provenance_carries_the_source_blake3_and_a_method_per_value() {
        let transcript = synthetic();
        let (style, _) = EditingStyle::measure(&transcript, &KEPT, Preset::Natural).unwrap();

        let (method, hash) = measured_method(&style.max_pause.provenance);
        assert_eq!(method, "reference-kept-pause-p90-v1");
        assert_eq!(hash, transcript.source_blake3);
        assert_eq!(hash, SOURCE_BLAKE3);

        for prov in [
            &style.sentence_pause.provenance,
            &style.lead_in.provenance,
            &style.tail_out.provenance,
            &style.fillers.provenance,
            &style.pace.as_ref().unwrap().provenance,
        ] {
            let (_, hash) = measured_method(prov);
            assert_eq!(hash, SOURCE_BLAKE3);
        }
    }

    #[test]
    fn unobservable_values_keep_their_authored_preset_provenance() {
        let (style, _) = EditingStyle::measure(&synthetic(), &KEPT, Preset::Natural).unwrap();
        for prov in [
            &style.release_pad.provenance,
            &style.attack_pad.provenance,
            &style.min_cut.provenance,
            &style.filler_isolation.provenance,
        ] {
            assert!(
                matches!(prov, Provenance::Authored { .. }),
                "expected authored, got {prov:?}"
            );
        }
    }

    #[test]
    fn measured_style_round_trips_with_provenance() {
        let (style, _) = EditingStyle::measure(&synthetic(), &KEPT, Preset::Natural).unwrap();
        let json = serde_json::to_string(&style).unwrap();
        assert!(json.contains("\"kind\":\"measured\""));
        assert!(json.contains(SOURCE_BLAKE3));
        let back: EditingStyle = serde_json::from_str(&json).unwrap();
        assert_eq!(back, style);
    }

    #[test]
    fn a_single_kept_pause_is_both_median_and_p90() {
        // Only the first two words are kept: one pause (100 ms). The sentence-final
        // word "there." ends the kept range, so it contributes no sentence pause.
        let (style, m) =
            EditingStyle::measure(&synthetic(), &[(50, 950)], Preset::Natural).unwrap();
        assert_eq!(m.kept_gap_count, 1);
        assert_eq!(m.median_gap_ms, Some(100));
        assert_eq!(style.max_pause.value, GapMs(100));
    }

    #[test]
    fn empty_reference_edit_is_an_error() {
        let err = EditingStyle::measure(&synthetic(), &[], Preset::Natural).unwrap_err();
        assert_eq!(err.to_string(), "the reference edit keeps no ranges");

        let err =
            EditingStyle::measure(&synthetic(), &[(9_000, 9_500)], Preset::Natural).unwrap_err();
        assert_eq!(
            err.to_string(),
            "the reference edit keeps no transcript words"
        );
    }
}
