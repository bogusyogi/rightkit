//! `variants.create`, `variants.list`, `variants.promote` and `variants.compare`: the named cut variants of a
//! project's sources.

use std::path::Path;

use rightkit_video_project::engine::{bad, find_source, load_envelope, load_transcript};
use rightkit_video_project::{Access, Project, ProjectError};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::variants::{
    compare_variants, create_preset_variants, list_variants, load_variant, promote_variant,
    save_variant,
};

/// `variants.create {dir, source, overwrite?}`. Each variant keeps the project's external
/// microphone attachments. One that cannot be saved is reported on its own entry; the others are
/// still saved. A dry run builds the variants and saves none.
pub fn m_variants_create(dir: &Path, params: &Value, dry_run: bool) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        source: String,
        overwrite: Option<bool>,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?.clone();
    let t = load_transcript(&p, record.id.as_str())?;
    let info = p.timeline().source(&record.id).cloned().ok_or_else(|| {
        bad("source is registered in project meta but not on the timeline; add it first")
    })?;
    let envelope = load_envelope(&p, record.id.as_str());
    let mut variants = create_preset_variants(&info, &t, envelope.as_deref(), p.meta.fps)
        .map_err(|e| bad(e.to_string()))?;
    for variant in &mut variants {
        super::mic::inherit_attachments(p.timeline(), &mut variant.store)?;
        variant.provenance.timeline_blake3 = variant.store.head_hash();
    }
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {"command": "variants.create", "source": record.id.as_str()},
            "variants": variants.iter().map(|v| v.name.clone()).collect::<Vec<_>>(),
        }));
    }
    let mut saved = Vec::new();
    for v in &variants {
        match save_variant(dir, v, q.overwrite.unwrap_or(false)) {
            Ok(path) => saved.push(json!({"name": v.name, "dir": path.display().to_string()})),
            Err(e) => saved.push(json!({"name": v.name, "error": e.to_string()})),
        }
    }
    Ok(json!({"status": "created", "variants": saved}))
}

/// `variants.list {dir}`. A variant that cannot be loaded is reported on its own entry.
pub fn m_variants_list(dir: &Path) -> Result<Value, ProjectError> {
    let names = list_variants(dir).map_err(|e| bad(e.to_string()))?;
    let mut out = Vec::new();
    for n in names {
        match load_variant(dir, &n) {
            Ok(v) => out.push(json!({
                "name": v.name,
                "provenance": v.provenance,
                "edited": v.is_edited(),
                "output_frames": v.plan.time_map().output_frames(),
            })),
            Err(e) => out.push(json!({"name": n, "error": e.to_string()})),
        }
    }
    Ok(json!({"variants": out}))
}

/// `variants.promote {dir, name}`: the variant becomes the project timeline. A dry run opens the
/// project read-only and saves nothing.
pub fn m_variants_promote(
    dir: &Path,
    params: &Value,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        name: String,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let v = load_variant(dir, &q.name).map_err(|e| bad(e.to_string()))?;
    let mut p = Project::open(dir, if dry_run { Access::Read } else { Access::Write })?;
    let promo = promote_variant(&mut p.store, &v).map_err(|e| bad(e.to_string()))?;
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {
                "command": "variants.promote",
                "variant": q.name,
                "promotion": {
                    "variant": promo.variant,
                    "removed_video_clips": promo.removed_video_clips,
                    "removed_audio_clips": promo.removed_audio_clips,
                    "titles_kept": promo.titles_kept,
                },
            },
        }));
    }
    p.save_timeline()?;
    Ok(json!({
        "status": "promoted",
        "variant": q.name,
        "revision": p.revision_summary(),
        "promotion": {
            "variant": promo.variant,
            "removed_video_clips": promo.removed_video_clips,
            "removed_audio_clips": promo.removed_audio_clips,
            "titles_kept": promo.titles_kept,
        },
    }))
}

/// `variants.compare {dir, a, b, source}`: the word-locked comparison of two variants against the
/// source's transcript.
pub fn m_variants_compare(dir: &Path, params: &Value) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        a: String,
        b: String,
        source: String,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?.clone();
    let t = load_transcript(&p, record.id.as_str())?;
    let a = load_variant(dir, &q.a).map_err(|e| bad(e.to_string()))?;
    let b = load_variant(dir, &q.b).map_err(|e| bad(e.to_string()))?;
    let (report, _seek) = compare_variants(&a, &b, &t).map_err(|e| bad(e.to_string()))?;
    Ok(json!({"report": report}))
}
