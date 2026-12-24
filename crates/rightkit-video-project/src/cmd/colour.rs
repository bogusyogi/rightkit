//! `colour.get`, `colour.set`, `colour.scopes` and `colour.chain`.
//!
//! A grade ([`rightkit_color::Grade`]: curves, lift/gamma/gain wheels, HSL secondaries, global
//! saturation) lives in the project's `settings.json`: `grade` is project-wide and
//! `grade_by_source` maps a source id to its own grade, which wins outright (no merging).
//! [`Finishing::filters`] reads both and applies the grade inside each source's `video_pre` chain,
//! so every render path delivers it.
//!
//! * `colour.get {dir}`: `{grade, by_source}` as stored.
//! * `colour.set {dir, source?, grade, dry_run?}`: validates, clamps and stores the grade through
//!   the same settings store `settings.set` uses; `grade: null` removes it.
//! * `colour.scopes {dir, source, at_ms?, graded?, width?}`: one frame of the source through the
//!   same chain a render would use, as a luma waveform and a vectorscope PNG plus signalstats.
//! * `colour.chain {dir}`: `{sources: {<id>: {filter, signature}}}`, the per-source chain a render
//!   applies before composition, for the editor preview to decode through. `signature` is a
//!   BLAKE3 of the chain and of any generated `.cube` it names, so a changed grade changes it.
//!   The chain is saved for [`saved_chain`] in the application's data folder, never in the project.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_cache::{Config as CacheConfig, DiskCache, Key as CacheKey, PutOutcome};
use rightkit_color::{BuildEnv, Grade, ScopeRequest, ScopeStats};
use rightkit_engine_host::env::Env;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::engine::{
    bad, find_source, io_err, media_tools, open_settings, settings_object, settings_path,
    thumb_cache_root,
};
use crate::finishing::{parse_stored_grade, saved_chain_location, Finishing, OneSource};
use crate::source::verify_record;
use crate::{Access, Project, ProjectError};

/// Serve method names handled here.
pub const METHODS: &[&str] = &["colour.get", "colour.set", "colour.scopes", "colour.chain"];

const SCOPE_STALE_TMP_AFTER: Duration = Duration::from_secs(10 * 60);

/// Serve entry: `Some(result)` when `method` belongs to this module. `cache_max_bytes` caps the
/// scope frames (which share the thumbnail cache, so they count against its cap and
/// `storage.clear`) and the saved chain.
pub fn handle_method(
    method: &str,
    params: &Value,
    env: &Env,
    dry_run: bool,
    finishing: &Finishing,
    cache_max_bytes: u64,
) -> Option<Result<Value, ProjectError>> {
    if !METHODS.contains(&method) {
        return None;
    }
    let dry_run = dry_run || params["dry_run"].as_bool().unwrap_or(false);
    let dir = match params.get("dir").and_then(Value::as_str) {
        Some(d) => PathBuf::from(d),
        None => return Some(Err(bad("missing param: dir"))),
    };
    Some(match method {
        "colour.get" => m_colour_get(&dir, env),
        "colour.set" => m_colour_set(&dir, params, env, dry_run),
        "colour.scopes" => m_colour_scopes(&dir, params, env, dry_run, finishing, cache_max_bytes),
        "colour.chain" => m_colour_chain(&dir, env, dry_run, finishing, cache_max_bytes),
        other => Err(bad(format!("unknown method {other}"))),
    })
}

/// A one-key settings patch.
fn patch_of(key: &str, value: &Value) -> Value {
    let mut m = Map::new();
    m.insert(key.to_string(), value.clone());
    Value::Object(m)
}

fn grade_json(g: &Grade) -> Result<Value, ProjectError> {
    serde_json::to_value(g).map_err(|e| bad(format!("serialising grade: {e}")))
}

