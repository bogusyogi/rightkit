//! Saved, versioned channel recipes: `recipes.list`, `recipes.get`, `recipes.save`,
//! `recipes.delete`, `recipes.save_from_project`, `recipes.apply` and `recipes.status`.
//!
//! A channel recipe is the edit recipe a project keeps in its `settings.json` (the `recipe` key)
//! plus the finishing keys a recipe owns, saved once in an app-wide library so several projects
//! reuse it: `<library>/<id>.json`, under the host's schema id. The top level of the document is
//! strict; `body` keeps unknown keys so a newer build's keys survive an older one.
//!
//! Saving also validates the body against what a render accepts ([`channel_recipe`]): an unknown
//! cut preset, format, colour, audio or caption-style id is refused at save. Reading never
//! refuses: a stored recipe that fails that check (saved by an older build) still lists and opens
//! with a `warnings` entry, and only `recipes.apply` refuses it.
//!
//! A project never follows the library. `recipes.apply` copies the body into the project and pins
//! what it copied in the project's `recipe_ref`; saving or deleting a library recipe changes no
//! project, no render and no receipt. `recipes.status` compares the project's current keys with
//! the pinned hash, so an edit made after the apply shows as an override.
//!
//! Body keys split on apply: the [`FINISHING_KEYS`] become top-level settings keys; every other
//! key (`style`, `formats`, `captions`, `finish`, ...) goes into the settings `recipe` object.
//! `sources` are project ids and never travel with a recipe: a body holding them is refused, and
//! `recipes.apply` keeps the project's own.
//!
//! Writes hold `<library>/library.lock`, so two processes cannot lose each other's save.
//!
//! [`channel_recipe`]: crate::channel_recipe

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_captions::StyleCatalog;
use rightkit_fs::lock::{FileLock, LockKind};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::channel_recipe::{self, FINISHING_KEYS};
use crate::{Access, Project, ProjectError};

/// What the library takes from its application.
pub trait LibraryHost {
    /// Schema id written into every recipe document.
    fn schema(&self) -> &'static str;
    /// The library folder. `create` is false wherever nothing may be written.
    fn library_dir(&self, create: bool) -> Result<PathBuf, ProjectError>;
    /// The caption styles in force app-wide.
    fn styles(&self) -> Result<StyleCatalog, ProjectError>;
    /// The project's stored settings.
    fn settings(&self, dir: &Path) -> Result<Map<String, Value>, ProjectError>;
    /// Patches the project's settings in one write; a `null` removes its key.
    fn set_settings(&self, dir: &Path, patch: Map<String, Value>) -> Result<(), ProjectError>;
}

/// Serve method names handled here.
pub const METHODS: &[&str] = &[
    "recipes.list",
    "recipes.get",
    "recipes.save",
    "recipes.delete",
    "recipes.save_from_project",
    "recipes.apply",
    "recipes.status",
];

const MAX_ID_LEN: usize = 64;
const MAX_NAME_LEN: usize = 120;
const LOCK_WAIT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    schema: String,
    id: String,
    name: String,
    version: u64,
    updated_at: String,
    body: Map<String, Value>,
    body_blake3: String,
}

/// What `recipes.status` needs of the project's pin; other fields are ignored.
#[derive(Deserialize)]
struct RecipeRef {
    id: String,
    version: u64,
    body_blake3: String,
}

// ------------------------------------------------------------------ helpers

fn bad(message: impl Into<String>) -> ProjectError {
    ProjectError::BadInput(message.into())
}

