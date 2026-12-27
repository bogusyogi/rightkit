//! Project-method support for engine command modules built on this crate: JSON and transcript
//! file helpers, the analysis folder layout, clip occurrence ranges, flat settings files, the project
//! font, the bundled media tools and the renders listing. The command modules here ([`crate::cmd`])
//! and in `rightkit-autoedit`, `rightkit-motion` and `rightkit-shorts` call these instead of each
//! carrying a copy.
//!
//! Requires the `engine-commands` feature.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use rightkit_app_settings::{FileFormat, NullMeans, OnCorrupt, Schema, Store, StoreOptions};
use rightkit_engine_host::env::Env;
use rightkit_timeline::Fps;
use rightkit_transcript::Transcript;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::tools::bundled_title_font;
use crate::{Access, MediaTools, Project, ProjectError, SourceRecord};

/// Settings schema id of the flat settings files. A flat file stores no schema id, so the name
/// changes nothing on disk.
pub const SETTINGS_SCHEMA_ID: &str = "video-project-settings";

pub use crate::tools::TITLE_FONT_RELATIVE_PATH;

/// The bundled editing tools (ffmpeg, ffprobe) resolved from the engine's resource folder.
pub fn media_tools(env: &Env) -> Result<MediaTools, ProjectError> {
    MediaTools::resolve(env.resource_dir().as_deref())
}

/// Title font from the engine bundle.
pub fn title_font(env: &Env) -> Option<PathBuf> {
    // Only a font that exists: on Windows the resource dir is the exe's folder even for a
    // bare dev binary, and a missing path would fail every render while hashing it. With no
    // font, a render that needs one reports the missing bundle font instead.
    bundled_title_font(&env.resource_dir()?)
}

/// Root of the thumbnail cache under a project directory.
pub fn thumb_cache_root(project: &Path) -> PathBuf {
    project.join(".cache").join("thumbs")
}

pub fn bad(msg: impl Into<String>) -> ProjectError {
    ProjectError::BadInput(msg.into())
}

/// A `*.cancel {job}` method: asks `cancel` to stop job `job`, and answers whether it was running.
pub fn cancel_job(
    params: &Value,
    cancel: impl FnOnce(&str) -> bool,
) -> Result<Value, ProjectError> {
    let job = params
        .get("job")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("missing param: job"))?;
    Ok(json!({"job": job, "cancelled": cancel(job)}))
}

pub fn io_err(context: String) -> impl FnOnce(std::io::Error) -> ProjectError {
    move |e| ProjectError::io(context.clone(), e)
}

pub fn write_json(path: &Path, v: &impl serde::Serialize) -> Result<(), ProjectError> {
    let mut b = serde_json::to_vec_pretty(v)
        .map_err(|e| bad(format!("serialising {}: {e}", path.display())))?;
    b.push(b'\n');
    rightkit_fs::atomic_write_with(
        path,
        rightkit_fs::AtomicOptions {
            create_parents: true,
            ..Default::default()
        },
        |file| file.write_all(&b),
    )
    .map_err(|e| crate::ProjectError::io(format!("writing {}", path.display()), e.into()))
}

pub fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, ProjectError> {
    let b = std::fs::read(path).map_err(io_err(format!("reading {}", path.display())))?;
    serde_json::from_slice(&b)
        .map_err(|e| ProjectError::Corrupt(format!("{}: {e}", path.display())))
}

/// Reads a transcript strictly: unknown or missing fields are corruption, since
/// transcripts gate destructive word-edge cuts.
pub fn read_transcript(path: &Path) -> Result<Transcript, ProjectError> {
    let text =
        std::fs::read_to_string(path).map_err(io_err(format!("reading {}", path.display())))?;
    Transcript::from_json_strict(&text)
        .map_err(|e| ProjectError::Corrupt(format!("{}: {e}", path.display())))
}

pub fn analysis_dir(project: &Path) -> PathBuf {
    project.join("analysis")
}

