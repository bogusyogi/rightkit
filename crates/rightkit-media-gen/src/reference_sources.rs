//! Reference images from folders the user configures: the saved folder list, the newest-first
//! listing, and the check that a chosen file lies inside one of them.
//!
//! Folder names, kinds and project rules are the host's data ([`ReferenceSources`]). A network or
//! device path, and a folder reached through a link to one, is refused before the disk is asked
//! about it; the app's own data and library folders pass, as in [`crate::caller_path`].

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::caller_path::{caller_or_own, REFUSED};
use crate::{Context, GenError, GenResult};

/// One configured folder.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct Root {
    pub path: String,
    /// Names the [`KindRule`] that reads this folder.
    pub kind: String,
}

/// How files under a root of one kind are listed. The project of a file is the first folder
/// below the root.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct KindRule {
    pub kind: String,
    /// `source` of every reference found under such a root.
    pub source: String,
    /// When set, only first-level folders whose name starts with this hold projects.
    pub folder_prefix: Option<String>,
    /// Project of a file directly in the root; `None` leaves such files out.
    pub root_project: Option<String>,
    /// Environment variable that, when set, replaces the default roots of this kind.
    pub env_override: Option<String>,
}

/// The host's folder setup.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct ReferenceSources {
    /// A saved root whose kind no rule names is read by the first rule.
    pub rules: Vec<KindRule>,
    /// Used until the user saves a list. A leading `~/` is the account's home folder.
    pub default_roots: Vec<Root>,
    pub image_extensions: Vec<String>,
    /// Most references one listing returns when the request names no `limit`.
    pub reference_cap: usize,
    /// Fields copied into every listed reference.
    pub fields: Map<String, Value>,
}

impl Default for ReferenceSources {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            default_roots: Vec::new(),
            image_extensions: ["png", "jpg", "jpeg", "webp"].map(String::from).to_vec(),
            reference_cap: 200,
            fields: Map::new(),
        }
    }
}

struct Found {
    modified_ms: u64,
    path: PathBuf,
    reference: Value,
}

/// Newest first; the path settles a tie, so a listing does not depend on directory order.
fn keep_newest(found: &mut Vec<Found>, limit: usize) {
    found.sort_by(|a, b| {
        b.modified_ms
            .cmp(&a.modified_ms)
            .then_with(|| a.path.cmp(&b.path))
    });
    found.truncate(limit);
}

/// The path, or a refusal for a network or device path and for a link that leads to one. Nothing
/// is resolved here: links are read, not followed.
fn local(ctx: &Context, raw: &str) -> GenResult<PathBuf> {
    let path = caller_or_own(ctx, raw)?;
    if !rightkit_fs::links_allowed(&path, &|_| false) {
        return Err(GenError::new("invalid_request", REFUSED));
    }
    Ok(path)
}

/// `~`, or a leading `~/`, filled in with the account's home folder.
fn expand_home(path: &str) -> String {
    let rest = match path.strip_prefix('~') {
        Some("") => "",
        Some(rest) if rest.starts_with(std::path::is_separator) => &rest[1..],
        _ => return path.to_string(),
    };
    match rightkit_fs::app_dirs::account_home() {
        Ok(home) => home.join(rest).to_string_lossy().into_owned(),
        Err(_) => path.to_string(),
    }
}

const NOT_ABSOLUTE: &str = "a source folder must be an absolute path";

/// A configured folder, ready to read. It is absolute, so what it holds never depends on the
/// working directory.
fn folder(ctx: &Context, raw: &str) -> GenResult<PathBuf> {
    let path = local(ctx, &expand_home(raw))?;
    if !path.is_absolute() {
        return Err(GenError::new("invalid_request", NOT_ABSOLUTE));
    }
    Ok(path)
}

/// Every plain file under `dir`. Links are not followed, so the walk cannot loop.
fn walk(dir: &Path, mut file: impl FnMut(&std::fs::DirEntry)) {
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                dirs.push(entry.path());
            } else if kind.is_file() {
                file(&entry);
            }
        }
    }
}

fn project_for(rule: &KindRule, root: &Path, file: &Path) -> Option<String> {
    let mut parts = file.strip_prefix(root).ok()?.components();
    let first = parts.next()?.as_os_str().to_string_lossy().into_owned();
    if parts.next().is_none() {
        return rule.root_project.clone();
    }
    match &rule.folder_prefix {
        Some(prefix) if !first.starts_with(prefix.as_str()) => None,
        _ => Some(first),
    }
}

