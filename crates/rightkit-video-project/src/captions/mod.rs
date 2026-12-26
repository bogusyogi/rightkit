//! The captions of a project (feature `engine-commands`): the cue track of its current revision,
//! the `captions.*` and `caption_styles.*` commands and the automatic caption band.
//!
//! Wording, sample sentences, limits and default looks are the host's and are passed in.

use std::path::Path;

use rightkit_captions::segment::normalize_words;
use rightkit_captions::track::{
    resolve_corrections, CaptionTrack, CaptionTrackFull, Resolved, TrackBuilder,
};
use rightkit_captions::{config_for_preset, words_from_transcript, TimedWord};
use rightkit_timeline::{Action, AudioRole, Preset, TextPosition, Ticks, Timeline};
use rightkit_transcript::Transcript;
use serde_json::{json, Value};

use crate::engine::{audible_ranges, bad, load_transcript_dir, transcript_path, ClipRange};
use crate::{Project, ProjectError};

mod command;
pub mod library;
pub mod placement;
mod preview;
mod sets;

pub use command::{
    m_captions_export, m_captions_restore, m_captions_set_text, m_captions_show, m_font_metrics,
    EditRules,
};
pub use preview::{m_captions_preview, PreviewDefaults};
pub use sets::{m_sets_export, m_sets_list, m_sets_save};

/// Cues of one occurrence: only words fully inside the clip's source window, at its output offset.
fn occurrence_words(transcript: &Transcript, range: &ClipRange) -> Vec<TimedWord> {
    words_from_transcript(transcript, |ms| {
        (ms >= range.in_ms && ms < range.out_ms).then(|| range.out_off_ms + (ms - range.in_ms))
    })
}

/// Every caption cue of `timeline` with its stable id. Each audible clip occurrence contributes
/// on its own (multi-source, repeated placements, trims, reorders). Sources with no transcript
/// file are skipped (silent footage is legal); a transcript that exists but does not parse or
/// validate is an error.
pub fn track_full(
    dir: &Path,
    timeline: &Timeline,
    preset: Preset,
) -> Result<CaptionTrackFull, ProjectError> {
    let ranges = audible_ranges(timeline);
    // Source ids are hash strings: feed the occurrences in output order, so the shared word list
    // that styled captions consume never runs backwards in time.
    let mut occurrences: Vec<(&String, &ClipRange)> = ranges
        .iter()
        .flat_map(|(id, rs)| rs.iter().map(move |r| (id, r)))
        .collect();
    occurrences.sort_by_key(|(_, r)| r.out_off_ms);
    let mut builder = TrackBuilder::new(config_for_preset(preset));
    for (id, range) in occurrences {
        if !transcript_path(dir, id).is_file() {
            continue;
        }
        let transcript = load_transcript_dir(dir, id)?;
        builder.push_occurrence(
            &occurrence_words(&transcript, range),
            &transcript.language,
            id,
        );
    }
    Ok(builder.finish())
}

/// The stored corrections of `timeline`, refused when one matches no cue so none is dropped
/// silently.
fn current_corrections(
    timeline: &Timeline,
    ids: &[String],
    before: &str,
) -> Result<Resolved, ProjectError> {
    let resolved = resolve_corrections(&timeline.corrections.captions, ids);
    if !resolved.stale.is_empty() {
        return Err(bad(format!(
            "caption correction(s) {} match no caption on this timeline; restore them before {before}",
            resolved.stale.join(", ")
        )));
    }
    Ok(resolved)
}

/// The captions a render of `timeline` burns: empty when `burn` is false, otherwise every cue
/// except the corrected ones, which the render plan draws as positioned overlays. Renders pass
/// both the cues and the words: a caption style draws nothing without the words.
pub fn burn_track(
    dir: &Path,
    timeline: &Timeline,
    preset: Preset,
    burn: bool,
) -> Result<CaptionTrack, ProjectError> {
    if !burn {
        return Ok(CaptionTrack::default());
    }
    let full = track_full(dir, timeline, preset)?;
    let resolved = current_corrections(timeline, &full.ids, "rendering")?;
    Ok(full.without_corrected(&resolved))
}

