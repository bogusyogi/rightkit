//! `autoedit.beats {dir, source, beats, gap_s?, fps?, item?}`: the clips of a keep list over one
//! transcribed source ([`beat_cut`]). `beats` is the path of the keep list, `START END [label]` per
//! line. `gap_s` defaults to 0.22, `fps` to 24000/1001 and `item` (the media-pool item id written
//! into `clip_infos`) to `src`. Reads only: nothing in the project changes.

use std::path::Path;

use rightkit_engine_host::env::Env;
use rightkit_video_project::engine::{bad, find_source, load_envelope, load_transcript};
use rightkit_video_project::keeplist::read_keeplist;
use rightkit_video_project::{Access, Project, ProjectError};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::cuts::{beat_cut, BeatCutConfig};

pub const METHODS: &[&str] = &["autoedit.beats"];

pub fn handle_method(
    method: &str,
    params: &Value,
    _env: &Env,
    _dry_run: bool,
) -> Option<Result<Value, ProjectError>> {
    if method != "autoedit.beats" {
        return None;
    }
    Some(beats(params))
}

fn beats(params: &Value) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        dir: String,
        source: String,
        beats: String,
        gap_s: Option<f64>,
        fps: Option<f64>,
        item: Option<String>,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let mut cfg = BeatCutConfig::default();
    if let Some(gap) = q.gap_s {
        if !(gap.is_finite() && gap >= 0.0) {
            return Err(bad("gap_s must be 0 or more"));
        }
        cfg.gap_s = gap;
    }
    if let Some(fps) = q.fps {
        if !(fps.is_finite() && fps > 0.0) {
            return Err(bad("fps must be greater than 0"));
        }
        cfg.fps = fps;
    }
    let spans = read_keeplist(Path::new(&q.beats))?;
    let p = Project::open(Path::new(&q.dir), Access::Read)?;
    let id = find_source(&p, &q.source)?.id.clone();
    let transcript = load_transcript(&p, id.as_str())?;
    let envelope = load_envelope(&p, id.as_str());
    let clips = beat_cut(&transcript, envelope.as_deref(), &spans, &cfg)
        .map_err(|e| bad(format!("beat cut failed: {e}")))?;

    let item = q.item.unwrap_or_else(|| "src".to_string());
    let frames: i64 = clips.iter().map(|c| c.end_frame - c.start_frame).sum();
    let clip_infos: Vec<Value> = clips
        .iter()
        .map(|c| {
            json!({
                "media_pool_item_id": item,
                "start_frame": c.start_frame,
                "end_frame": c.end_frame,
                "record_frame": c.record_frame,
            })
        })
        .collect();
    Ok(json!({
        "status": "ok",
        "source": id.as_str(),
        "gap_s": cfg.gap_s,
        "fps": cfg.fps,
        "seconds": frames as f64 / cfg.fps,
        "clips": clips,
        "clip_infos": clip_infos,
    }))
}
