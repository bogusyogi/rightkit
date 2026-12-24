//! Scaffolds a project folder from a host template: `index.html` and `meta.json`.
//!
//! Parameters are checked before anything is written. An existing `index.html` or `meta.json` is
//! kept unless the request says `overwrite`. Both files are written with `rightkit_fs::atomic_write`.

use super::template::{check_params, fill, TemplateDef};
use super::{slugify, str_field, text, ProjectConfig, ProjectError};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// The entry file a scaffold writes.
pub const ENTRY_FILE: &str = "index.html";
/// The metadata file a scaffold writes beside the entry file.
pub const META_FILE: &str = "meta.json";

/// A scaffold request. Build it with [`ScaffoldRequest::from_value`] from the caller's JSON.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScaffoldRequest {
    /// Name for the folder; defaults to the template id.
    pub project_slug: Option<String>,
    /// Absolute folder to write into; defaults to `projects_root/<slug>`.
    pub project_dir: Option<String>,
    /// Replace an existing `index.html` or `meta.json`.
    pub overwrite: bool,
    /// Parameter values as the caller sent them (strings or numbers). Checked by [`check_params`].
    pub params: BTreeMap<String, Value>,
}

impl ScaffoldRequest {
    /// Reads the caller's JSON object as the app did: a text field that is not a string is absent,
    /// `overwrite` is true only for `true`, and `params` is read only when it is an object.
    pub fn from_value(input: &Value) -> Self {
        Self {
            project_slug: str_field(input, "project_slug"),
            project_dir: str_field(input, "project_dir"),
            overwrite: input
                .get("overwrite")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            params: input
                .get("params")
                .and_then(Value::as_object)
                .map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default(),
        }
    }
}

/// What a scaffold wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Scaffolded {
    pub project_slug: String,
    pub project_dir: String,
    pub entry_file: String,
    pub template_id: String,
}

/// Writes `template` into the project folder named by `req` (or under `cfg.projects_root`).
pub fn scaffold(
    template: &TemplateDef,
    req: &ScaffoldRequest,
    cfg: &ProjectConfig,
) -> Result<Scaffolded, ProjectError> {
    let slug = slugify(
        text(&req.project_slug).unwrap_or(&template.id),
        &cfg.fallback_slug,
    );
    let dir = match text(&req.project_dir) {
        Some(d) => {
            super::path::refuse_network("project_dir", d)?;
            PathBuf::from(d)
        }
        None => cfg.projects_root.join(&slug),
    };
    if !dir.is_absolute() || dir.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(ProjectError::InvalidProjectDir);
    }
    let index = dir.join(ENTRY_FILE);
    let meta_path = dir.join(META_FILE);
    if !req.overwrite {
        for taken in [&index, &meta_path] {
            if taken.exists() {
                return Err(ProjectError::ProjectExists {
                    path: taken.display().to_string(),
                });
            }
        }
    }
    let values = check_params(template, &req.params)?;
    std::fs::create_dir_all(&dir)?;
    let html = fill(&template.html, &values);
    write_atomic(&index, html.as_bytes())?;
    let meta = serde_json::json!({
        "id": slug,
        "name": slug,
        "template": template.id,
        "alpha": template.alpha,
    });
    let meta_bytes =
        serde_json::to_vec_pretty(&meta).map_err(|e| ProjectError::Io(e.to_string()))?;
    write_atomic(&meta_path, &meta_bytes)?;
    Ok(Scaffolded {
        project_slug: slug,
        project_dir: dir.to_string_lossy().into_owned(),
        entry_file: ENTRY_FILE.to_string(),
        template_id: template.id.clone(),
    })
}