fn m_colour_get(dir: &Path, env: &Env) -> Result<Value, ProjectError> {
    Project::open(dir, Access::Read)?;
    let settings = settings_object(&settings_path(env, Some(dir))?)?;
    let grade = match settings.get("grade") {
        Some(v) => parse_stored_grade("grade", v)?,
        None => None,
    };
    let mut by_source = Map::new();
    match settings.get("grade_by_source") {
        None | Some(Value::Null) => {}
        Some(Value::Object(m)) => {
            for (id, v) in m {
                if let Some(g) = parse_stored_grade(&format!("grade_by_source[{id}]"), v)? {
                    by_source.insert(id.clone(), grade_json(&g)?);
                }
            }
        }
        Some(_) => return Err(bad("settings key grade_by_source must be an object")),
    }
    // Whether this computer can convert HDR sources to SDR; false when it cannot be probed.
    let hdr_to_sdr = media_tools(env)
        .ok()
        .and_then(|t| rightkit_color::FilterCapabilities::probe_cached(&t.ffmpeg).ok())
        .is_some_and(|c| c.hdr_to_sdr_available());
    Ok(json!({
        "grade": grade.as_ref().map(grade_json).transpose()?,
        "by_source": by_source,
        "capabilities": {"hdr_to_sdr": hdr_to_sdr},
    }))
}

/// The top-level settings key a grade write changes and its new value (`None` = the key goes
/// away), computed from `current`. `source` selects `grade_by_source[source]`; otherwise `grade`.
fn next_grade_value(
    current: &Map<String, Value>,
    source: Option<&str>,
    stored: Option<&Value>,
) -> Result<(&'static str, Option<Value>), String> {
    match source {
        None => Ok(("grade", stored.cloned())),
        Some(id) => {
            let mut by_source = match current.get("grade_by_source") {
                None | Some(Value::Null) => Map::new(),
                Some(Value::Object(m)) => m.clone(),
                Some(_) => return Err("settings key grade_by_source must be an object".into()),
            };
            match stored {
                Some(g) => {
                    by_source.insert(id.to_string(), g.clone());
                }
                None => {
                    by_source.remove(id);
                }
            }
            Ok((
                "grade_by_source",
                (!by_source.is_empty()).then_some(Value::Object(by_source)),
            ))
        }
    }
}

/// The settings document a grade write WOULD leave, from the store's cached read. Nothing is
/// written, locked or created (both owner dry runs take no lock).
fn grade_dry_run_document(
    store: &rightkit_app_settings::Store<Map<String, Value>>,
    source: Option<&str>,
    stored: Option<&Value>,
) -> Result<Map<String, Value>, rightkit_app_settings::Error> {
    let current = store.get();
    let (key, value) = next_grade_value(&current, source, stored)
        .map_err(rightkit_app_settings::Error::Invalid)?;
    let held = current.get(key).is_some_and(|v| !v.is_null());
    Ok(match (&value, held) {
        (Some(v), _) => store.patch_dry_run(&patch_of(key, v), None)?.document,
        (None, true) => store.remove_keys_dry_run(&[key])?.document,
        (None, false) => current,
    })
}

/// The merge and the removal both run inside the store's own transaction, on the settings read
/// under the lock, so a concurrent writer of another key (or of another source's grade) is never
/// overwritten by a stale read.
fn apply_grade_write(
    store: &rightkit_app_settings::Store<Map<String, Value>>,
    source: Option<&str>,
    stored: Option<&Value>,
) -> Result<(), rightkit_app_settings::Error> {
    store.update(|doc| {
        let (key, value) =
            next_grade_value(doc, source, stored).map_err(rightkit_app_settings::Error::Invalid)?;
        match value {
            Some(v) => {
                doc.insert(key.to_string(), v);
            }
            None => {
                doc.remove(key);
            }
        }
        Ok(())
    })
}

