//! `settings.get` / `settings.set`: the app's and one project's flat settings files, with a
//! revision that turns a save into a compare-and-set, and the copy of a selected library caption
//! style into the project. The host supplies only the check of its `recipe` setting.

use std::path::{Path, PathBuf};

use rightkit_app_settings::{
    expected_revision, patch_removing_held_nulls, FileBackend, FileFormat, OnCorrupt,
    SettingsBackend,
};
use rightkit_engine_host::env::Env;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::captions;
use crate::engine::{
    bad, check_settings_values, open_settings, settings_error, settings_object, settings_path,
};
use crate::ProjectError;

fn project_dir(params: &Value) -> Option<PathBuf> {
    params.get("dir").and_then(Value::as_str).map(PathBuf::from)
}

/// `settings.get {dir?}`: `{app, project, revision}`.
pub fn m_settings_get(params: &Value, env: &Env) -> Result<Value, ProjectError> {
    let dir = project_dir(params);
    // Read failures are reported, never shown as {}: an unreadable or corrupt file is an error.
    // The app file's value and revision (a fingerprint of its bytes, so it can exceed 2^53: a
    // decimal string) come from one read-only load, so they always describe the same file
    // state. The revision is handed back as `expected_revision` to make `settings.set` a
    // compare-and-set.
    let (app, revision) = settings_with_revision(&settings_path(env, None)?)?;
    let project = match dir.as_deref() {
        Some(d) => Value::Object(settings_object(&settings_path(env, Some(d))?)?),
        None => json!({}),
    };
    Ok(json!({
        "app": Value::Object(app),
        "project": project,
        "revision": revision.to_string(),
    }))
}

/// One settings file's object and revision from a single read-only `SettingsBackend::load` of
/// the flat file (the read `Document::get` is built on): values and revision are the same
/// `Stored`, nothing is locked, restored or written, so a read-only folder reads fine. A corrupt
/// file is refused (as `open_settings` does) and every read error is returned. A missing file is
/// `{}` at revision 0.
fn settings_with_revision(path: &Path) -> Result<(Map<String, Value>, u64), ProjectError> {
    let backend = FileBackend::new(path, FileFormat::Flat).on_corrupt(OnCorrupt::Refuse);
    match backend.load().map_err(|e| settings_error(path, e))? {
        Some(stored) => Ok((stored.values, stored.revision)),
        None => Ok((Map::new(), 0)),
    }
}

/// `settings.set {dir?, settings, expected_revision?}`. `check_recipe` refuses a `recipe` value
/// the host's recipe run would not read; it gets the value and the project folder, if any.
pub fn m_settings_set(
    params: &Value,
    env: &Env,
    check_recipe: impl FnOnce(&Value, Option<&Path>) -> Result<(), ProjectError>,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        settings: Map<String, Value>,
    }
    let dir = project_dir(params);
    let dir = dir.as_deref();
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let expected = expected_revision(params).map_err(bad)?;
    check_settings_values(&q.settings).map_err(bad)?;
    // A recipe is checked as it is saved, so a malformed one never reaches disk. A settings
    // file written before this check is still refused by recipe.run before any stage.
    if let Some(recipe) = q.settings.get("recipe") {
        check_recipe(recipe, dir)?;
    }
    let path = settings_path(env, dir)?;
    let store = open_settings(&path, true)?;
    let patch = Value::Object(q.settings);
    // Validate the full candidate before copying project assets or committing settings.
    let preview = store
        .patch_dry_run(&patch, None)
        .map_err(|e| settings_error(&path, e))?;
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {"command": "settings.set", "path": path.display().to_string()},
            "settings": Value::Object(preview.document),
            "revision": store.revision(),
        }));
    }
    // A project setting that selects a style only the app library holds copies it into the
    // project first, so the render (built-ins + project copies) can resolve it.
    if let Some(dir) = dir {
        let selected = [
            patch.get("caption_style"),
            patch.pointer("/recipe/captions/style"),
        ];
        let project = rightkit_captions::StyleCatalog::with_project(dir).map_err(bad)?;
        let mut library = None;
        for id in selected.into_iter().flatten().filter_map(Value::as_str) {
            if id.is_empty() || project.get(id).is_some() {
                continue;
            }
            let lib = match &library {
                Some(lib) => lib,
                None => library.insert(captions::library::catalog(env)?),
            };
            let style = lib
                .get(id)
                .ok_or_else(|| bad(format!("unknown caption_style {id:?}")))?;
            captions::library::copy_to_project(dir, style)?;
        }
    }
    // The returned document is re-read from the file after the save. With `expected_revision`
    // the write is a compare-and-set in the store's own transaction: a file that changed since
    // it was read is refused as `revision_conflict` and nothing is written.
    match expected {
        Some(revision) => {
            store
                .update_at(revision, |settings| {
                    patch_removing_held_nulls(
                        settings,
                        patch.as_object().expect("built from a map"),
                    );
                    Ok(())
                })
                .map_err(|e| settings_error(&path, e))?;
        }
        None => {
            // Same patch rule as the compare-and-set branch: `null` removes a key the file holds
            // (`Store::patch` under `NullMeans::SetNull` would store JSON null and keep the key).
            store
                .update(|settings| {
                    patch_removing_held_nulls(
                        settings,
                        patch.as_object().expect("built from a map"),
                    );
                    Ok(())
                })
                .map_err(|e| settings_error(&path, e))?;
        }
    }
    // Value and revision from one load (see `settings_with_revision`); under a concurrent writer
    // this is the newer state with its own revision, never a mix, and there is no fallback that
    // could pair this save's value with another read's revision.
    let (cur, revision) = settings_with_revision(&path)?;
    Ok(json!({"status": "saved", "settings": cur, "revision": revision.to_string()}))
}
