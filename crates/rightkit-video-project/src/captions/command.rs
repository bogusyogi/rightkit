//! `captions.export`, `captions.show`, `captions.set_text`, `captions.restore` and
//! `captions.font_metrics`.

use std::path::{Path, PathBuf};

use rightkit_captions::track::{resolve_corrections, TrackBuilder};
use rightkit_captions::{
    config_for_preset, to_srt, to_vtt, words_from_transcript, FontFace, Newline,
};
use rightkit_engine_host::env::Env;
use rightkit_timeline::model::CaptionCorrection;
use rightkit_timeline::{Action, CardSlot, Fps, Preset, TextPosition, Ticks};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{burn_track, current_corrections, occurrence_words, safe_stem, track_full, write_text};
use crate::engine::{audible_ranges, bad, find_source, load_transcript, project_font, title_font};
use crate::render::parse_preset;
use crate::{Access, Project, ProjectError};

fn parse<T: for<'de> Deserialize<'de>>(params: &Value) -> Result<T, ProjectError> {
    serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))
}

/// `captions.export {dir, source, format?, preset?, out?}`: one source's cues as SRT or WebVTT,
/// mapped through its clip occurrences when it is placed, otherwise in source time. Corrections
/// apply to the export as they do to the burn-in.
pub fn m_captions_export(dir: &Path, params: &Value, dry_run: bool) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        source: String,
        format: Option<String>,
        preset: Option<String>,
        out: Option<String>,
    }
    let q: P = parse(params)?;
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?.clone();
    let source = record.id.as_str();
    let t = load_transcript(&p, source)?;
    let ranges = audible_ranges(p.timeline());
    let placed = ranges.get(source).filter(|r| !r.is_empty());
    let preset = parse_preset(q.preset.as_deref().unwrap_or("youtube"))?;
    let mut builder = TrackBuilder::new(config_for_preset(preset));
    match placed {
        Some(rs) => {
            for range in rs {
                builder.push_occurrence(&occurrence_words(&t, range), &t.language, source);
            }
        }
        None => {
            builder.push_occurrence(&words_from_transcript(&t, Some), &t.language, source);
        }
    }
    let mut track = builder.finish();
    let resolved = current_corrections(p.timeline(), &track.ids, "exporting")?;
    let fps = p.timeline().fps;
    let head = p.timeline().card_frames(CardSlot::Opening);
    track.apply_corrections(&resolved, fps, head);
    let cue_ids: Vec<Value> = track
        .cues
        .iter()
        .zip(&track.ids)
        .filter(|(_, id)| !id.is_empty())
        .map(|(cue, id)| {
            json!({
                "id": id,
                "text": cue.lines.join(" "),
                "start_ms": cue.start_ms,
                "end_ms": cue.end_ms,
                "corrected": resolved.corrections.contains_key(id),
            })
        })
        .collect();
    let format = q.format.as_deref().unwrap_or("srt");
    let stem = q
        .out
        .unwrap_or_else(|| format!("captions-{}", &source[..12.min(source.len())]));
    let text = match format {
        "srt" => to_srt(&track.cues, Newline::Lf),
        "vtt" => to_vtt(&track.cues, Newline::Lf),
        other => return Err(bad(format!("unknown caption format {other:?}: srt or vtt"))),
    };
    let out = dir
        .join("renders")
        .join(format!("{}.{format}", safe_stem(&stem)));
    let mut reply = json!({
        "cues": track.cues.len(),
        "cue_ids": cue_ids,
        "language": t.language,
        "format": format,
        "preset": preset.name(),
        "mapped": placed.is_some(),
    });
    if dry_run {
        reply["dry_run"] = json!(true);
        reply["would"] = json!({"command": "captions.export", "path": out.display().to_string()});
        return Ok(reply);
    }
    write_text(&out, text.as_bytes())?;
    reply["status"] = json!("exported");
    reply["path"] = json!(out.display().to_string());
    Ok(reply)
}

/// `captions.show {dir, preset?}`: timeline-mapped cues for an editor's caption lane.
pub fn m_captions_show(dir: &Path, params: &Value) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        preset: Option<String>,
    }
    let q: P = parse(params)?;
    let p = Project::open(dir, Access::Read)?;
    let preset = parse_preset(q.preset.as_deref().unwrap_or("youtube"))?;
    let cues = burn_track(dir, p.timeline(), preset, true)?.cues;
    Ok(json!({
        "status": "ok",
        "preset": preset.name(),
        "cues": cues
            .iter()
            .map(|c| json!({
                "start_ms": c.start_ms,
                "end_ms": c.end_ms,
                "lines": c.lines,
                "text": c.text(),
            }))
            .collect::<Vec<_>>(),
    }))
}