pub fn transcript_path(project: &Path, source_id: &str) -> PathBuf {
    analysis_dir(project).join(format!("transcript-{source_id}.json"))
}

/// Whether a transcript artifact exists for `source_id` (content unchecked).
pub fn transcript_exists(p: &Project, source_id: &str) -> bool {
    transcript_path(&p.dir, source_id).is_file()
}

pub fn envelope_path(project: &Path, source_id: &str) -> PathBuf {
    analysis_dir(project).join(format!("envelope-{source_id}.json"))
}

pub fn timemap_path(project: &Path, source_id: &str) -> PathBuf {
    analysis_dir(project).join(format!("timemap-{source_id}.json"))
}

/// The shorts analysis file of one source, beside its transcript, envelope and time map.
pub fn shorts_path(project: &Path, source_id: &str) -> PathBuf {
    analysis_dir(project).join(format!("shorts-{source_id}.json"))
}

/// Resolves `source` (a BLAKE3 source id or exact file name) to its record.
pub fn find_source<'a>(p: &'a Project, source: &str) -> Result<&'a SourceRecord, ProjectError> {
    p.meta
        .sources
        .iter()
        .find(|s| s.id.as_str() == source || s.name == source)
        .ok_or_else(|| bad(format!("no source {source:?} in this project")))
}

pub fn load_transcript(p: &Project, source_id: &str) -> Result<Transcript, ProjectError> {
    let mut transcript = load_transcript_dir(&p.dir, source_id)?;
    if let Some(cap) = source_duration_ms(p.timeline(), source_id) {
        transcript
            .constrain_duration(cap)
            .map_err(|e| bad(e.to_string()))?;
    }
    Ok(transcript)
}

/// The length of a source's media on the timeline, rounded down: no transcript word may end after
/// it. `None` when the timeline does not hold the source.
pub fn source_duration_ms(tl: &rightkit_timeline::Timeline, source_id: &str) -> Option<u64> {
    tl.sources
        .iter()
        .find(|s| s.id.as_str() == source_id)
        .map(|s| (s.duration.0 as i128 * 1000 / rightkit_timeline::TICKS_PER_SECOND as i128) as u64)
}

pub fn load_transcript_dir(dir: &Path, source_id: &str) -> Result<Transcript, ProjectError> {
    let path = transcript_path(dir, source_id);
    if !path.is_file() {
        return Err(bad(format!(
            "source {source_id} has no transcript; run transcribe first"
        )));
    }
    let t = read_transcript(&path)?;
    t.validate()
        .map_err(|e| ProjectError::Corrupt(format!("{}: {e}", path.display())))?;
    Ok(t)
}

pub fn load_envelope(p: &Project, source_id: &str) -> Option<Vec<f32>> {
    read_json(&envelope_path(&p.dir, source_id)).ok()
}

/// One placed source range on the output timeline: `source_ms ∈ [in_ms, out_ms)` maps to
/// `out_off + (ms - in_ms)`. Built by walking the actual revisioned clips, so trims,
/// reorders, repeated sources and manual edits all map correctly. `clip_id` identifies
/// the clip occurrence (a repeated source has one entry per placement).
pub struct ClipRange {
    pub clip_id: String,
    pub video: bool,
    pub in_ms: u64,
    pub out_ms: u64,
    pub out_off_ms: u64,
}

pub fn ms(t: rightkit_timeline::Ticks) -> u64 {
    t.to_units(1000).max(0) as u64
}

