//! Per-language caption sets: independently timed cues a person writes or translates.

use serde::{Deserialize, Serialize};

use crate::Cue;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SetCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CaptionSet {
    pub language: String,
    pub cues: Vec<SetCue>,
}

/// A language tag names the set's file, so nothing outside the pattern is accepted.
pub fn validate_language(language: &str) -> Result<(), String> {
    let (base, suffix) = match language.split_once('-') {
        Some((base, suffix)) => (base, Some(suffix)),
        None => (language, None),
    };
    if !(2..=3).contains(&base.len())
        || !base.bytes().all(|b| b.is_ascii_lowercase())
        || suffix.is_some_and(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return Err("language must match [a-z]{2,3}(-[A-Za-z0-9]+)?".into());
    }
    Ok(())
}

impl CaptionSet {
    pub fn validate(&self) -> Result<(), String> {
        validate_language(&self.language)?;
        let mut previous_end = 0;
        for (index, cue) in self.cues.iter().enumerate() {
            if cue.start_ms >= cue.end_ms {
                return Err(format!("cue {index}: start_ms must precede end_ms"));
            }
            if cue.start_ms < previous_end {
                return Err(format!(
                    "cue {index}: cues must be sorted and non-overlapping"
                ));
            }
            if cue.lines.is_empty()
                || cue
                    .lines
                    .iter()
                    .any(|line| line.trim().is_empty() || line.chars().any(char::is_control))
            {
                return Err(format!(
                    "cue {index}: lines must contain nonblank text without control characters"
                ));
            }
            previous_end = cue.end_ms;
        }
        Ok(())
    }

    /// The cues in the shape the SRT and WebVTT exporters take.
    pub fn export_cues(&self) -> Vec<Cue> {
        self.cues
            .iter()
            .map(|cue| Cue {
                start_ms: cue.start_ms,
                end_ms: cue.end_ms,
                lines: cue.lines.clone(),
                first_word: 0,
                last_word: 0,
            })
            .collect()
    }
}