fn m_colour_set(
    dir: &Path,
    params: &Value,
    env: &Env,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    let raw = params
        .get("grade")
        .ok_or_else(|| bad("missing param: grade (a grade object, or null to remove it)"))?;
    let grade = if raw.is_null() {
        None
    } else {
        let g: Grade =
            serde_json::from_value(raw.clone()).map_err(|e| bad(format!("invalid grade: {e}")))?;
        g.validate()
            .map_err(|e| bad(format!("invalid grade: {e}")))?;
        Some(g.clamped())
    };
    let stored = grade.as_ref().map(grade_json).transpose()?;
    let p = Project::open(dir, Access::Read)?;
    let source = match params.get("source") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(find_source(&p, s)?.id.as_str().to_string()),
        Some(_) => return Err(bad("source must be a source id or name")),
    };
    let path = settings_path(env, Some(dir))?;
    let store = open_settings(&path, true)?;
    let failed = |e: rightkit_app_settings::Error| bad(format!("{}: {e}", path.display()));

    if dry_run {
        // Nothing is written: both dry runs take no lock and create nothing.
        let document =
            grade_dry_run_document(&store, source.as_deref(), stored.as_ref()).map_err(failed)?;
        return Ok(json!({
            "dry_run": true,
            "would": {
                "command": "colour.set",
                "scope": if source.is_some() { "source" } else { "project" },
                "source": source,
                "grade": stored,
                "path": path.display().to_string(),
            },
            "settings": Value::Object(document),
        }));
    }
    apply_grade_write(&store, source.as_deref(), stored.as_ref()).map_err(failed)?;
    let mut reply = json!({
        "status": "saved",
        "scope": if source.is_some() { "source" } else { "project" },
        "grade": stored,
    });
    if let Some(id) = source {
        reply["source"] = json!(id);
    }
    Ok(reply)
}