impl ReferenceSources {
    fn rule(&self, kind: &str) -> Option<&KindRule> {
        self.rules
            .iter()
            .find(|r| r.kind == kind)
            .or_else(|| self.rules.first())
    }

    pub fn is_image(&self, path: &Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                self.image_extensions
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case(ext))
            })
    }

    /// The default roots, with each rule's environment override applied and `~/` expanded.
    pub fn defaults(&self) -> Vec<Root> {
        let mut roots = self.default_roots.clone();
        for rule in &self.rules {
            let Some(var) = &rule.env_override else {
                continue;
            };
            if let Ok(path) = std::env::var(var) {
                if !path.trim().is_empty() {
                    roots.retain(|r| r.kind != rule.kind);
                    roots.push(Root {
                        path,
                        kind: rule.kind.clone(),
                    });
                }
            }
        }
        for root in &mut roots {
            root.path = expand_home(&root.path);
        }
        roots
    }

    /// `None` when nothing is saved. A saved list that cannot be read is an error, never the
    /// defaults: those may be folders the user removed.
    fn saved(settings: &Path) -> GenResult<Option<Vec<Root>>> {
        let unreadable = |why: String| {
            GenError::new(
                "settings_unreadable",
                format!("{} cannot be read: {why}", settings.display()),
            )
        };
        let text = match std::fs::read_to_string(settings) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(unreadable(e.to_string())),
        };
        let mut value: Value =
            serde_json::from_str(&text).map_err(|e| unreadable(e.to_string()))?;
        let roots = value.get_mut("roots").map(Value::take).unwrap_or_default();
        serde_json::from_value(roots)
            .map(Some)
            .map_err(|e| unreadable(e.to_string()))
    }

    /// The saved roots, or the defaults when nothing is saved.
    pub fn roots(&self, settings: &Path) -> GenResult<Vec<Root>> {
        Ok(Self::saved(settings)?.unwrap_or_else(|| self.defaults()))
    }

    /// `{roots:[{path,kind,exists}], customized, defaults}`, with `error` and no roots when the
    /// saved list cannot be read.
    pub fn settings_view(&self, ctx: &Context, settings: &Path) -> Value {
        let (roots, customized, error) = match Self::saved(settings) {
            Ok(Some(roots)) => (roots, true, None),
            Ok(None) => (self.defaults(), false, None),
            Err(e) => (Vec::new(), true, Some(e.message)),
        };
        let roots: Vec<Value> = roots
            .iter()
            .map(|r| {
                let exists = folder(ctx, &r.path).is_ok_and(|p| p.is_dir());
                json!({"path": r.path, "kind": r.kind, "exists": exists})
            })
            .collect();
        let mut view =
            json!({"roots": roots, "customized": customized, "defaults": self.defaults()});
        if let Some(error) = error {
            view["error"] = json!(error);
        }
        view
    }

    /// Save `input.roots` to `settings`; absent or `null` returns to the defaults.
    pub fn settings_set(&self, ctx: &Context, settings: &Path, input: &Value) -> GenResult<Value> {
        let io = |e: String| GenError::new("io", e);
        match input.get("roots") {
            None | Some(Value::Null) => {
                let _ = std::fs::remove_file(settings);
            }
            Some(value) => {
                let mut roots: Vec<Root> = serde_json::from_value(value.clone()).map_err(|e| {
                    GenError::new(
                        "invalid_input",
                        format!("roots must be [{{path, kind}}]: {e}"),
                    )
                })?;
                for root in &mut roots {
                    if root.path.trim().is_empty()
                        || !self.rules.iter().any(|r| r.kind == root.kind)
                    {
                        let kinds: Vec<&str> = self.rules.iter().map(|r| r.kind.as_str()).collect();
                        return Err(GenError::new(
                            "invalid_input",
                            format!(
                                "each root needs a path and a kind, one of: {}",
                                kinds.join(", ")
                            ),
                        ));
                    }
                    root.path = expand_home(&root.path);
                    if !caller_or_own(ctx, &root.path)?.is_absolute() {
                        return Err(GenError::new(
                            "invalid_input",
                            format!("{NOT_ABSOLUTE}: {}", root.path),
                        ));
                    }
                }
                if let Some(dir) = settings.parent() {
                    rightkit_fs::ensure_private_dir(dir).map_err(|e| io(e.to_string()))?;
                }
                let bytes = serde_json::to_vec_pretty(&json!({"roots": roots}))
                    .map_err(|e| io(e.to_string()))?;
                rightkit_fs::atomic_write(settings, &bytes).map_err(|e| io(e.to_string()))?;
            }
        }
        Ok(self.settings_view(ctx, settings))
    }

    /// The newest images under all roots: `{references, reference_cap, roots, diagnostics}`.
    /// Every file is looked at before the list is cut, so "newest first" holds across folders.
    pub fn list(&self, ctx: &Context, settings: &Path, input: &Value) -> Value {
        let limit = input
            .get("limit")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .filter(|n| *n > 0)
            .unwrap_or(self.reference_cap);
        let mut found: Vec<Found> = Vec::new();
        let mut diagnostics: Vec<Value> = Vec::new();
        let roots = self.roots(settings).unwrap_or_else(|e| {
            diagnostics.push(json!({"severity": "error", "message": e.message}));
            Vec::new()
        });
        for root in &roots {
            let Some(rule) = self.rule(&root.kind) else {
                continue;
            };
            let dir = match folder(ctx, &root.path) {
                Ok(dir) => dir,
                Err(e) => {
                    diagnostics.push(json!({
                        "severity": "warning",
                        "message": format!("{}: {}", e.message, root.path),
                    }));
                    continue;
                }
            };
            walk(&dir, |entry| {
                let file = entry.path();
                if !self.is_image(&file) {
                    return;
                }
                let Some(project) = project_for(rule, &dir, &file) else {
                    return;
                };
                let meta = entry.metadata().ok();
                let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                let modified_ms = meta
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let name = entry.file_name().to_string_lossy().into_owned();
                let mut reference = self.fields.clone();
                for (key, value) in [
                    ("path", json!(file.to_string_lossy())),
                    ("basename", json!(name)),
                    ("label", json!(name)),
                    ("source", json!(rule.source)),
                    ("project_slug", json!(project)),
                    ("kind", json!("image")),
                    ("size_bytes", json!(size)),
                    ("modified_ms", json!(modified_ms)),
                ] {
                    reference.insert(key.to_string(), value);
                }
                found.push(Found {
                    modified_ms,
                    path: file,
                    reference: Value::Object(reference),
                });
                // Trimmed as it grows: a large tree holds at most twice the limit.
                if found.len() >= limit.saturating_mul(2) {
                    keep_newest(&mut found, limit);
                }
            });
        }
        keep_newest(&mut found, limit);
        if found.len() >= limit {
            diagnostics.push(json!({
                "severity": "warning",
                "message": format!("References capped at {limit}; narrow the source folders if an image is missing."),
            }));
        }
        json!({
            "references": found.into_iter().map(|f| f.reference).collect::<Vec<_>>(),
            "reference_cap": self.reference_cap,
            "roots": roots.iter().map(|r| r.path.clone()).collect::<Vec<_>>(),
            "diagnostics": diagnostics,
        })
    }

    /// The canonical path of `raw`, which must be an existing image inside a configured root or
    /// the library.
    pub fn check_source(&self, ctx: &Context, settings: &Path, raw: &str) -> GenResult<PathBuf> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err(GenError::new("invalid_input", "source_path is required"));
        }
        let not_image = || GenError::new("invalid_input", "source_path must be an image");
        if !self.is_image(Path::new(raw)) {
            return Err(not_image());
        }
        let path = local(ctx, raw)?;
        let canon = rightkit_fs::canonicalize_plain(&path).map_err(|_| {
            GenError::new(
                "invalid_input",
                format!("source_path does not exist: {raw}"),
            )
        })?;
        if !self.is_image(&canon) {
            return Err(not_image());
        }
        let mut allowed: Vec<PathBuf> = self
            .roots(settings)?
            .iter()
            .filter_map(|r| folder(ctx, &r.path).ok())
            .filter_map(|p| rightkit_fs::canonicalize_plain(p).ok())
            .collect();
        if let Ok(library) = rightkit_fs::canonicalize_plain(ctx.library_dir()) {
            allowed.push(library);
        }
        if !allowed.iter().any(|a| canon.starts_with(a)) {
            return Err(GenError::new(
                "path_not_allowed",
                "source_path must be inside a configured source folder",
            ));
        }
        Ok(canon)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        let dir = crate::test_store::test_temp_dir()
            .join(format!("rightkit-refsrc-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sources(roots: &[&Path]) -> ReferenceSources {
        ReferenceSources {
            rules: vec![KindRule {
                kind: "flat".into(),
                source: "flat".into(),
                root_project: Some("loose".into()),
                ..KindRule::default()
            }],
            default_roots: roots
                .iter()
                .map(|p| Root {
                    path: p.to_string_lossy().into_owned(),
                    kind: "flat".into(),
                })
                .collect(),
            ..ReferenceSources::default()
        }
    }

    fn file(path: &Path, age_s: u64) {
        std::fs::write(path, b"x").unwrap();
        let at = std::time::SystemTime::now() - std::time::Duration::from_secs(age_s);
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    #[test]
    fn newest_first_looks_at_every_file_in_every_root() {
        let dir = temp();
        let (one, two) = (dir.join("one"), dir.join("two"));
        std::fs::create_dir_all(&one).unwrap();
        std::fs::create_dir_all(&two).unwrap();
        for i in 0..8 {
            file(&one.join(format!("a{i}.png")), 1000 + i);
        }
        file(&two.join("z.png"), 1);
        let out = sources(&[&one, &two]).list(
            &Context::new(dir.join("data")),
            &dir.join("none.json"),
            &json!({"limit": 2}),
        );
        let names: Vec<&str> = out["references"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|r| r["basename"].as_str())
            .collect();
        assert_eq!(names, ["z.png", "a0.png"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_list_never_falls_back_to_the_default_folders() {
        let dir = temp();
        let ctx = Context::new(dir.join("data"));
        let settings = dir.join("roots.json");
        let page = dir.join("a.png");
        file(&page, 1);
        let host = sources(&[&dir]);
        for damaged in ["{", r#"{"other": 1}"#, r#"{"roots": "x"}"#] {
            std::fs::write(&settings, damaged).unwrap();
            let refused = host
                .check_source(&ctx, &settings, &page.to_string_lossy())
                .unwrap_err();
            assert_eq!(refused.code, "settings_unreadable", "{damaged}");
            let out = host.list(&ctx, &settings, &json!({}));
            assert_eq!(out["references"], json!([]));
            assert_eq!(out["diagnostics"][0]["severity"], "error");
            let view = host.settings_view(&ctx, &settings);
            assert_eq!(view["roots"], json!([]));
            assert!(view["error"].is_string());
        }
        // Resetting is the way back.
        host.settings_set(&ctx, &settings, &json!({})).unwrap();
        assert!(host
            .check_source(&ctx, &settings, &page.to_string_lossy())
            .is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_saved_folder_is_absolute_with_the_home_folder_filled_in() {
        let dir = temp();
        let ctx = Context::new(dir.join("data"));
        let settings = dir.join("roots.json");
        let host = sources(&[]);
        let one = |path: &str| json!({"roots": [{"path": path, "kind": "flat"}]});
        for relative in ["pictures", ".", "../x", "~someone/x"] {
            let refused = host
                .settings_set(&ctx, &settings, &one(relative))
                .unwrap_err();
            assert_eq!(refused.code, "invalid_input", "{relative}");
            assert!(!settings.exists());
        }
        let view = host
            .settings_set(&ctx, &settings, &one("~/pictures"))
            .unwrap();
        let home = rightkit_fs::app_dirs::account_home().unwrap();
        let want = home.join("pictures").to_string_lossy().into_owned();
        assert_eq!(view["roots"][0]["path"], want.as_str());
        assert!(std::fs::read_to_string(&settings)
            .unwrap()
            .contains("pictures"));
        assert!(!std::fs::read_to_string(&settings).unwrap().contains('~'));
        // A relative folder written by hand is not read.
        std::fs::write(&settings, one(".").to_string()).unwrap();
        let out = host.list(&ctx, &settings, &json!({}));
        assert_eq!(out["references"], json!([]));
        assert!(out["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .starts_with(NOT_ABSOLUTE));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_network_path_is_refused_from_its_text() {
        let dir = temp();
        let ctx = Context::new(dir.join("data"));
        let settings = dir.join("roots.json");
        let host = sources(&[]);
        let saved = json!({"roots": [{"path": "//server/share", "kind": "flat"}]});
        let refused = host.settings_set(&ctx, &settings, &saved).unwrap_err();
        assert_eq!(refused.message, REFUSED);
        assert!(!settings.exists());
        let refused = host
            .check_source(&ctx, &settings, r"\\server\share\a.png")
            .unwrap_err();
        assert_eq!(refused.message, REFUSED);
        // A list written by hand is refused when it is read, too.
        std::fs::write(&settings, saved.to_string()).unwrap();
        assert_eq!(
            host.settings_view(&ctx, &settings)["roots"][0]["exists"],
            false
        );
        let out = host.list(&ctx, &settings, &json!({}));
        assert!(out["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .starts_with(REFUSED));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
