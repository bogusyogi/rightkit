//! App-wide caption styles under the app's `caption-styles` folder, copied into a project when
//! applied: `caption_styles.list` / `save` / `delete` / `apply`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rightkit_captions::{validate_style_id, CaptionStyle, StyleCatalog};
use rightkit_engine_host::env::Env;
use serde_json::{json, Value};

use super::write_text;
use crate::engine::{bad, open_settings};
use crate::{Access, Project, ProjectError};

static LIBRARY_LOCK: Mutex<()> = Mutex::new(());

/// A library or project copy never shadows a shipped style.
fn custom_id(id: &str) -> Result<(), ProjectError> {
    validate_style_id(id).map_err(bad)?;
    if StyleCatalog::builtin().get(id).is_some() {
        return Err(bad(format!("caption style {id:?} reuses a built-in id")));
    }
    Ok(())
}

fn library_dir(env: &Env) -> Result<PathBuf, ProjectError> {
    env.app_root
        .data_dir("caption-styles")
        .map_err(|e| bad(e.to_string()))
}

/// The shipped styles plus the app library's.
pub fn catalog(env: &Env) -> Result<StyleCatalog, ProjectError> {
    env.app_root
        .path("caption-styles")
        .map_err(|e| bad(e.to_string()))?;
    StyleCatalog::with_project(env.app_root.root()).map_err(bad)
}

fn bytes(style: &CaptionStyle) -> Result<Vec<u8>, ProjectError> {
    let mut bytes = serde_json::to_vec_pretty(style)
        .map_err(|e| bad(format!("serialising caption style: {e}")))?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Writes `style` into the project's own `caption-styles` folder, where its renders read it.
pub fn copy_to_project(dir: &Path, style: &CaptionStyle) -> Result<PathBuf, ProjectError> {
    custom_id(&style.id)?;
    style.validate().map_err(bad)?;
    let path = dir
        .join("caption-styles")
        .join(format!("{}.json", style.id));
    write_text(&path, &bytes(style)?)?;
    Ok(path)
}

fn param<'a>(params: &'a Value, key: &str) -> Result<&'a str, ProjectError> {
    params[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad(format!("missing or invalid param: {key}")))
}

/// `save {style}`, `delete {id}`, `apply {dir,id}`; `list {}` includes the shipped styles.
/// `max_name_chars` is the host's limit on a saved style's name.
pub fn handle(
    method: &str,
    params: &Value,
    env: &Env,
    max_name_chars: usize,
    dry: bool,
) -> Result<Value, ProjectError> {
    let _guard = LIBRARY_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let dry = dry || params["dry_run"].as_bool().unwrap_or(false);
    match method {
        "caption_styles.list" => {
            let builtin = StyleCatalog::builtin();
            let styles = catalog(env)?
                .styles
                .into_iter()
                .map(|style| {
                    let shipped = builtin.get(&style.id).is_some();
                    let mut row = json!(style);
                    row["builtin"] = json!(shipped);
                    row
                })
                .collect::<Vec<_>>();
            Ok(json!({"styles": styles}))
        }
        "caption_styles.save" => {
            let style: CaptionStyle = serde_json::from_value(params["style"].clone())
                .map_err(|e| bad(format!("invalid caption style: {e}")))?;
            custom_id(&style.id)?;
            style.validate().map_err(bad)?;
            if style.name.trim().is_empty() || style.name.chars().count() > max_name_chars {
                return Err(bad(format!(
                    "caption style name must contain 1 to {max_name_chars} characters"
                )));
            }
            let path = library_dir(env)?.join(format!("{}.json", style.id));
            let bytes = bytes(&style)?;
            if dry {
                return Ok(
                    json!({"dry_run": true, "would": {"command": method, "path": path}, "style": style}),
                );
            }
            write_text(&path, &bytes)?;
            Ok(json!({"status": "saved", "style": style}))
        }
        "caption_styles.delete" => {
            let id = param(params, "id")?;
            custom_id(id)?;
            let path = library_dir(env)?.join(format!("{id}.json"));
            let deleted = match std::fs::metadata(&path) {
                Ok(_) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => return Err(ProjectError::io(format!("reading {}", path.display()), e)),
            };
            if dry {
                return Ok(
                    json!({"dry_run": true, "would": {"command": method, "path": path}, "deleted": deleted}),
                );
            }
            if deleted {
                std::fs::remove_file(&path)
                    .map_err(|e| ProjectError::io(format!("deleting {}", path.display()), e))?;
            }
            Ok(json!({"status": "deleted", "id": id, "deleted": deleted}))
        }
        "caption_styles.apply" => {
            let id = param(params, "id")?;
            let dir = Path::new(param(params, "dir")?);
            custom_id(id)?;
            let style = catalog(env)?
                .get(id)
                .cloned()
                .ok_or_else(|| bad(format!("no caption style {id:?} in the library")))?;
            let _project = Project::open(dir, if dry { Access::Read } else { Access::Write })?;
            // Refuse corrupt settings before creating the project copy.
            let settings = dir.join("settings.json");
            let settings_store = open_settings(&settings, !dry)?;
            let patch = json!({"caption_style": id});
            settings_store
                .patch_dry_run(&patch, None)
                .map_err(|e| bad(format!("patching {}: {e}", settings.display())))?;
            let path = dir.join("caption-styles").join(format!("{id}.json"));
            if dry {
                return Ok(
                    json!({"dry_run": true, "would": {"command": method, "path": path}, "caption_style": id}),
                );
            }
            copy_to_project(dir, &style)?;
            settings_store
                .patch(&patch, None)
                .map_err(|e| bad(format!("patching {}: {e}", settings.display())))?;
            Ok(json!({"status": "applied", "caption_style": id, "path": path}))
        }
        _ => Err(bad(format!("unknown caption style method {method:?}"))),
    }
}