/// The windows a render ducks its music under: [`speech_windows_ms`] when `timeline` has a
/// `Music`-role track, none otherwise (no transcript is read).
pub fn music_duck_windows(dir: &Path, timeline: &Timeline) -> Vec<(u64, u64)> {
    let has_music = timeline
        .audio_tracks
        .iter()
        .any(|t| t.role == AudioRole::Music);
    if has_music {
        speech_windows_ms(dir, timeline)
    } else {
        Vec::new()
    }
}

/// Output-millisecond windows where placed clips carry speech (music ducking): per occurrence,
/// words mapped into output time, merged when closer than 500 ms and padded 120 ms.
pub fn speech_windows_ms(dir: &Path, timeline: &Timeline) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = Vec::new();
    for (id, ranges) in audible_ranges(timeline) {
        if !transcript_path(dir, &id).is_file() {
            continue;
        }
        let Ok(transcript) = load_transcript_dir(dir, &id) else {
            continue;
        };
        for range in &ranges {
            let mut words = normalize_words(&occurrence_words(&transcript, range));
            words.sort_by_key(|w| w.start_ms);
            for w in words {
                let (s, e) = (w.start_ms.saturating_sub(120), w.end_ms + 120);
                match out.last_mut() {
                    Some(last) if s <= last.1 + 500 => last.1 = last.1.max(e),
                    _ => out.push((s, e)),
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Adds `editor_captions` and `stale_corrections` to a `project.show` reply. Corrections are
/// keyed to the YouTube segmentation, as `captions.set_text` writes them.
pub fn add_editor_captions(
    shown: &mut Value,
    project: &Project,
    default_position: TextPosition,
) -> Result<(), ProjectError> {
    let full = track_full(&project.dir, project.timeline(), Preset::YouTube)?;
    let resolved = resolve_corrections(&project.timeline().corrections.captions, &full.ids);
    let fps = project.timeline().fps;
    let frame = |ms: u64| fps.ticks_to_frame(Ticks::from_millis(ms as i64));
    shown["editor_captions"] = json!(full
        .cues
        .iter()
        .zip(&full.ids)
        .map(|(c, id)| {
            let correction = resolved.corrections.get(id);
            json!({"id": id, "original_text": c.text(),
                "text": correction.map(|x| x.text.clone()).unwrap_or_else(|| c.text()),
                "corrected": correction.is_some(),
                "start_frame": correction.map(|x| x.start_frame).unwrap_or_else(|| frame(c.start_ms)),
                "frames": correction.map(|x| x.frames).unwrap_or_else(|| frame(c.end_ms) - frame(c.start_ms)),
                "position": correction.map(|x| x.position).unwrap_or(default_position)})
        })
        .collect::<Vec<_>>());
    shown["stale_corrections"] = json!(resolved.stale);
    Ok(())
}

/// Refuses an edit that corrects or restores a caption absent from the resulting timeline. The
/// final batch snapshot is checked, so another action of the same transaction may repair an
/// intermediate state.
pub fn validate_caption_edits(
    dir: &Path,
    timeline: &Timeline,
    action: &Action,
) -> Result<(), ProjectError> {
    fn collect<'a>(action: &'a Action, ids: &mut Vec<&'a str>) {
        match action {
            Action::EditCaption { cue_id, .. } | Action::RemoveCaption { cue_id } => {
                ids.push(cue_id)
            }
            Action::Batch { actions } => {
                for action in actions {
                    collect(action, ids);
                }
            }
            _ => {}
        }
    }
    let mut ids = Vec::new();
    collect(action, &mut ids);
    if ids.is_empty() {
        return Ok(());
    }
    let next = rightkit_timeline::action::apply_action(timeline, action)?.0;
    let track = track_full(dir, &next, Preset::YouTube)?;
    for cue_id in ids {
        if !track.ids.iter().any(|id| id == cue_id) {
            return Err(bad(format!(
                "caption {cue_id} no longer exists on this revision"
            )));
        }
    }
    Ok(())
}

/// `name` reduced to a file stem that stays in its folder.
fn safe_stem(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn write_text(path: &Path, bytes: &[u8]) -> Result<(), ProjectError> {
    use std::io::Write;
    rightkit_fs::atomic_write_with(
        path,
        rightkit_fs::AtomicOptions {
            create_parents: true,
            ..Default::default()
        },
        |file| file.write_all(bytes),
    )
    .map_err(|e| ProjectError::io(format!("writing {}", path.display()), e.into()))
}