fn corrupt(path: &Path, detail: impl std::fmt::Display) -> ProjectError {
    ProjectError::Corrupt(format!(
        "{} is not a valid channel recipe: {detail}",
        path.display()
    ))
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// BLAKE3 (lowercase hex) of the canonical JSON of a body, so equal bodies hash equal whatever
/// order their keys were written in.
fn body_hash(body: &Map<String, Value>) -> String {
    let text = rightkit_crypto::canonical_json(&Value::Object(body.clone()));
    rightkit_fs::digest::blake3_bytes(text.as_bytes())
}

fn valid_id(id: &str) -> Result<(), ProjectError> {
    let ok = !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(())
    } else {
        Err(bad(format!(
            "invalid recipe id {id:?}: use 1 to {MAX_ID_LEN} lowercase letters, digits or '-'"
        )))
    }
}

/// Held over every read-modify-write of the library, across processes and threads.
fn lock(host: &impl LibraryHost) -> Result<FileLock, ProjectError> {
    let dir = host.library_dir(true)?;
    FileLock::try_lock_with(&dir.join("library.lock"), LockKind::Flock, LOCK_WAIT).map_err(|e| {
        bad(format!(
            "the recipe library is busy or cannot be locked: {e}"
        ))
    })
}

fn recipe_path(host: &impl LibraryHost, id: &str) -> Result<PathBuf, ProjectError> {
    valid_id(id)?;
    Ok(host.library_dir(false)?.join(format!("{id}.json")))
}

/// The stored recipe, verified: schema, id against the file name, and body hash.
fn load(host: &impl LibraryHost, id: &str) -> Result<Option<Recipe>, ProjectError> {
    let path = recipe_path(host, id)?;
    if !path.is_file() {
        return Ok(None);
    }
    let bytes = std::fs::read(&path)
        .map_err(|e| ProjectError::io(format!("reading {}", path.display()), e))?;
    let recipe: Recipe = serde_json::from_slice(&bytes).map_err(|e| corrupt(&path, e))?;
    if recipe.schema != host.schema() {
        return Err(corrupt(&path, format!("schema {:?}", recipe.schema)));
    }
    if recipe.id != id {
        return Err(corrupt(&path, format!("it names id {:?}", recipe.id)));
    }
    if recipe.body_blake3 != body_hash(&recipe.body) {
        return Err(corrupt(&path, "body_blake3 does not match its body"));
    }
    Ok(Some(recipe))
}

fn require(host: &impl LibraryHost, id: &str) -> Result<Recipe, ProjectError> {
    load(host, id)?.ok_or_else(|| bad(format!("no recipe {id:?} in the library")))
}

fn store(host: &impl LibraryHost, recipe: &Recipe) -> Result<(), ProjectError> {
    let path = recipe_path(host, &recipe.id)?;
    let mut bytes = serde_json::to_vec_pretty(recipe)
        .map_err(|e| bad(format!("serialising recipe {}: {e}", recipe.id)))?;
    bytes.push(b'\n');
    rightkit_fs::atomic_write_with(
        &path,
        rightkit_fs::AtomicOptions {
            create_parents: true,
            ..Default::default()
        },
        |file| file.write_all(&bytes),
    )
    .map_err(|e| ProjectError::io(format!("writing {}", path.display()), e.into()))?;
    Ok(())
}

/// Checks a body against what a render accepts, with the caption styles in force now.
fn validate_body(host: &impl LibraryHost, body: &Map<String, Value>) -> Result<(), String> {
    let styles = host.styles().map_err(|e| e.to_string())?;
    channel_recipe::validate(body, &styles)
}

/// Why a stored recipe would break the next render; empty when its body validates.
fn warnings(host: &impl LibraryHost, recipe: &Recipe) -> Vec<String> {
    validate_body(host, &recipe.body)
        .err()
        .into_iter()
        .collect()
}

fn summary(recipe: &Recipe) -> Value {
    json!({
        "id": recipe.id,
        "name": recipe.name,
        "version": recipe.version,
        "updated_at": recipe.updated_at,
        "body_blake3": recipe.body_blake3,
    })
}

