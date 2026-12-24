//! The captions of a timeline as one track: stable ids, stored corrections and the burn-in cut.

use std::collections::{BTreeMap, BTreeSet};

use rightkit_timeline::model::CaptionCorrection;
use rightkit_timeline::Fps;

use crate::segment::normalize_words;
use crate::{build_cues, cue_ids, disambiguate_ids, CaptionConfig, Cue, TimedWord};

/// Burn-in input: cues and the normalized word list their word indices point into.
#[derive(Debug, Clone, Default)]
pub struct CaptionTrack {
    pub cues: Vec<Cue>,
    pub words: Vec<TimedWord>,
}

/// Every cue of a timeline. `ids` is aligned with `cues` (empty for a cue whose words carry no
/// source span); repeats of one source span get `-2`, `-3`, ...
#[derive(Debug, Clone, Default)]
pub struct CaptionTrackFull {
    pub cues: Vec<Cue>,
    pub words: Vec<TimedWord>,
    pub ids: Vec<String>,
}

/// Corrections matched against the cues of one track.
#[derive(Debug, Clone)]
pub struct Resolved {
    /// Corrections keyed by the stable id of the cue they apply to.
    pub corrections: BTreeMap<String, CaptionCorrection>,
    /// Keys that match no caption on this track. Reported, never dropped.
    pub stale: Vec<String>,
}

/// Collects the cues of clip occurrences fed in output order. Cues are built per occurrence, so a
/// cue never spans a clip boundary.
pub struct TrackBuilder {
    config: CaptionConfig,
    words: Vec<TimedWord>,
    tagged: Vec<(Option<String>, Cue)>,
}

impl TrackBuilder {
    pub fn new(config: CaptionConfig) -> Self {
        TrackBuilder {
            config,
            words: Vec::new(),
            tagged: Vec::new(),
        }
    }

    /// `words` of one clip occurrence, already mapped into output time.
    pub fn push_occurrence(&mut self, words: &[TimedWord], language: &str, source: &str) {
        let mut cues = build_cues(words, &self.config);
        let ids = cue_ids(words, &cues, language, source);
        let base = self.words.len();
        // `build_cues` indexes the normalized list, and normalizing is idempotent.
        self.words.extend(normalize_words(words));
        for cue in &mut cues {
            cue.first_word += base;
            cue.last_word += base;
        }
        self.tagged.extend(ids.into_iter().zip(cues));
    }

    pub fn finish(mut self) -> CaptionTrackFull {
        self.tagged.sort_by_key(|(_, cue)| cue.start_ms);
        let mut keys: Vec<String> = self
            .tagged
            .iter()
            .filter_map(|(id, _)| id.clone())
            .collect();
        disambiguate_ids(&mut keys);
        let mut keys = keys.into_iter();
        let mut track = CaptionTrackFull {
            cues: Vec::with_capacity(self.tagged.len()),
            words: self.words,
            ids: Vec::with_capacity(self.tagged.len()),
        };
        for (id, cue) in self.tagged {
            track.ids.push(match id {
                Some(_) => keys.next().unwrap_or_default(),
                None => String::new(),
            });
            track.cues.push(cue);
        }
        track
    }
}

/// Matches stored correction keys to the track's cue `ids`.
pub fn resolve_corrections(
    corrections: &BTreeMap<String, CaptionCorrection>,
    ids: &[String],
) -> Resolved {
    let mut out = Resolved {
        corrections: BTreeMap::new(),
        stale: Vec::new(),
    };
    for (key, correction) in corrections {
        if !key.is_empty() && ids.contains(key) {
            out.corrections.insert(key.clone(), correction.clone());
        } else {
            out.stale.push(key.clone());
        }
    }
    out
}

impl CaptionTrackFull {
    /// The burn-in track: corrected cues and their words leave (their text is drawn as a
    /// positioned overlay), and the remaining word indices move onto the shorter word list.
    pub fn without_corrected(self, resolved: &Resolved) -> CaptionTrack {
        let mut omitted: BTreeSet<usize> = BTreeSet::new();
        for (cue, id) in self.cues.iter().zip(&self.ids) {
            if resolved.corrections.contains_key(id) {
                omitted.extend(cue.first_word..=cue.last_word);
            }
        }
        let mut next = 0usize;
        let remap: Vec<Option<usize>> = (0..self.words.len())
            .map(|i| {
                (!omitted.contains(&i)).then(|| {
                    next += 1;
                    next - 1
                })
            })
            .collect();
        let mut cues = Vec::new();
        for (cue, id) in self.cues.into_iter().zip(&self.ids) {
            if resolved.corrections.contains_key(id) {
                continue;
            }
            let first = remap.get(cue.first_word).copied().flatten();
            let last = remap.get(cue.last_word).copied().flatten();
            if let (Some(first_word), Some(last_word)) = (first, last) {
                cues.push(Cue {
                    first_word,
                    last_word,
                    ..cue
                });
            }
        }
        let words = self
            .words
            .into_iter()
            .enumerate()
            .filter_map(|(i, word)| (!omitted.contains(&i)).then_some(word))
            .collect();
        CaptionTrack { cues, words }
    }

    /// Writes each correction's text and timing into its cue. Timing uses the render's frame
    /// convention: correction frames follow the opening card of `head_frames`.
    pub fn apply_corrections(&mut self, resolved: &Resolved, fps: Fps, head_frames: i64) {
        let ms = |frame: i64| fps.frame_to_ticks(frame).to_units(1000).max(0) as u64;
        for (cue, id) in self.cues.iter_mut().zip(&self.ids) {
            if let Some(c) = resolved.corrections.get(id) {
                cue.lines = vec![c.text.clone()];
                cue.start_ms = ms(c.start_frame + head_frames);
                cue.end_ms = ms(c.start_frame + c.frames + head_frames);
            }
        }
    }
}
