//! `captions.sets.save` / `list` / `export`: the per-language caption sets of a project.

use std::path::{Path, PathBuf};

use rightkit_captions::sets::{validate_language, CaptionSet};
use rightkit_captions::{to_srt, to_vtt, Newline};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{safe_stem, write_text};
use crate::engine::bad;
use crate::{Access, Project, ProjectError};

fn sets_dir(dir: &Path) -> PathBuf {
    dir.join("analysis").join("caption-sets")
}

fn set_path(dir: &Path, language: &str) -> PathBuf {
    sets_dir(dir).join(format!("{language}.json"))
}

fn read_set(dir: &Path, language: &str) -> Result<CaptionSet, ProjectError> {
    validate_language(language).map_err(bad)?;
    let path = set_path(dir, language);
    let bytes = std::fs::read(&path)
        .map_err(|e| ProjectError::io(format!("reading caption set {}", path.display()), e))?;
    let set: CaptionSet = serde_json::from_slice(&bytes)
        .map_err(|e| bad(format!("invalid caption set {}: {e}", path.display())))?;
    set.validate().map_err(bad)?;
    if set.language != language {
        return Err(bad(format!(
            "caption set {} has a different language",
            path.display()
        )));
    }
    Ok(set)
}

pub fn m_sets_save(dir: &Path, params: &Value, dry: bool) -> Result<Value, ProjectError> {
    let set: CaptionSet =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    set.validate().map_err(bad)?;
    let _project = Project::open(dir, if dry { Access::Read } else { Access::Write })?;
    let path = set_path(dir, &set.language);
    if dry {
        return Ok(json!({
            "dry_run": true,
            "would": {"command": "captions.sets.save", "path": path},
            "language": set.language,
            "cues": set.cues.len(),
        }));
    }
    let bytes = serde_json::to_vec_pretty(&set)
        .map_err(|e| bad(format!("serializing caption set: {e}")))?;
    write_text(&path, &bytes)?;
    Ok(json!({"status": "saved", "path": path, "language": set.language, "cues": set.cues.len()}))
}

pub fn m_sets_list(dir: &Path) -> Result<Value, ProjectError> {
    let _project = Project::open(dir, Access::Read)?;
    let folder = sets_dir(dir);
    let entries = match std::fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(json!({"sets": []})),
        Err(e) => return Err(ProjectError::io(format!("listing {}", folder.display()), e)),
    };
    let mut languages = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|e| ProjectError::io(format!("listing {}", folder.display()), e))?
            .path();
        if path.extension().is_some_and(|ext| ext == "json") {
            if let Some(language) = path.file_stem().and_then(|s| s.to_str()) {
                validate_language(language).map_err(bad)?;
                languages.push(language.to_string());
            }
        }
    }
    languages.sort();
    let mut sets = Vec::new();
    for language in languages {
        let set = read_set(dir, &language)?;
        sets.push(
            json!({"language": language, "cues": set.cues.len(), "path": set_path(dir, &language)}),
        );
    }
    Ok(json!({"sets": sets}))
}

pub fn m_sets_export(dir: &Path, params: &Value, dry: bool) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        language: String,
        format: String,
        out: Option<String>,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let _project = Project::open(dir, if dry { Access::Read } else { Access::Write })?;
    let set = read_set(dir, &q.language)?;
    let cues = set.export_cues();
    let text = match q.format.as_str() {
        "srt" => to_srt(&cues, Newline::Lf),
        "vtt" => to_vtt(&cues, Newline::Lf),
        other => return Err(bad(format!("unknown caption format {other:?}: srt or vtt"))),
    };
    let stem = q.out.unwrap_or_else(|| format!("captions-{}", q.language));
    if stem.is_empty() {
        return Err(bad("out must be a nonempty filename stem"));
    }
    let path = dir
        .join("renders")
        .join(format!("{}.{}", safe_stem(&stem), q.format));
    if dry {
        return Ok(json!({
            "dry_run": true,
            "would": {"command": "captions.sets.export", "path": path},
            "language": q.language,
            "format": q.format,
            "cues": cues.len(),
        }));
    }
    write_text(&path, text.as_bytes())?;
    Ok(
        json!({"status": "exported", "path": path, "language": q.language, "format": q.format, "cues": cues.len()}),
    )
}