/// Every clip occurrence on the timeline (video placements in output order, then
/// audio clips), keyed by source id.
pub fn clip_ranges(tl: &rightkit_timeline::Timeline) -> BTreeMap<String, Vec<ClipRange>> {
    let mut ranges: BTreeMap<String, Vec<ClipRange>> = BTreeMap::new();
    for track in &tl.video_tracks {
        for (c, place) in track.clips.iter().zip(tl.placements(track)) {
            let (si, so) = (ms(c.source_in), ms(c.source_out));
            if so <= si {
                continue;
            }
            ranges
                .entry(c.source.to_string())
                .or_default()
                .push(ClipRange {
                    clip_id: c.id.clone(),
                    video: true,
                    in_ms: si,
                    out_ms: so,
                    out_off_ms: ms(tl.fps.frame_to_ticks(place.start_frame)),
                });
        }
    }
    for track in &tl.audio_tracks {
        for c in &track.clips {
            let (si, so) = (ms(c.trim_in), ms(c.trim_out));
            if so <= si {
                continue;
            }
            ranges
                .entry(c.source.to_string())
                .or_default()
                .push(ClipRange {
                    clip_id: c.id.clone(),
                    video: false,
                    in_ms: si,
                    out_ms: so,
                    out_off_ms: ms(c.start),
                });
        }
    }
    for v in ranges.values_mut() {
        v.sort_by_key(|r| r.out_off_ms);
    }
    ranges
}

/// Camera dialogue under B-roll. A B-roll placement removes the camera picture it
/// covers, and its programme audio is re-created as microphone clips with no link.
/// Each such clip at output `start` with trim `[trim_in, trim_out)` is camera time
/// `[trim_in - offset, trim_out - offset)` of the attached camera, so its words are
/// read back into camera time here and captioned as ordinary occurrences.
pub fn mic_covered_ranges(tl: &rightkit_timeline::Timeline) -> BTreeMap<String, Vec<ClipRange>> {
    let mut out: BTreeMap<String, Vec<ClipRange>> = BTreeMap::new();
    for track in &tl.audio_tracks {
        for c in &track.clips {
            if c.link.is_some() {
                continue;
            }
            let Some(att) = tl.mic_attachments.iter().find(|a| a.microphone == c.source) else {
                continue;
            };
            let cam_in = c.trim_in.0 - att.offset.0;
            let cam_out = c.trim_out.0 - att.offset.0;
            // Words before camera time zero do not exist; clamp the window and keep
            // the output offset aligned with the camera time it starts at.
            let in_ticks = cam_in.max(0);
            if cam_out <= in_ticks {
                continue;
            }
            let out_off = c.start.0 + (in_ticks - cam_in);
            out.entry(att.camera.to_string())
                .or_default()
                .push(ClipRange {
                    clip_id: c.id.clone(),
                    video: false,
                    in_ms: ms(rightkit_timeline::Ticks(in_ticks)),
                    out_ms: ms(rightkit_timeline::Ticks(cam_out)),
                    out_off_ms: ms(rightkit_timeline::Ticks(out_off)),
                });
        }
    }
    out
}

/// Placements where a source's dialogue is actually audible: video clips of sources
/// that carry audio (the compiler mixes their source audio) plus audio-track clips.
/// Linked A/V pairs (an audio clip following its video clip) resolve to the same
/// occurrence — deduped on the identical (in, out, out_off) window.
pub fn audible_ranges(tl: &rightkit_timeline::Timeline) -> BTreeMap<String, Vec<ClipRange>> {
    let mut ranges = clip_ranges(tl);
    for (camera, covered) in mic_covered_ranges(tl) {
        let rs = ranges.entry(camera).or_default();
        rs.extend(covered);
        rs.sort_by_key(|r| r.out_off_ms);
    }
    for (id, rs) in ranges.iter_mut() {
        let has_audio = tl
            .sources
            .iter()
            .find(|s| s.id.as_str() == id.as_str())
            .map(|s| s.has_audio)
            .unwrap_or(false);
        rs.retain(|r| !r.video || has_audio);
        rs.dedup_by(|a, b| {
            a.in_ms == b.in_ms && a.out_ms == b.out_ms && a.out_off_ms == b.out_off_ms
        });
    }
    ranges.retain(|_, rs| !rs.is_empty());
    ranges
}