/// The host's limits and layout for a caption correction.
#[derive(Debug, Clone, Copy)]
pub struct EditRules {
    pub max_text_chars: usize,
    pub default_position: TextPosition,
}

/// `captions.set_text {dir, cue_id, text}`: corrects one caption cue, keyed by its stable id.
/// Undoable like any timeline edit; burned captions and SRT/VTT export both carry the text.
pub fn m_captions_set_text(
    dir: &Path,
    params: &Value,
    rules: EditRules,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        cue_id: String,
        text: String,
    }
    let q: P = parse(params)?;
    let text = q.text.trim().to_string();
    if text.is_empty() {
        return Err(bad("caption text is empty"));
    }
    if text.chars().count() > rules.max_text_chars {
        return Err(bad(format!(
            "caption text is longer than {} characters",
            rules.max_text_chars
        )));
    }
    let mut p = Project::open(dir, if dry_run { Access::Read } else { Access::Write })?;
    let fps: Fps = p.timeline().fps;
    let track = track_full(dir, p.timeline(), Preset::YouTube)?;
    let resolved = resolve_corrections(&p.timeline().corrections.captions, &track.ids);
    let i = track
        .ids
        .iter()
        .position(|id| *id == q.cue_id)
        .ok_or_else(|| bad(format!("unknown caption cue {}", q.cue_id)))?;
    let cue = &track.cues[i];
    let (start_frame, frames, position) = match resolved.corrections.get(&q.cue_id) {
        Some(c) => (c.start_frame, c.frames, c.position),
        None => {
            let start = fps.ticks_to_frame(Ticks::from_millis(cue.start_ms as i64));
            let end = fps.ticks_to_frame(Ticks::from_millis(cue.end_ms as i64));
            (start, (end - start).max(1), rules.default_position)
        }
    };
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {"command": "captions.set_text", "cue_id": q.cue_id},
            "text": text,
        }));
    }
    p.edit(Action::EditCaption {
        cue_id: q.cue_id.clone(),
        correction: CaptionCorrection {
            text: text.clone(),
            start_frame,
            frames,
            position,
        },
    })?;
    Ok(json!({
        "status": "edited",
        "cue_id": q.cue_id,
        "text": text,
        "original_text": cue.text(),
    }))
}

/// `captions.restore {dir, cue_id}`: drops the correction for one caption cue and returns the
/// transcript text. Undoable; a cue with no correction is left alone.
pub fn m_captions_restore(
    dir: &Path,
    params: &Value,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        cue_id: String,
    }
    let q: P = parse(params)?;
    let mut p = Project::open(dir, if dry_run { Access::Read } else { Access::Write })?;
    let track = track_full(dir, p.timeline(), Preset::YouTube)?;
    let i = track
        .ids
        .iter()
        .position(|id| *id == q.cue_id)
        .ok_or_else(|| bad(format!("unknown caption cue {}", q.cue_id)))?;
    let original = track.cues[i].text();
    if !p.timeline().corrections.captions.contains_key(&q.cue_id) {
        return Ok(json!({
            "status": "unchanged",
            "cue_id": q.cue_id,
            "text": original,
            "restored": false,
        }));
    }
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {"command": "captions.restore", "cue_id": q.cue_id},
            "text": original,
        }));
    }
    p.edit(Action::RemoveCaption {
        cue_id: q.cue_id.clone(),
    })?;
    Ok(json!({
        "status": "restored",
        "cue_id": q.cue_id,
        "text": original,
        "restored": true,
    }))
}

/// `captions.font_metrics {dir?, text, font_px}`: measures `text` in the caption font.
pub fn m_font_metrics(params: &Value, env: &Env) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct P {
        dir: Option<PathBuf>,
        text: String,
        font_px: u32,
    }
    let q: P = parse(params)?;
    if q.font_px == 0 {
        return Err(bad("font_px must be positive"));
    }
    let path = match q.dir {
        Some(dir) => {
            let _project = Project::open(&dir, Access::Read)?;
            project_font(env, &dir)?
        }
        None => title_font(env),
    }
    .ok_or_else(|| bad("no caption font resolved"))?;
    let bytes = std::fs::read(&path)
        .map_err(|e| ProjectError::io(format!("reading font {}", path.display()), e))?;
    let face = FontFace::parse(bytes).map_err(|e| bad(format!("font {}: {e}", path.display())))?;
    let measurement = face
        .measure(&q.text)
        .map_err(|e| bad(format!("measuring font {}: {e}", path.display())))?;
    Ok(json!({
        "font": path,
        "units_per_em": measurement.units_per_em,
        "advance_units": measurement.advance_units,
        "width_px": measurement.width_px(q.font_px),
        "missing": measurement.missing,
    }))
}