/// A caller's body as it is stored: an object without nulls (an absent key and a null one are the
/// same), without project-specific `sources`, and with a well-formed `formats`.
fn normalize_body(body: Value) -> Result<Map<String, Value>, ProjectError> {
    let Value::Object(map) = body else {
        return Err(bad("body must be a JSON object"));
    };
    let body: Map<String, Value> = map.into_iter().filter(|(_, v)| !v.is_null()).collect();
    if body.is_empty() {
        return Err(bad("body is empty; there is nothing to save"));
    }
    if body.contains_key("sources") {
        return Err(bad(
            "body must not name sources: they are project ids, not part of a channel recipe",
        ));
    }
    if let Some(formats) = body.get("formats") {
        let ok = formats
            .as_array()
            .is_some_and(|f| f.iter().all(Value::is_string));
        if !ok {
            return Err(bad("body.formats must be an array of strings"));
        }
    }
    Ok(body)
}

fn project_settings(
    host: &impl LibraryHost,
    dir: &Path,
) -> Result<Map<String, Value>, ProjectError> {
    // A directory that is not a project is refused before its settings are read.
    Project::open(dir, Access::Read)?;
    host.settings(dir)
}

/// The recipe a project currently carries: its `recipe` object (minus `sources`) and its
/// finishing keys, nulls dropped. The same shape a library body has.
fn project_body(settings: &Map<String, Value>) -> Map<String, Value> {
    let mut body = Map::new();
    if let Some(Value::Object(recipe)) = settings.get("recipe") {
        for (key, value) in recipe {
            if key != "sources" && !value.is_null() {
                body.insert(key.clone(), value.clone());
            }
        }
    }
    for key in FINISHING_KEYS {
        // `grade_by_source` is keyed by this project's source ids; like `sources` it never
        // travels in a library recipe. (Apply still clears it, below.)
        if *key == "grade_by_source" {
            continue;
        }
        if let Some(value) = settings.get(*key).filter(|v| !v.is_null()) {
            body.insert((*key).to_string(), value.clone());
        }
    }
    body
}

// ------------------------------------------------------------------ methods

fn list(host: &impl LibraryHost) -> Result<Value, ProjectError> {
    let dir = host.library_dir(false)?;
    let mut recipes: Vec<Recipe> = Vec::new();
    let mut invalid: Vec<Value> = Vec::new();
    if dir.is_dir() {
        let entries = std::fs::read_dir(&dir)
            .map_err(|e| ProjectError::io(format!("reading {}", dir.display()), e))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            match load(host, id) {
                Ok(Some(recipe)) => recipes.push(recipe),
                Ok(None) => {}
                Err(e) => invalid.push(json!({"id": id, "error": e.to_string()})),
            }
        }
    }
    recipes.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(json!({
        "recipes": recipes
            .iter()
            .map(|r| {
                let mut row = summary(r);
                row["warnings"] = json!(warnings(host, r));
                row
            })
            .collect::<Vec<_>>(),
        "invalid": invalid,
    }))
}

fn get(host: &impl LibraryHost, id: &str) -> Result<Value, ProjectError> {
    let recipe = require(host, id)?;
    let mut doc =
        serde_json::to_value(&recipe).map_err(|e| bad(format!("serialising recipe {id}: {e}")))?;
    doc["warnings"] = json!(warnings(host, &recipe));
    Ok(doc)
}