pub fn settings_path(env: &Env, dir: Option<&Path>) -> Result<PathBuf, ProjectError> {
    match dir {
        Some(d) => Ok(d.join("settings.json")),
        None => env
            .app_root
            .path("settings.json")
            .map_err(|e| bad(e.to_string())),
    }
}

/// Opens a settings file through rightkit-app-settings in flat mode: the file stays
/// the plain top-level JSON object that older builds read. Every access path
/// (settings.get/set, framing approval, caption style, finishing) goes through here.
/// `writable` opens for patches; otherwise the file is only read and never
/// created, locked or rewritten.
pub fn open_settings(
    path: &Path,
    writable: bool,
) -> Result<Store<Map<String, Value>>, ProjectError> {
    let options = StoreOptions::new(Schema::new(SETTINGS_SCHEMA_ID, 1))
        .format(FileFormat::Flat)
        // A corrupt or non-object file is refused on open, read or write. Nothing on disk
        // is moved, quarantined, or read from `.bak`.
        .on_corrupt(OnCorrupt::Refuse)
        // Missing file reads as {} and is created only by the first real patch.
        .defaults_provider(|| json!({}))
        // Any top-level key may be set, as before.
        .allow_unknown_keys(|_: &str| true)
        // SetNull: a `null` for a key the file does not hold yet is stored as JSON null. A
        // `null` for a key it already holds removes that key (rightkit-app-settings store.rs).
        .null_means(NullMeans::SetNull)
        // Pretty JSON, sorted keys at every level, trailing newline.
        .pretty_sorted_newline(true)
        .validate_values(check_settings_values);
    let store = if writable {
        Store::open_path(path, options)
    } else {
        Store::open_read_only(path, options)
    };
    store.map_err(|e| settings_error(path, e))
}

/// The value rules of the settings keys this layer reads. The settings store applies them to
/// every saved document; a host also applies them to a patch, to refuse it with the bare message
/// before anything else looks at it.
pub fn check_settings_values(values: &Map<String, Value>) -> Result<(), String> {
    if let Some(v) = values.get("framing_approval") {
        if !v.is_null() && v != "review" && v != "auto" {
            return Err("framing_approval must be review or auto".into());
        }
    }
    // Opt-in room-tone bed for the cut gaps. A non-bool is refused here rather than silently
    // read as off by the render paths.
    if let Some(v) = values.get("room_tone") {
        if !v.is_null() && !v.is_boolean() {
            return Err("room_tone must be true, false or null".into());
        }
    }
    // Font shape only; existence and the BLAKE3 match are checked when a render uses it.
    if let Some(v) = values.get(PROJECT_FONT_KEY) {
        if !v.is_null() && !v.is_string() {
            return Err("font must be a path string or null".into());
        }
    }
    if let Some(v) = values.get(PROJECT_FONT_HASH_KEY) {
        let hex_ok = match v {
            Value::Null => true,
            Value::String(h) => {
                h.is_empty() || (h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            }
            _ => false,
        };
        if !hex_ok {
            return Err("font_blake3 must be a 64-character BLAKE3 hex digest or null".into());
        }
    }
    Ok(())
}

/// Current settings object of one file. A missing file is `{}`.
pub fn settings_object(path: &Path) -> Result<Map<String, Value>, ProjectError> {
    Ok(open_settings(path, false)?.get())
}

pub const PROJECT_FONT_KEY: &str = "font";
pub const PROJECT_FONT_HASH_KEY: &str = "font_blake3";

/// The font the renders of `dir` burn captions and titles with.
///
/// No `font` setting (or an empty one) means the bundled title font. A set `font` must be
/// an existing `.ttf`/`.otf` file whose bytes match `font_blake3`; anything else is refused
/// by name, so a render never silently falls back to a different face.
pub fn project_font(env: &Env, dir: &Path) -> Result<Option<PathBuf>, ProjectError> {
    let settings = settings_object(&dir.join("settings.json"))?;
    let raw = match settings.get(PROJECT_FONT_KEY) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return Err(bad("settings font must be a path string")),
    };
    let Some(raw) = raw else {
        return Ok(title_font(env));
    };
    if crate::fsutil::on_network(&raw) {
        return Err(bad(format!(
            "project font {raw} is on a network path, which is not opened"
        )));
    }
    // A relative font is read from the project folder, never the engine's working directory.
    let raw_path = PathBuf::from(&raw);
    if !raw_path.is_absolute()
        && raw_path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(bad(format!(
            "project font {raw} must stay inside the project folder"
        )));
    }
    let path = dir.join(&raw_path);
    let is_font_file = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ttf") || e.eq_ignore_ascii_case("otf"));
    if !is_font_file {
        return Err(bad(format!(
            "project font {} must be a .ttf or .otf file",
            path.display()
        )));
    }
    if !path.is_file() {
        return Err(bad(format!("project font {} is missing", path.display())));
    }
    let expected = settings
        .get(PROJECT_FONT_HASH_KEY)
        .and_then(Value::as_str)
        .filter(|h| !h.is_empty())
        .ok_or_else(|| {
            bad(format!(
                "project font {} has no BLAKE3 registered ({PROJECT_FONT_HASH_KEY})",
                path.display()
            ))
        })?;
    let bytes = std::fs::read(&path)
        .map_err(|e| bad(format!("reading project font {}: {e}", path.display())))?;
    let actual = rightkit_fs::digest::blake3_bytes(&bytes);
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(bad(format!(
            "project font {} does not match its registered BLAKE3 ({PROJECT_FONT_HASH_KEY})",
            path.display()
        )));
    }
    Ok(Some(path))
}

