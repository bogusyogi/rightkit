//! The imported asset library: list, place, relink and B-roll over silent stretches.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rightkit_media_gen_client::{
    Error as ClientError, ImportRecord, Journal, JournalData, MediaKind,
};
use rightkit_review::render_qa::{probe::detect_audio, QaTools};
use rightkit_timeline::SourceId;
use rightkit_video_project::place::{self, Asset, PlaceArgs, PlaceMode, Tracks};
use rightkit_video_project::source::{hash_file, register_in_place};
use rightkit_video_project::{Access, MediaTools, Project};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::host::{asset, clip_key, source_json, Defaults, Host};

/// Imported assets with provenance (prompt, provider, model, job, cost) and recovery state;
/// `query` is a case-insensitive substring over prompt, model, provider, asset and path.
pub fn assets_list(dir: &Path, query: Option<&str>) -> Result<Value> {
    let project = Project::open(dir, Access::Read)?;
    let journal = Journal::open(&project.dir).read()?;
    let q = query.map(|s| s.to_lowercase());
    let matches = |hay: &[&str]| {
        q.as_ref()
            .is_none_or(|q| hay.iter().any(|h| h.to_lowercase().contains(q.as_str())))
    };
    let mut assets = Vec::new();
    for rec in journal.imports.values() {
        let prompt = rec
            .request_id
            .as_deref()
            .and_then(|r| journal.requests.get(r))
            .map(|e| e.prompt.clone());
        let exists = rec.media_path.is_file();
        let source = SourceId::new(&rec.blake3)
            .ok()
            .filter(|id| project.timeline().source(id).is_some());
        if !matches(&[
            prompt.as_deref().unwrap_or(""),
            &rec.model,
            &rec.provider,
            &rec.asset_id,
            &rec.media_rel,
        ]) {
            continue;
        }
        assets.push(json!({
            "asset_id": rec.asset_id, "job_id": rec.job_id,
            "request_id": rec.request_id, "kind": rec.kind,
            "path": rec.media_rel, "bytes": rec.bytes, "mime": rec.mime,
            "blake3": rec.blake3, "provider": rec.provider, "model": rec.model,
            "prompt": prompt, "media": rec.media, "needs_probe": rec.needs_probe,
            "est_usd": rec.est_usd, "actual_usd": rec.actual_usd,
            "imported_at": rec.imported_at, "acked": rec.acked,
            "exists": exists, "state": if exists { "ready" } else { "missing" },
            "recovery": if exists { Value::Null } else { json!("relink") },
            "source_id": source.map(|s| s.to_string()),
        }));
    }
    assets.sort_by(|a, b| b["imported_at"].as_u64().cmp(&a["imported_at"].as_u64()));
    // Requests that never produced an import, for the recovery surface.
    let pending: Vec<Value> = journal
        .requests
        .values()
        .filter(|e| !journal.imported(&e.request_id))
        .map(|e| e.row(false, None))
        .collect();
    Ok(json!({"assets": assets, "open_requests": pending}))
}

/// The one import `params` (`asset_id`, `request_id` or `job_id`) names.
fn find_import(journal: &JournalData, params: &Value) -> Result<ImportRecord> {
    let (asset_id, request_id, job_id) = (
        params["asset_id"].as_str(),
        params["request_id"].as_str(),
        params["job_id"].as_str(),
    );
    if asset_id.is_none() && request_id.is_none() && job_id.is_none() {
        return Err(Error::bad(
            "missing param: asset_id (or request_id / job_id)",
        ));
    }
    journal
        .find_import(asset_id, request_id, job_id)
        .cloned()
        .ok_or_else(|| Error::new("not_found", "no imported asset matches"))
}