/// Creates version 1, or replaces the stored recipe and bumps its version. An identical body (and
/// name) is a no-op that returns the stored version, so a retry is safe.
fn save(
    host: &impl LibraryHost,
    id: &str,
    name: &str,
    body: Value,
    expect_version: Option<u64>,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    valid_id(id)?;
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_LEN {
        return Err(bad(format!(
            "recipe name must be 1 to {MAX_NAME_LEN} characters"
        )));
    }
    let body = normalize_body(body)?;
    validate_body(host, &body).map_err(bad)?;
    let hash = body_hash(&body);
    let _lock = if dry_run { None } else { Some(lock(host)?) };
    let existing = load(host, id)?;
    if let Some(expected) = expect_version {
        let actual = existing.as_ref().map(|r| r.version);
        if actual != Some(expected) {
            let found = actual.map_or_else(|| "absent".to_string(), |v| format!("version {v}"));
            return Err(bad(format!(
                "version conflict: recipe {id:?} is {found}, expected version {expected}"
            )));
        }
    }
    let (recipe, status) = match existing {
        Some(current) if current.body_blake3 == hash && current.name == name => {
            (current, "unchanged")
        }
        // A rename is not a content change: projects pin the body hash, so the version stays.
        Some(current) if current.body_blake3 == hash => (
            Recipe {
                name: name.to_string(),
                updated_at: now(),
                ..current
            },
            "renamed",
        ),
        Some(current) => (
            Recipe {
                name: name.to_string(),
                version: current.version + 1,
                updated_at: now(),
                body,
                body_blake3: hash,
                ..current
            },
            "saved",
        ),
        None => (
            Recipe {
                schema: host.schema().to_string(),
                id: id.to_string(),
                name: name.to_string(),
                version: 1,
                updated_at: now(),
                body,
                body_blake3: hash,
            },
            "created",
        ),
    };
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {
                "command": "recipes.save",
                "id": id,
                "status": status,
                "version": recipe.version,
            },
        }));
    }
    if status != "unchanged" {
        store(host, &recipe)?;
    }
    let mut reply = summary(&recipe);
    reply["status"] = json!(status);
    Ok(reply)
}

/// Removes the library file only. Projects that applied the recipe keep their snapshot.
fn delete(host: &impl LibraryHost, id: &str, dry_run: bool) -> Result<Value, ProjectError> {
    let path = recipe_path(host, id)?;
    let _lock = if dry_run { None } else { Some(lock(host)?) };
    let present = path.is_file();
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {"command": "recipes.delete", "id": id, "present": present},
        }));
    }
    if present {
        std::fs::remove_file(&path)
            .map_err(|e| ProjectError::io(format!("removing {}", path.display()), e))?;
    }
    Ok(json!({"status": if present { "deleted" } else { "absent" }, "id": id}))
}

fn save_from_project(
    host: &impl LibraryHost,
    dir: &Path,
    id: &str,
    name: &str,
    expect_version: Option<u64>,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    let settings = project_settings(host, dir)?;
    save(
        host,
        id,
        name,
        Value::Object(project_body(&settings)),
        expect_version,
        dry_run,
    )
}

/// The library's version of every caption style `body` names replaces the project's copy, so the
/// project renders with the look the recipe was saved with.
fn copy_styles(
    host: &impl LibraryHost,
    dir: &Path,
    body: &Map<String, Value>,
) -> Result<(), ProjectError> {
    let builtin = StyleCatalog::builtin();
    let ids = [
        body.get("caption_style").and_then(Value::as_str),
        body.get("captions")
            .and_then(|captions| captions.get("style"))
            .and_then(Value::as_str),
    ]
    .into_iter()
    .flatten()
    .filter(|id| !id.is_empty() && builtin.get(id).is_none())
    .collect::<BTreeSet<_>>();
    if ids.is_empty() {
        return Ok(());
    }
    let catalog = host.styles()?;
    let styles_dir = dir.join("caption-styles");
    std::fs::create_dir_all(&styles_dir)
        .map_err(|e| ProjectError::io(format!("creating {}", styles_dir.display()), e))?;
    for id in ids {
        let style = catalog
            .get(id)
            .ok_or_else(|| bad(format!("no caption style {id:?} in the library")))?;
        let mut bytes = serde_json::to_vec_pretty(style)
            .map_err(|e| bad(format!("serialising caption style {id}: {e}")))?;
        bytes.push(b'\n');
        let path = styles_dir.join(format!("{id}.json"));
        rightkit_fs::atomic_write(&path, &bytes)
            .map_err(|e| ProjectError::io(format!("writing {}", path.display()), e.into()))?;
    }
    Ok(())
}