fn m_colour_scopes(
    dir: &Path,
    params: &Value,
    env: &Env,
    dry_run: bool,
    finishing: &Finishing,
    cache_max_bytes: u64,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        /// Source id or file name.
        source: String,
        /// One frame at this time; default 20% into the source, as `media.thumbnail`.
        at_ms: Option<i64>,
        /// Through the colour chain a render would use (default), or only SDR normalisation.
        graded: Option<bool>,
        /// Output width in px of both scopes; default 512.
        width: Option<u32>,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    // Even, because the scopes are 4:2:0.
    let width = q.width.unwrap_or(512).clamp(64, 1920) & !1;
    let graded = q.graded.unwrap_or(true);
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?.clone();
    let info = p.timeline().source(&record.id);
    if info.is_some_and(|i| i.video.is_none()) {
        return Err(bad(format!("source {:?} has no video", record.name)));
    }
    let duration_ms = info.map_or(0, |i| i.duration.to_units(1000));
    let at_ms = q.at_ms.unwrap_or(duration_ms / 5);
    if at_ms < 0 {
        return Err(bad("at_ms must be >= 0"));
    }
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {
                "command": "colour.scopes",
                "source": record.id.as_str(),
                "at_ms": at_ms,
                "graded": graded,
                "width": width,
            },
        }));
    }
    let tools = media_tools(env)?;
    // The chain a render would use for this source: the same code as `render`'s finishing.
    let post = finishing.filters(
        env,
        &p,
        &tools,
        p.timeline(),
        BuildEnv::new(&dir.join("renders").join(".color")),
        Some(OneSource {
            source: &record.id,
            graded,
        }),
    )?;
    let chain = post
        .video_pre
        .get(&record.id)
        .map(|c| c.join(","))
        .unwrap_or_else(|| "null".to_string());

    // Keyed by source, time, width, graded and a hash of the chain, so a changed grade (or a
    // changed LUT, whose file name carries its content hash) is never served stale.
    let hash = rightkit_fs::digest::blake3_bytes(chain.as_bytes());
    let key = |kind: &str| {
        let at = at_ms.to_string();
        let w = width.to_string();
        CacheKey::grouped(
            &[record.id.as_str()],
            &[
                "scope",
                kind,
                at.as_str(),
                w.as_str(),
                if graded { "graded" } else { "plain" },
                &hash.as_str()[..16],
            ],
        )
    };
    let (wave_key, vec_key, stats_key) = (key("waveform"), key("vectorscope"), key("stats"));
    let cache_root = thumb_cache_root(&p.dir);
    let cache = DiskCache::open(
        &cache_root,
        CacheConfig::new(cache_max_bytes).stale_tmp_after(SCOPE_STALE_TMP_AFTER),
    )
    .map_err(io_err(format!("opening {}", cache_root.display())))?;

    let cached = cached_scopes(&cache, &wave_key, &vec_key, &stats_key);
    let (waveform, vectorscope, stats) = match cached {
        Some(hit) => hit,
        None => {
            let media = verify_record(&p, &record)?;
            let reserving = || io_err(format!("reserving a scope in {}", cache_root.display()));
            let wave = cache.reserve_path(&wave_key, "png").map_err(reserving())?;
            let vect = cache.reserve_path(&vec_key, "png").map_err(reserving())?;
            let stats = rightkit_color::render_scopes(
                &tools.ffmpeg,
                &ScopeRequest {
                    media: &media,
                    at_ms,
                    width,
                    chain: &chain,
                    waveform: wave.path(),
                    vectorscope: vect.path(),
                },
            )
            .map_err(|e| bad(e.to_string()))?
            .ok_or_else(|| bad(format!("no frame at {at_ms} ms in {}", media.display())))?;
            stored(&cache_root, "waveform", wave.commit())?;
            stored(&cache_root, "vectorscope", vect.commit())?;
            let bytes = serde_json::to_vec(&stats)
                .map_err(|e| bad(format!("serialising scope stats: {e}")))?;
            stored(&cache_root, "scope stats", cache.put(&stats_key, &bytes))?;
            let missing = || {
                ProjectError::io(
                    format!("storing a scope in {}", cache_root.display()),
                    std::io::Error::other("entry missing after commit"),
                )
            };
            (
                cache.get_path(&wave_key).ok_or_else(missing)?,
                cache.get_path(&vec_key).ok_or_else(missing)?,
                stats,
            )
        }
    };
    Ok(json!({
        "status": "ok",
        "at_ms": at_ms,
        "graded": graded,
        "waveform": waveform.display().to_string(),
        "vectorscope": vectorscope.display().to_string(),
        "stats": stats,
        "clipped": {
            "low": stats.clipped_low(),
            "high": stats.clipped_high(),
        },
    }))
}

/// `colour.chain`: the chain [`Finishing::filters`] builds for each source, exactly as a render
/// applies it. Sources the chain does not touch (no video, or colour finishing switched off) get
/// an empty filter. Generated LUTs are written under `renders/.color` and are content-addressed by
/// file name, so a chain never points at a file whose content has since changed.
///
/// Finishing samples frames (10 s of each source) when a preset is `auto` or shots are matched, so
/// on those projects this call takes as long as `colour.scopes` does.
fn m_colour_chain(
    dir: &Path,
    env: &Env,
    dry_run: bool,
    finishing: &Finishing,
    cache_max_bytes: u64,
) -> Result<Value, ProjectError> {
    let p = Project::open(dir, Access::Read)?;
    if dry_run {
        return Ok(json!({"dry_run": true, "would": {"command": "colour.chain"}}));
    }
    let tools = media_tools(env)?;
    let post = finishing.filters(
        env,
        &p,
        &tools,
        p.timeline(),
        BuildEnv::new(&dir.join("renders").join(".color")),
        None,
    )?;
    let mut sources = Map::new();
    for info in &p.timeline().sources {
        if info.video.is_none() {
            continue;
        }
        let filter = post
            .video_pre
            .get(&info.id)
            .map(|c| c.join(","))
            .unwrap_or_default();
        let mut hasher = rightkit_fs::digest::Blake3Hasher::new();
        hasher.update(filter.as_bytes());
        for file in rightkit_color::filter_files(&filter) {
            let bytes =
                std::fs::read(&file).map_err(io_err(format!("reading {}", file.display())))?;
            hasher.update(&bytes);
        }
        sources.insert(
            info.id.as_str().to_string(),
            json!({"filter": filter, "signature": hasher.finalize()}),
        );
    }
    // Thumbnails read this back, so a strip shows the grade without sampling frames itself.
    let saved = json!({"key": chain_key(&p, env, finishing)?, "sources": sources});
    let mut bytes =
        serde_json::to_vec(&saved).map_err(|e| bad(format!("serialising the chain: {e}")))?;
    bytes.push(b'\n');
    let (root, slot) = chain_store(&p, env)?;
    let cache = DiskCache::open(&root, CacheConfig::new(cache_max_bytes))
        .map_err(io_err(format!("opening {}", root.display())))?;
    match cache
        .put(&slot, &bytes)
        .map_err(io_err(format!("writing {}", root.display())))?
    {
        PutOutcome::Stored => {}
        PutOutcome::TooLarge => return Err(bad("colour chain is larger than the cache allows")),
    }
    Ok(json!({"sources": saved["sources"]}))
}