/// Replaces `path` with `bytes` through `rightkit_fs::atomic_write`: a unique temporary file in the
/// same folder, fsync, rename over the target, and the folder fsynced. A symlink at `path` is replaced,
/// not followed.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ProjectError> {
    rightkit_fs::atomic_write(path, bytes).map_err(|e| ProjectError::Io(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::super::template::{ParamDef, ParamKind};
    use super::*;

    fn template() -> TemplateDef {
        TemplateDef {
            id: "title-card".into(),
            name: "Title card".into(),
            description: "A title".into(),
            html: "<h1>{{title}}</h1><div style=\"color:{{tint}}\"></div>".into(),
            width: 1920,
            height: 1080,
            duration_s: 3.0,
            fps: 30,
            alpha: true,
            params: vec![
                ParamDef {
                    id: "title".into(),
                    label: "Title".into(),
                    kind: ParamKind::Text,
                    default: "Hello".into(),
                },
                ParamDef {
                    id: "tint".into(),
                    label: "Tint".into(),
                    kind: ParamKind::Color,
                    default: "#abc".into(),
                },
            ],
        }
    }

    fn cfg(root: &Path) -> ProjectConfig {
        ProjectConfig {
            projects_root: root.to_path_buf(),
            fallback_slug: "video".into(),
        }
    }

    #[test]
    fn writes_the_filled_html_and_meta_into_the_named_folder() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("my cut");
        let req = ScaffoldRequest {
            project_dir: Some(dir.to_string_lossy().into_owned()),
            params: BTreeMap::from([("title".to_string(), serde_json::json!("A & B"))]),
            ..Default::default()
        };
        let out = scaffold(&template(), &req, &cfg(root.path())).unwrap();
        assert_eq!(out.entry_file, "index.html");
        assert_eq!(out.project_slug, "title-card");
        let html = std::fs::read_to_string(dir.join("index.html")).unwrap();
        assert_eq!(html, "<h1>A &amp; B</h1><div style=\"color:#abc\"></div>");
        let meta: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("meta.json")).unwrap()).unwrap();
        assert_eq!(meta["alpha"], true);
        assert_eq!(meta["template"], "title-card");
    }

    #[test]
    fn an_existing_index_is_kept_unless_overwrite_is_asked() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("p");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), "keep").unwrap();
        let mut req = ScaffoldRequest {
            project_dir: Some(dir.to_string_lossy().into_owned()),
            ..Default::default()
        };
        assert!(matches!(
            scaffold(&template(), &req, &cfg(root.path())),
            Err(ProjectError::ProjectExists { .. })
        ));
        assert_eq!(
            std::fs::read_to_string(dir.join("index.html")).unwrap(),
            "keep"
        );
        req.overwrite = true;
        scaffold(&template(), &req, &cfg(root.path())).unwrap();
        assert_ne!(
            std::fs::read_to_string(dir.join("index.html")).unwrap(),
            "keep"
        );
    }

    #[test]
    fn a_relative_or_parent_or_network_folder_is_refused_before_any_write() {
        let root = tempfile::tempdir().unwrap();
        for bad in [
            "rel/dir",
            "/a/../b",
            "//server/share/x",
            r"\\server\share\x",
        ] {
            let req = ScaffoldRequest {
                project_dir: Some(bad.into()),
                ..Default::default()
            };
            assert!(
                scaffold(&template(), &req, &cfg(root.path())).is_err(),
                "{bad}"
            );
        }
        // A refused request writes nothing.
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_name_defaults_to_the_projects_root_and_the_template_id() {
        let root = tempfile::tempdir().unwrap();
        let out = scaffold(&template(), &ScaffoldRequest::default(), &cfg(root.path())).unwrap();
        assert_eq!(
            PathBuf::from(&out.project_dir),
            root.path().join("title-card")
        );
    }

    #[test]
    fn a_meta_json_without_an_index_is_also_kept_unless_overwrite_is_asked() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("m");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("meta.json"), "{}").unwrap();
        let req = ScaffoldRequest {
            project_dir: Some(dir.to_string_lossy().into_owned()),
            ..Default::default()
        };
        assert!(matches!(
            scaffold(&template(), &req, &cfg(root.path())),
            Err(ProjectError::ProjectExists { .. })
        ));
        assert_eq!(
            std::fs::read_to_string(dir.join("meta.json")).unwrap(),
            "{}"
        );
        assert!(!dir.join("index.html").exists());
    }

    #[test]
    fn a_json_request_is_read_tolerantly_as_the_app_read_it() {
        let req = ScaffoldRequest::from_value(&serde_json::json!({
            "overwrite": null,
            "project_slug": 5,
            "params": {"title": "x", "seconds": 5},
        }));
        assert!(!req.overwrite);
        assert_eq!(req.project_slug, None);
        assert_eq!(req.params.len(), 2);
        let not_object = ScaffoldRequest::from_value(&serde_json::json!({"params": "x"}));
        assert!(not_object.params.is_empty());
    }

    #[test]
    fn an_undeclared_param_writes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("q");
        let req = ScaffoldRequest {
            project_dir: Some(dir.to_string_lossy().into_owned()),
            params: BTreeMap::from([("nope".to_string(), serde_json::json!("1"))]),
            ..Default::default()
        };
        assert!(matches!(
            scaffold(&template(), &req, &cfg(root.path())),
            Err(ProjectError::UnknownParam { .. })
        ));
        assert!(!dir.exists());
    }
}
