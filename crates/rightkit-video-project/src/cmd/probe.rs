//! `source.probe`: a source's metadata (codec, colour, fps, channels) through the typed ffprobe
//! boundary, cached per source id.

use std::path::Path;

use rightkit_engine_host::env::Env;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::engine::{analysis_dir, bad, find_source, media_tools, read_json, write_json};
use crate::{Access, Project, ProjectError};

pub fn m_source_probe(
    dir: &Path,
    params: &Value,
    env: &Env,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        source: String,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?.clone();
    let media = crate::source::verify_record(&p, &record)?;
    let cache = analysis_dir(dir).join(format!("probe-{}.json", record.id.as_str()));
    if cache.is_file() {
        // A cache that is not an object is probed again and replaced.
        if let Ok(Value::Object(mut cached)) = read_json::<Value>(&cache) {
            cached.insert("dry_run".into(), json!(dry_run));
            return Ok(Value::Object(cached));
        }
    }
    let tools = media_tools(env)?;
    let probe = crate::ingest::probe_deep(&tools, &media)?;
    let out = json!({
        "status": "ok",
        "dry_run": dry_run,
        "source": record.id.as_str(),
        "duration_ms": probe.duration.to_units(1000),
        "width": probe.display_width,
        "height": probe.display_height,
        "fps": probe.r_frame_rate.map(|(n, d)| json!({"num": n, "den": d})),
        "video_codec": probe.video_codec,
        "video_profile": probe.video_profile,
        "color_space": probe.color_space,
        "hdr": probe.hdr,
        "has_audio": probe.has_audio,
        "audio_codec": probe.audio_codec,
        "audio_channels": probe.audio_channels,
        "audio_sample_rate": probe.audio_sample_rate,
        "container": probe.container,
        "rotation": probe.rotation,
    });
    // Cache is keyed by content hash: a relinked file is a different id.
    if !dry_run {
        write_json(&cache, &out)?;
    }
    Ok(out)
}