/// The cache of saved chains and this project's key in it: see [`saved_chain_location`].
fn chain_store(p: &Project, env: &Env) -> Result<(PathBuf, CacheKey), ProjectError> {
    let app_cache = env.app_root.path("cache").map_err(|e| bad(e.to_string()))?;
    let (root, project) = saved_chain_location(&app_cache, &p.dir);
    Ok((root, CacheKey::new(&["colour-chain", project.as_str()])))
}

/// What the saved chain depends on: the finishing settings in force and the placed sources.
fn chain_key(p: &Project, env: &Env, finishing: &Finishing) -> Result<String, ProjectError> {
    let settings = Value::Object(finishing.settings(env, &p.dir)?);
    let mut hasher = rightkit_fs::digest::Blake3Hasher::new();
    hasher.update(settings.to_string().as_bytes());
    for track in &p.timeline().video_tracks {
        for clip in &track.clips {
            hasher.update(clip.source.as_str().as_bytes());
            hasher.update(b"\n");
        }
    }
    Ok(hasher.finalize())
}

/// The filter and signature `colour.chain` last saved for `source`, when the settings and placed
/// sources are still the ones it was built from. `None` means "show the frame ungraded".
pub fn saved_chain(
    p: &Project,
    env: &Env,
    finishing: &Finishing,
    source: &str,
) -> Option<(String, String)> {
    let (root, slot) = chain_store(p, env).ok()?;
    let cache = DiskCache::open_read_only(root).ok()?;
    let bytes = cache.get(&slot)?;
    let saved: Value = serde_json::from_slice(&bytes).ok()?;
    if saved["key"].as_str()? != chain_key(p, env, finishing).ok()? {
        return None;
    }
    let entry = saved["sources"].get(source)?;
    let filter = entry["filter"].as_str()?;
    if filter.is_empty() {
        return None;
    }
    Some((filter.to_string(), entry["signature"].as_str()?.to_string()))
}

/// A complete cache hit (both images and the stats), else `None`.
fn cached_scopes(
    cache: &DiskCache,
    wave: &CacheKey,
    vect: &CacheKey,
    stats: &CacheKey,
) -> Option<(PathBuf, PathBuf, ScopeStats)> {
    let stats: ScopeStats = serde_json::from_slice(&cache.get(stats)?).ok()?;
    Some((cache.get_path(wave)?, cache.get_path(vect)?, stats))
}

fn stored(
    root: &Path,
    what: &str,
    outcome: std::io::Result<PutOutcome>,
) -> Result<(), ProjectError> {
    match outcome.map_err(io_err(format!("storing a scope in {}", root.display())))? {
        PutOutcome::Stored => Ok(()),
        PutOutcome::TooLarge => Err(bad(format!("{what} is larger than the scope cache allows"))),
    }
}