/// Copies the library body into the project in one settings write: the recipe-shaped keys into
/// `recipe`, the finishing keys at the top level, and the pin in `recipe_ref`. Finishing keys the
/// project holds but the recipe lacks are cleared so the project ends up carrying exactly the
/// recipe.
fn apply(
    host: &impl LibraryHost,
    dir: &Path,
    id: &str,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    let current = project_settings(host, dir)?;
    let recipe = require(host, id)?;
    if let Some(first) = warnings(host, &recipe).into_iter().next() {
        return Err(bad(format!(
            "recipe {id:?} cannot be applied, it would break the next render: {first}"
        )));
    }
    let mut patch = Map::new();
    let mut recipe_part = Map::new();
    for (key, value) in &recipe.body {
        if FINISHING_KEYS.contains(&key.as_str()) {
            patch.insert(key.clone(), value.clone());
        } else {
            recipe_part.insert(key.clone(), value.clone());
        }
    }
    if let Some(sources) = current.get("recipe").and_then(|r| r.get("sources")) {
        recipe_part.insert("sources".to_string(), sources.clone());
    }
    patch.insert("recipe".to_string(), Value::Object(recipe_part));
    for key in FINISHING_KEYS {
        let held = current.get(*key).is_some_and(|v| !v.is_null());
        if held && !recipe.body.contains_key(*key) {
            patch.insert((*key).to_string(), Value::Null);
        }
    }
    let applied_at = now();
    patch.insert(
        "recipe_ref".to_string(),
        json!({
            "id": recipe.id,
            "version": recipe.version,
            "body_blake3": recipe.body_blake3,
            "applied_at": applied_at,
            "overridden": false,
        }),
    );
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "would": {"command": "recipes.apply", "id": id, "version": recipe.version},
        }));
    }
    copy_styles(host, dir, &recipe.body)?;
    host.set_settings(dir, patch)?;
    Ok(json!({
        "status": "applied",
        "id": recipe.id,
        "version": recipe.version,
        "body_blake3": recipe.body_blake3,
        "applied_at": applied_at,
    }))
}

fn status(host: &impl LibraryHost, dir: &Path) -> Result<Value, ProjectError> {
    let settings = project_settings(host, dir)?;
    let Some(pinned) = settings.get("recipe_ref").filter(|v| v.is_object()) else {
        return Ok(json!({
            "ref": Value::Null,
            "overridden": false,
            "update_available": false,
            "library_version": Value::Null,
        }));
    };
    let pin: RecipeRef = serde_json::from_value(pinned.clone())
        .map_err(|e| ProjectError::Corrupt(format!("settings recipe_ref is malformed: {e}")))?;
    let overridden = body_hash(&project_body(&settings)) != pin.body_blake3;
    let library_version = load(host, &pin.id)?.map(|r| r.version);
    Ok(json!({
        "ref": pinned,
        "overridden": overridden,
        "update_available": library_version.is_some_and(|v| v > pin.version),
        "library_version": library_version,
    }))
}

fn dispatch(
    host: &impl LibraryHost,
    method: &str,
    params: &Value,
    dry_run: bool,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct P {
        dir: Option<PathBuf>,
        id: Option<String>,
        name: Option<String>,
        body: Option<Value>,
        expect_version: Option<u64>,
        dry_run: Option<bool>,
    }
    let p: P = serde_json::from_value(if params.is_null() {
        json!({})
    } else {
        params.clone()
    })
    .map_err(|e| bad(format!("invalid params: {e}")))?;
    let dry_run = dry_run || p.dry_run.unwrap_or(false);
    let dir = || p.dir.clone().ok_or_else(|| bad("missing param: dir"));
    let id = || p.id.clone().ok_or_else(|| bad("missing param: id"));
    let name = || p.name.clone().ok_or_else(|| bad("missing param: name"));
    match method {
        "recipes.list" => list(host),
        "recipes.get" => get(host, &id()?),
        "recipes.save" => {
            let body = p.body.clone().ok_or_else(|| bad("missing param: body"))?;
            save(host, &id()?, &name()?, body, p.expect_version, dry_run)
        }
        "recipes.delete" => delete(host, &id()?, dry_run),
        "recipes.save_from_project" => {
            save_from_project(host, &dir()?, &id()?, &name()?, p.expect_version, dry_run)
        }
        "recipes.apply" => apply(host, &dir()?, &id()?, dry_run),
        "recipes.status" => status(host, &dir()?),
        other => Err(bad(format!("unknown method {other}"))),
    }
}

