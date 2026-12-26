//! HTML composition projects: the template scaffold, a tolerant tag scanner and the render plan.
//!
//! Everything here is product-neutral. The host passes the templates (id, copy, HTML source and
//! parameters) and the projects folder it owns. Nothing is embedded or named in this module.
//!
//! - [`template`]: parameter checks and a single left-to-right `{{id}}` fill of a template's HTML.
//! - [`mod@scaffold`]: writes `index.html` and `meta.json` into a project folder, refusing to overwrite
//!   unless asked.
//! - [`scan`]: a tolerant tag scanner (no HTML parser). Script and style bodies and comments are skipped.
//! - [`mod@plan`]: validates a project folder and computes the render plan (size, duration, frame count,
//!   clips, audio, warnings and the composition document). It renders nothing.
//! - [`path`]: the text and containment checks every caller-named path passes before the disk is read.
//!
//! Feature `project`, which enables `rightkit-fs` for atomic writes. File I/O happens only in
//! [`mod@scaffold`] and [`mod@plan`].

pub mod path;
pub mod plan;
pub mod scaffold;
pub mod scan;
pub mod template;

pub use plan::{plan, PlanRequest, RenderPlan};
pub use scaffold::{scaffold, ScaffoldRequest, Scaffolded};
pub use template::{ParamDef, ParamKind, TemplateDef};

use serde_json::Value;
use std::ops::RangeInclusive;
use std::path::PathBuf;

/// Output qualities a render accepts. The host's status reply lists them.
pub const QUALITIES: &[&str] = &["draft", "standard", "high"];
/// Frame rates a plan accepts. Equal to `render::FPS_RANGE` (checked by a test with feature `encode`).
pub const FPS_RANGE: RangeInclusive<u32> = 1..=120;
/// Width and height a plan accepts, pixels. Equal to `render::SIZE_RANGE` (checked by a test with
/// feature `encode`). A plan that passed here is one the renderer does not refuse.
pub const SIZE_RANGE: RangeInclusive<u32> = 16..=7680;
/// Longest composition a plan accepts, seconds.
pub const MAX_DURATION_S: f64 = 3600.0;
/// Default frame rate when a request names none.
pub const DEFAULT_FPS: u32 = 30;
/// Default worker count when a request names none.
pub const DEFAULT_WORKERS: u32 = 2;
/// Worker counts a plan accepts.
pub const WORKERS_RANGE: RangeInclusive<u32> = 1..=16;
/// Default quality when a request names none.
pub const DEFAULT_QUALITY: &str = "draft";
/// Entry file of a project when a request names none.
pub const DEFAULT_ENTRY: &str = "index.html";

/// Where the host keeps projects, and the slug to use when a name has no letters or digits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectConfig {
    /// The folder a scaffold goes into when the request names none; the slug is appended.
    pub projects_root: PathBuf,
    /// The slug used when the name or folder has no ASCII letters or digits.
    pub fallback_slug: String,
}

/// A refusal. [`ProjectError::code`] is the stable code a host reports to its caller.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProjectError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("{key} is a network or device path, which is not accepted")]
    NetworkPath { key: &'static str },
    #[error("param {id} ({kind}) has an invalid value")]
    InvalidParam { id: String, kind: &'static str },
    #[error("param {id} must be a string or number")]
    ParamType { id: String },
    #[error("template {template} has no param {param}")]
    UnknownParam { template: String, param: String },
    #[error("project_dir must be an absolute path without ..")]
    InvalidProjectDir,
    #[error("{path} already exists; pass overwrite to replace it")]
    ProjectExists { path: String },
    #[error("project_dir does not exist or is not a directory: {0}")]
    ProjectMissing(String),
    #[error("{0}")]
    InvalidEntry(String),
    #[error("entry_file does not exist: {0}")]
    EntryMissing(String),
    #[error("no element with data-composition-id found in the entry file")]
    NoComposition,
    #[error("the root composition needs data-duration (seconds)")]
    NoDuration,
    #[error("data-duration must be between 0 and 3600 seconds")]
    InvalidDuration,
    #[error("data-width and data-height must be between 16 and 7680")]
    InvalidSize,
    #[error("{frames} frames exceeds the {max} frame limit")]
    TooLong { frames: u64, max: u64 },
    #[error("quality must be draft, standard, or high")]
    InvalidQuality,
    #[error("{0}")]
    InvalidProject(String),
    #[error("{0}")]
    Io(String),
}

impl ProjectError {
    /// The stable code for this refusal.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidInput(_) => "invalid_input",
            Self::NetworkPath { .. } => "network_path",
            Self::InvalidParam { .. } | Self::ParamType { .. } => "invalid_param",
            Self::UnknownParam { .. } => "unknown_param",
            Self::InvalidProjectDir => "invalid_project_dir",
            Self::ProjectExists { .. } => "project_exists",
            Self::ProjectMissing(_) => "project_missing",
            Self::InvalidEntry(_) => "invalid_entry",
            Self::EntryMissing(_) => "entry_missing",
            Self::NoComposition => "no_composition",
            Self::NoDuration => "no_duration",
            Self::InvalidDuration => "invalid_duration",
            Self::InvalidSize => "invalid_size",
            Self::TooLong { .. } => "too_long",
            Self::InvalidQuality => "invalid_quality",
            Self::InvalidProject(_) => "invalid_project",
            Self::Io(_) => "io_error",
        }
    }
}

impl From<std::io::Error> for ProjectError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

/// A request text field: trimmed, and absent when empty.
pub(crate) fn text(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// A text field of a JSON request, read as the app read it: trimmed and absent when empty, and
/// absent when the value is not a string.
pub(crate) fn str_field(input: &Value, key: &str) -> Option<String> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// An integer field of a JSON request: absent or null is `None`; anything but a non-negative
/// integer is `invalid_input`.
pub(crate) fn int_field(input: &Value, key: &str) -> Result<Option<u64>, ProjectError> {
    match input.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| ProjectError::InvalidInput(format!("{key} must be an integer"))),
    }
}

/// A URL-safe name: ASCII letters and digits in lower case, single dashes between them, at most
/// 60 characters. A value with none of them becomes `fallback`.
pub fn slugify(value: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in value.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() {
        fallback.to_string()
    } else {
        out.chars().take(60).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_keeps_letters_and_digits_with_single_dashes() {
        assert_eq!(slugify("  Hello,  World 2!! ", "x"), "hello-world-2");
    }

    #[test]
    fn slug_without_letters_or_digits_takes_the_fallback() {
        assert_eq!(slugify("¿¡ ??", "video"), "video");
        assert_eq!(slugify("", "video"), "video");
    }

    #[test]
    fn slug_is_at_most_sixty_characters() {
        let long = "a".repeat(100);
        assert_eq!(slugify(&long, "x").len(), 60);
    }

    #[test]
    fn text_field_is_trimmed_and_empty_is_absent() {
        assert_eq!(text(&Some("  a  ".into())), Some("a"));
        assert_eq!(text(&Some("   ".into())), None);
        assert_eq!(text(&None), None);
    }

    #[test]
    fn every_error_has_a_distinct_stable_code_for_its_kind() {
        assert_eq!(
            ProjectError::NetworkPath { key: "project_dir" }.code(),
            "network_path"
        );
        assert_eq!(ProjectError::InvalidSize.code(), "invalid_size");
        assert_eq!(
            ProjectError::TooLong { frames: 1, max: 0 }.code(),
            "too_long"
        );
    }
}