/// The import `selection` (asset id or content hash) names as a music bed, with its file present.
/// `library` is the host's name for the place a missing file is relinked.
pub fn find_music(dir: &Path, selection: &str, library: &str) -> Result<ImportRecord> {
    let journal = Journal::open(dir)
        .read()
        .map_err(|e| Error::bad(format!("music: cannot read the asset library: {e}")))?;
    let rec = journal.find_asset(selection).ok_or_else(|| {
        Error::bad(format!(
            "music: {selection:?} is not in the asset library; import or generate it first"
        ))
    })?;
    if !rec.media_path.is_file() {
        return Err(Error::bad(format!(
            "music: {} is missing; relink or regenerate it in {library}",
            rec.media_rel
        )));
    }
    Ok(rec.clone())
}

/// Lays `rec` as the music bed from the start of the programme, as clip `clip_id` at
/// `defaults.gain_db`.
pub fn place_music(
    project: &mut Project,
    tools: &MediaTools,
    rec: &ImportRecord,
    tracks: Tracks<'_>,
    defaults: Defaults,
    clip_id: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<Vec<Value>> {
    let args = PlaceArgs {
        mode: PlaceMode::Music,
        clip_id: clip_id.to_string(),
        still_s: defaults.still_s,
        start_s: Some(0.0),
        end_s: None,
        link_clip: None,
        duck_db: defaults.duck_db,
        gain_db: defaults.gain_db,
    };
    let bed = Asset {
        media_rel: &rec.media_rel,
        blake3: &rec.blake3,
        still: false,
        voice: false,
    };
    place::place(project, tools, tracks, &bed, &args, cancel)
        .map_err(|e| Error::bad(format!("music: {e}")))
}

/// The record's kind, or what its media says when it has none.
fn kind_of(rec: &ImportRecord) -> MediaKind {
    rec.kind.unwrap_or_else(|| {
        if rec.media["kind"].as_str() == Some("voice") || rec.mime.starts_with("audio/") {
            MediaKind::Voice
        } else {
            MediaKind::Video
        }
    })
}

/// Places an imported asset. `params`: `{dir, asset_id|.., mode, start_s?, end_s?, link_clip?,
/// duck_db?, gain_db?, still_s?}`. Idempotent: the clip id derives from the asset and mode.
pub fn assets_place(
    host: &Host<'_>,
    params: &Value,
    dry_run: bool,
    cancel: &Arc<AtomicBool>,
) -> Result<Value> {
    let dir = params["dir"]
        .as_str()
        .ok_or_else(|| Error::bad("missing param: dir"))?;
    let mode = PlaceMode::parse(
        params["mode"]
            .as_str()
            .ok_or_else(|| Error::bad("missing param: mode"))?,
    )?;
    let journal = Journal::open(Path::new(dir)).read()?;
    let rec = find_import(&journal, params)?;
    if dry_run {
        return Ok(json!({"dry_run": true, "would": {"command": "assets.place",
            "asset_id": rec.asset_id, "mode": mode.as_str(),
            "start_s": params["start_s"], "end_s": params["end_s"],
            "file_exists": rec.media_path.is_file()}}));
    }
    if !rec.media_path.is_file() {
        return Err(Error::new(
            "asset_missing",
            format!(
                "{} is missing; relink or regenerate it before placing",
                rec.media_rel
            ),
        ));
    }
    let tools = (host.tools)()?;
    let mut project = Project::open(Path::new(dir), Access::Write)?;
    let d = host.defaults;
    let args = PlaceArgs {
        mode,
        clip_id: format!("plc-{}-{}", clip_key(&rec), mode.as_str()),
        still_s: params["still_s"].as_f64().unwrap_or(d.still_s),
        start_s: params["start_s"].as_f64(),
        end_s: params["end_s"].as_f64(),
        link_clip: params["link_clip"].as_str().map(String::from),
        duck_db: params["duck_db"].as_f64().unwrap_or(d.duck_db),
        gain_db: params["gain_db"].as_f64().unwrap_or(d.gain_db),
    };
    let placed = place::place(
        &mut project,
        &tools,
        host.tracks,
        &asset(&rec, kind_of(&rec)),
        &args,
        cancel,
    )?;
    Ok(
        json!({"status": "placed", "asset_id": rec.asset_id, "placed": placed,
        "revision": project.revision_summary()}),
    )
}

/// The `detect` of [`cover_silence`] over the render QA silence probe: `file`'s silences as
/// `(start_ms, end_ms)`. A missing tool or a failed probe is `bad_input`.
pub fn source_silences(
    tools: &MediaTools,
    file: &Path,
    noise_db: f64,
    min_silence_ms: i64,
    duration_ms: i64,
) -> Result<Vec<(i64, i64)>> {
    let failed = |message: String| Error::new("bad_input", message);
    let qa = QaTools::new(tools.ffmpeg.clone(), tools.ffprobe.clone())
        .map_err(|e| failed(e.to_string()))?;
    let (silences, _) = detect_audio(&qa, file, noise_db, min_silence_ms, duration_ms)
        .map_err(|e| failed(e.to_string()))?;
    Ok(silences.iter().map(|s| (s.start_ms, s.end_ms)).collect())
}

/// Covers the video track's source silences with library B-roll, keeping programme audio and
/// captions. `params`: `{dir, asset_ids, min_silence_ms?, noise_db?}`. `detect(tools, file,
/// noise_db, min_silence_ms, duration_ms)` returns a file's silences as `(start_ms, end_ms)`.
pub fn cover_silence(
    host: &Host<'_>,
    params: &Value,
    dry_run: bool,
    cancel: &Arc<AtomicBool>,
    detect: impl Fn(&MediaTools, &Path, f64, i64, i64) -> Result<Vec<(i64, i64)>>,
) -> Result<Value> {
    let dir = params["dir"]
        .as_str()
        .ok_or_else(|| Error::bad("missing param: dir"))?;
    let asset_ids = params["asset_ids"]
        .as_array()
        .filter(|ids| !ids.is_empty())
        .ok_or_else(|| Error::bad("asset_ids must be a nonempty array"))?;
    let min_silence_ms = match params.get("min_silence_ms") {
        None => 1000,
        Some(v) => v
            .as_i64()
            .filter(|ms| *ms > 0)
            .ok_or_else(|| Error::bad("min_silence_ms must be a positive integer"))?,
    };
    let noise_db = match params.get("noise_db") {
        None => -40.0,
        Some(v) => v
            .as_f64()
            .filter(|db| db.is_finite() && *db <= 0.0)
            .ok_or_else(|| Error::bad("noise_db must be a finite nonpositive number"))?,
    };
    let journal = Journal::open(Path::new(dir)).read()?;
    let mut assets = Vec::new();
    for id in asset_ids {
        let id = id
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| Error::bad("asset_ids must contain nonempty strings"))?;
        let rec = find_import(&journal, &json!({"asset_id": id}))?;
        let kind = kind_of(&rec);
        if matches!(kind, MediaKind::Voice | MediaKind::Music | MediaKind::Sfx)
            || rec.mime.starts_with("audio/")
        {
            return Err(Error::bad(format!("asset {id} has no B-roll picture")));
        }
        if !rec.media_path.is_file() {
            return Err(Error::new(
                "asset_missing",
                format!("{} is missing", rec.media_rel),
            ));
        }
        let (hash, bytes) = hash_file(&rec.media_path)?;
        if hash.to_string() != rec.blake3 || bytes != rec.bytes {
            return Err(Error::bad("asset bytes differ from registered import"));
        }
        assets.push((rec, kind));
    }
    let cancelled = || Error::new("cancelled", "silence coverage cancelled");
    let tools = (host.tools)()?;
    let mut project = Project::open(
        Path::new(dir),
        if dry_run { Access::Read } else { Access::Write },
    )?;
    let windows =
        place::silence_windows(&project, host.tracks.video, cancel, |file, duration_ms| {
            detect(&tools, file, noise_db, min_silence_ms, duration_ms)
        })?
        .ok_or_else(cancelled)?;
    let fps = project.timeline().fps;
    let d = host.defaults;
    let mut placed = Vec::new();
    for (index, window) in windows.into_iter().enumerate() {
        if project
            .timeline()
            .find_video_clip(&window.clip_id)
            .is_some()
        {
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        let (rec, kind) = &assets[index % assets.len()];
        let start_s = window.start_frame as f64 * f64::from(fps.den) / f64::from(fps.num);
        let end_s = window.end_frame as f64 * f64::from(fps.den) / f64::from(fps.num);
        if dry_run {
            placed.push(json!({"clip": window.clip_id, "asset_id": rec.asset_id,
                "start_s": start_s, "end_s": end_s}));
            continue;
        }
        placed.extend(place::place(
            &mut project,
            &tools,
            host.tracks,
            &asset(rec, *kind),
            &PlaceArgs {
                mode: PlaceMode::Broll,
                clip_id: window.clip_id,
                still_s: end_s - start_s,
                start_s: Some(start_s),
                end_s: Some(end_s),
                link_clip: None,
                duck_db: d.duck_db,
                gain_db: d.gain_db,
            },
            cancel,
        )?);
    }
    if dry_run {
        return Ok(
            json!({"dry_run": true, "would": {"command": "broll.cover_silence", "placed": placed}}),
        );
    }
    Ok(json!({"status": "placed", "placed": placed, "revision": project.revision_summary()}))
}

/// Recovers a missing imported file: re-fetched from the engine's library, else the answer says
/// `regenerate`. A file that is there is re-verified. `params`: `{dir, asset_id|..}`. A dry run
/// contacts nothing and writes nothing.
pub fn assets_relink(host: &Host<'_>, params: &Value, dry_run: bool) -> Result<Value> {
    let dir = params["dir"]
        .as_str()
        .ok_or_else(|| Error::bad("missing param: dir"))?;
    if dry_run {
        let project = Project::open(Path::new(dir), Access::Read)?;
        let rec = find_import(&Journal::open(&project.dir).read()?, params)?;
        if rec.media_path.is_file() {
            let (hash, bytes) = hash_file(&rec.media_path)
                .map_err(|e| Error::bad(format!("reading asset: {e}")))?;
            if bytes != rec.bytes || hash.to_string() != rec.blake3 {
                return Err(Error::bad("asset bytes differ from registered import"));
            }
        }
        return Ok(json!({"dry_run":true,"would":{"command":"assets.relink",
            "asset_id":rec.asset_id,"refetch":!rec.media_path.is_file()}}));
    }
    let mut rec = find_import(&Journal::open(Path::new(dir)).read()?, params)?;
    let refetch = !rec.media_path.is_file();
    if refetch {
        let engine = (host.engine)()?;
        rec = host
            .quiet(Path::new(dir), &engine)
            .refetch(&rec)
            .map_err(|e| match &e {
                ClientError::ResultCleaned { .. } | ClientError::SourceMissing { .. } => {
                    Error::new(
                        "regenerate",
                        format!(
                            "{} no longer holds this result ({e}); regenerate the asset",
                            host.engine_name
                        ),
                    )
                }
                _ => e.into(),
            })?;
        if !rec.media_path.is_file() {
            return Err(Error::new(
                "regenerate",
                "asset could not be re-fetched; regenerate it",
            ));
        }
    }
    let tools = (host.tools)()?;
    let mut project = Project::open(Path::new(dir), Access::Write)?;
    // Registration re-verifies the hash before the asset is reported usable.
    let info = register_in_place(&mut project, &tools, &rec.media_rel, Some(&rec.blake3))?.info;
    Ok(
        json!({"status": if refetch { "relinked" } else { "verified" }, "asset_id": rec.asset_id,
        "source": source_json(&info)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silence_probe_without_its_tools_is_bad_input() {
        let tmp = tempfile::tempdir().unwrap();
        let tools = MediaTools {
            ffmpeg: tmp.path().join("ffmpeg"),
            ffprobe: tmp.path().join("ffprobe"),
        };
        let error = source_silences(&tools, tmp.path(), -30.0, 500, 1000).unwrap_err();
        assert_eq!(error.code("demo"), "bad_input");
        assert!(error.to_string().contains("ffmpeg"), "{error}");
    }
}