pub fn settings_error(path: &Path, e: rightkit_app_settings::Error) -> ProjectError {
    match e {
        rightkit_app_settings::Error::Io(source) => {
            ProjectError::io(format!("reading {}", path.display()), source)
        }
        rightkit_app_settings::Error::Conflict { expected, actual } => {
            ProjectError::RevisionConflict { expected, actual }
        }
        rightkit_app_settings::Error::Corrupt(_) => ProjectError::Corrupt(format!(
            "{}: settings file is not readable as a JSON object",
            path.display()
        )),
        other => bad(format!("{}: {other}", path.display())),
    }
}

/// The render record beside an mp4, or the reason it could not be read.
fn render_record(rp: &Path) -> (Option<Value>, Value) {
    if !rp.is_file() {
        return (None, Value::Null);
    }
    match read_json::<Value>(rp) {
        Ok(v) => (Some(v), Value::Null),
        Err(e) => (None, json!(e.to_string())),
    }
}

pub fn renders_list(dir: &Path) -> Result<Value, ProjectError> {
    let p = Project::open(dir, Access::Read)?;
    let renders = p.dir.join("renders");
    let mut out = Vec::new();
    if renders.is_dir() {
        for entry in std::fs::read_dir(&renders)
            .map_err(io_err("reading renders".into()))?
            .flatten()
        {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".render.json") {
                continue; // surfaced on its mp4 entry as `record`
            }
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if matches!(ext, "mp4" | "srt" | "vtt" | "fcpxml" | "otio" | "json") {
                let meta = entry.metadata().ok();
                // Render records ride alongside: `renders/<stem>.mp4.render.json`
                // holds the export hash, revision identity and source↔output map
                // (render record schema; see the host product).
                let record = (ext == "mp4").then(|| {
                    let mut rp = path.as_os_str().to_owned();
                    rp.push(".render.json");
                    PathBuf::from(rp)
                });
                let (record, record_error) = match record {
                    Some(rp) => render_record(&rp),
                    None => (None, Value::Null),
                };
                // Automation's retention.import binds to these flattened fields:
                // export hash, rendered revision (timeline cursor), duration and the
                // source↔output time map — same data as `record`, stable shape.
                let flat = record.as_ref().map(|r| {
                    json!({
                        "hash": r["output_blake3"],
                        "revision": r["origin"]["timeline_cursor"],
                        "duration_ms": r["duration_ms"],
                        "time_map": r["time_map"],
                    })
                });
                out.push(json!({
                    "name": name,
                    "path": path.display().to_string(),
                    "bytes": meta.as_ref().map(|m| m.len()).unwrap_or(0),
                    "hash": flat.as_ref().map(|f| f["hash"].clone()),
                    "revision": flat.as_ref().map(|f| f["revision"].clone()),
                    "duration_ms": flat.as_ref().map(|f| f["duration_ms"].clone()),
                    "time_map": flat.as_ref().map(|f| f["time_map"].clone()),
                    "record": record,
                    "record_error": record_error,
                }));
            }
        }
    }
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(json!({"renders": out}))
}

