//! The beat cut: an editor's keep list (one clean take per beat) plus word times gives clips that
//! keep every word whole and drop only the gaps where no word is spoken.
//!
//! A word belongs to the first beat that holds its midpoint; hesitation sounds are left out. A new
//! clip starts when the beat changes or the gap after the previous word exceeds `gap_s`. Each clip
//! runs from its first word's start less `lead_s` to its last word's end plus `tail_s`. Clips come
//! out in source order, whatever order the beats are listed in.

use rightkit_transcript::Transcript;
use rightkit_video_project::keeplist::KeepSpan;
use serde::{Deserialize, Serialize};

use crate::cuts::config::CutConfig;
use crate::cuts::envelope::Envelope;
use crate::cuts::error::CutError;
use crate::cuts::plan::refine_words;
use crate::cuts::text::W;

/// Characters of a clip's words shown beside it.
const TEXT_CHARS: usize = 56;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BeatCutConfig {
    /// The tightness dial, seconds: smaller removes more pauses (more jump cuts).
    pub gap_s: f64,
    /// Kept before a clip's first word, seconds.
    pub lead_s: f64,
    /// Kept after a clip's last word, seconds.
    pub tail_s: f64,
    /// Frame rate of the source the frame numbers are for.
    pub fps: f64,
    /// Words left out wherever they occur, compared lower-case without `.,!?`.
    pub fillers: Vec<String>,
}

impl Default for BeatCutConfig {
    fn default() -> Self {
        Self {
            gap_s: 0.22,
            lead_s: 0.04,
            tail_s: 0.06,
            fps: 24000.0 / 1001.0,
            fillers: ["uh", "um", "umm", "uhh", "hmm", "mm", "err", "eh"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
        }
    }
}

/// One clip of the cut: source seconds, the same span in source frames, where it lands on the
/// record side, and the words it holds.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BeatClip {
    pub start_s: f64,
    pub end_s: f64,
    pub start_frame: i64,
    pub end_frame: i64,
    pub record_frame: i64,
    pub text: String,
}

/// Cuts `transcript` to `beats`. `envelope` (per-10 ms RMS) tightens approximate word ends, as
/// [`plan_cuts`](crate::cuts::plan_cuts) does.
pub fn beat_cut(
    transcript: &Transcript,
    envelope: Option<&[f32]>,
    beats: &[KeepSpan],
    cfg: &BeatCutConfig,
) -> Result<Vec<BeatClip>, CutError> {
    transcript.validate()?;
    let env = envelope.and_then(Envelope::new);
    let words = refine_words(transcript, env.as_ref(), &CutConfig::tight());
    Ok(clips(&words, beats, cfg))
}

fn seconds(ms: i64) -> f64 {
    ms as f64 / 1000.0
}