/// Serve entry: `Some(result)` when `method` belongs to this module.
pub fn handle_method(
    host: &impl LibraryHost,
    method: &str,
    params: &Value,
    dry_run: bool,
) -> Option<Result<Value, ProjectError>> {
    METHODS
        .contains(&method)
        .then(|| dispatch(host, method, params, dry_run))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_timeline::Fps;

    struct Host {
        library: PathBuf,
        styles: StyleCatalog,
    }

    impl Host {
        fn at(library: &Path) -> Self {
            Self {
                library: library.to_path_buf(),
                styles: StyleCatalog::builtin(),
            }
        }
    }

    impl LibraryHost for Host {
        fn schema(&self) -> &'static str {
            "test.channel-recipe.v1"
        }

        fn library_dir(&self, create: bool) -> Result<PathBuf, ProjectError> {
            if create {
                std::fs::create_dir_all(&self.library)
                    .map_err(|e| ProjectError::io("creating the library", e))?;
            }
            Ok(self.library.clone())
        }

        fn styles(&self) -> Result<StyleCatalog, ProjectError> {
            Ok(self.styles.clone())
        }

        fn settings(&self, _dir: &Path) -> Result<Map<String, Value>, ProjectError> {
            Ok(Map::new())
        }

        fn set_settings(
            &self,
            _dir: &Path,
            _patch: Map<String, Value>,
        ) -> Result<(), ProjectError> {
            Ok(())
        }
    }

    #[test]
    fn a_save_waits_for_another_holder_of_the_library() {
        let tmp = tempfile::tempdir().unwrap();
        let host = Host::at(tmp.path());
        let held = lock(&host).unwrap();
        std::thread::scope(|scope| {
            let saving = scope.spawn(|| {
                save(&host, "a", "A", json!({"style": "natural"}), None, false).map(|_| ())
            });
            std::thread::sleep(Duration::from_millis(300));
            assert!(!saving.is_finished());
            assert!(!tmp.path().join("a.json").exists());
            drop(held);
            saving.join().unwrap().unwrap();
        });
        assert!(tmp.path().join("a.json").is_file());
    }

    #[test]
    fn a_dry_run_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let library = tmp.path().join("recipes");
        let host = Host::at(&library);
        save(&host, "a", "A", json!({"style": "natural"}), None, true).unwrap();
        delete(&host, "a", true).unwrap();
        assert!(!library.exists());
    }

    #[test]
    fn apply_replaces_the_projects_copy_of_a_library_style() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        Project::init(&project, Some("demo"), Fps { num: 30, den: 1 }).unwrap();
        let mut host = Host::at(&tmp.path().join("recipes"));
        let mut house = host.styles.styles[0].clone();
        house.id = "house".into();
        host.styles.styles.push(house);
        let copy = project.join("caption-styles").join("house.json");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::write(&copy, "an older look").unwrap();
        save(
            &host,
            "a",
            "A",
            json!({"caption_style": "house"}),
            None,
            false,
        )
        .unwrap();

        apply(&host, &project, "a", false).unwrap();

        let written: Value = serde_json::from_slice(&std::fs::read(&copy).unwrap()).unwrap();
        assert_eq!(written["id"], "house");
    }
}