/// `30`, `30000/1001`, or the usual NTSC decimals (`29.97`, `23.976`, `59.94`).
pub fn parse_fps(text: &str) -> Result<Fps, ProjectError> {
    let bad = || ProjectError::BadInput(format!("invalid fps {text:?}"));
    let (num, den) = match text.trim() {
        "23.976" => (24000, 1001),
        "29.97" => (30000, 1001),
        "59.94" => (60000, 1001),
        t => match t.split_once('/') {
            Some((n, d)) => (n.parse().map_err(|_| bad())?, d.parse().map_err(|_| bad())?),
            None => (t.parse().map_err(|_| bad())?, 1),
        },
    };
    Fps::new(num, den).map_err(|_| bad())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_font_on_a_network_path_is_refused_before_it_is_looked_at() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(
            temp.path().join("settings.json"),
            r#"{"font":"//192.0.2.1/share/a.ttf","font_blake3":"00"}"#,
        )
        .unwrap();
        let suite = rightkit_roots::Suite::per_run_temp("video-project-font").unwrap();
        let env = Env::new("linux", None, suite.app_root("app").unwrap(), None);
        let error = project_font(&env, temp.path()).unwrap_err();
        assert!(error.to_string().contains("network path"), "{error}");
    }

    #[test]
    fn a_relative_project_font_is_read_from_the_project_folder() {
        let temp = tempfile::tempdir().unwrap();
        let bytes = b"not a real face";
        std::fs::write(temp.path().join("font.ttf"), bytes).unwrap();
        let hash = rightkit_fs::digest::blake3_bytes(bytes);
        std::fs::write(
            temp.path().join("settings.json"),
            json!({"font": "font.ttf", "font_blake3": hash}).to_string(),
        )
        .unwrap();
        let suite = rightkit_roots::Suite::per_run_temp("video-project-font-rel").unwrap();
        let env = Env::new("linux", None, suite.app_root("app").unwrap(), None);
        let found = project_font(&env, temp.path()).unwrap();
        assert_eq!(found, Some(temp.path().join("font.ttf")));
    }

    #[test]
    fn a_cancel_needs_a_job_and_says_whether_it_was_running() {
        let reply = cancel_job(&json!({"job": "r1"}), |job| job == "r1").expect("a reply");
        assert_eq!(reply, json!({"job": "r1", "cancelled": true}));
        let error = cancel_job(&json!({}), |_| panic!("nothing to cancel")).unwrap_err();
        assert!(matches!(error, ProjectError::BadInput(m) if m == "missing param: job"));
    }

    #[test]
    fn a_truncated_render_record_is_reported_not_dropped() {
        let temp = tempfile::tempdir().unwrap();
        let record = temp.path().join("out.mp4.render.json");
        std::fs::write(&record, r#"{"output_blake3": "ab"#).unwrap();
        let (value, error) = render_record(&record);
        assert!(value.is_none());
        assert!(error.as_str().unwrap().contains("out.mp4.render.json"));
        let (value, error) = render_record(&temp.path().join("absent.render.json"));
        assert!(value.is_none());
        assert!(error.is_null());
    }
}