fn clips(words: &[W], beats: &[KeepSpan], cfg: &BeatCutConfig) -> Vec<BeatClip> {
    let midpoint = |w: &W| (seconds(w.start) + seconds(w.end)) / 2.0;
    let is_filler = |w: &W| {
        let text = w.text.to_lowercase();
        let text = text.trim_matches(['.', ',', '!', '?']);
        cfg.fillers.iter().any(|f| f == text)
    };

    // (start, end, beat) of the clip being built, and the finished (start, end) spans.
    let mut open: Option<(f64, f64, usize)> = None;
    let mut spans: Vec<(f64, f64)> = Vec::new();
    for word in words.iter().filter(|w| !is_filler(w)) {
        let mid = midpoint(word);
        let Some(beat) = beats
            .iter()
            .position(|b| b.start_s <= mid && mid <= b.end_s)
        else {
            continue;
        };
        let (start, end) = (seconds(word.start), seconds(word.end));
        open = Some(match open {
            Some((from, to, of)) if of == beat && start - to <= cfg.gap_s => (from, end, of),
            previous => {
                if let Some((from, to, _)) = previous {
                    spans.push((from - cfg.lead_s, to + cfg.tail_s));
                }
                (start, end, beat)
            }
        });
    }
    if let Some((from, to, _)) = open {
        spans.push((from - cfg.lead_s, to + cfg.tail_s));
    }

    let mut record_frame = 0;
    // The padding must not play the same source twice: a clip starts no earlier than the last one ended.
    let mut previous_end = f64::MIN;
    spans
        .into_iter()
        .map(|(start_s, end_s)| {
            let start_s = start_s.max(previous_end);
            let start_frame = (start_s.max(0.0) * cfg.fps).round_ties_even() as i64;
            let mut end_frame = (end_s * cfg.fps).round_ties_even() as i64;
            let mut end_s = end_s;
            // A word shorter than a frame still gets one, and the next clip starts after it.
            if end_frame <= start_frame {
                end_frame = start_frame + 1;
                end_s = end_frame as f64 / cfg.fps;
            }
            previous_end = end_s;
            let text = words
                .iter()
                .filter(|w| start_s <= midpoint(w) && midpoint(w) <= end_s)
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(TEXT_CHARS)
                .collect();
            let clip = BeatClip {
                start_s,
                end_s,
                start_frame,
                end_frame,
                record_frame,
                text,
            };
            record_frame += end_frame - start_frame;
            clip
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, start: i64, end: i64) -> W {
        W {
            start,
            end,
            text: text.into(),
            norm: String::new(),
        }
    }

    fn beat(start_s: f64, end_s: f64) -> KeepSpan {
        KeepSpan {
            start_s,
            end_s,
            label: String::new(),
        }
    }

    #[test]
    fn a_pause_over_the_gap_or_a_new_beat_starts_a_clip() {
        let words = [
            w("This", 1000, 1200),
            w("is", 1300, 1400),
            // 300 ms after "is": over the 220 ms gap.
            w("tight.", 1700, 2000),
            // No pause, but the next beat.
            w("Next", 2050, 2300),
            w("outside", 9000, 9300),
        ];
        let cut = clips(
            &words,
            &[beat(0.9, 2.0), beat(2.0, 3.0)],
            &BeatCutConfig::default(),
        );
        let text: Vec<&str> = cut.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(text, ["This is", "tight.", "Next"]);
        assert!((cut[0].start_s - 0.96).abs() < 1e-9);
        assert!((cut[0].end_s - 1.46).abs() < 1e-9);
        // "tight." ends at 2.00 and "Next" starts at 2.05: the two paddings would overlap.
        assert!((cut[2].start_s - cut[1].end_s).abs() < 1e-9);
    }

    #[test]
    fn fillers_are_left_out_and_frames_count_at_23_976() {
        let words = [w("Um,", 0, 200), w("Go", 500, 1000), w("uh", 1050, 1150)];
        let cut = clips(&words, &[beat(0.0, 2.0)], &BeatCutConfig::default());
        assert_eq!(cut.len(), 1);
        // 0.46 s and 1.06 s at 24000/1001.
        assert_eq!((cut[0].start_frame, cut[0].end_frame), (11, 25));
        assert_eq!(cut[0].record_frame, 0);
    }

    #[test]
    fn a_word_shorter_than_a_frame_still_gets_one() {
        let words = [w("tight.", 1700, 2000), w("a", 2000, 2001)];
        let cut = clips(
            &words,
            &[beat(0.9, 2.0), beat(2.0, 3.0)],
            &BeatCutConfig::default(),
        );
        assert_eq!(cut.len(), 2);
        assert_eq!(cut[1].end_frame - cut[1].start_frame, 1);
    }

    #[test]
    fn a_clip_never_starts_before_frame_zero_and_record_frames_accumulate() {
        let words = [w("Hi", 0, 500), w("there", 2000, 2500)];
        let cfg = BeatCutConfig {
            fps: 30.0,
            ..BeatCutConfig::default()
        };
        let cut = clips(&words, &[beat(0.0, 3.0)], &cfg);
        assert_eq!(cut[0].start_frame, 0);
        assert_eq!(cut[1].record_frame, cut[0].end_frame - cut[0].start_frame);
    }
}
