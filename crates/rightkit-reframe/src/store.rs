//! The plan files a project keeps, one per source and target aspect, and the delivery gate
//! over them: a plan approved for one aspect never covers another.

use crate::error::ReframeError;
use crate::plan::{PlanMode, ReframePlan};
use rightkit_fs::lock::{FileLock, LockKind};
use rightkit_timeline::{FaceTracks, Preset, Timeline};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The approver recorded when the host's saved policy approves a plan by itself.
pub const AUTO_APPROVER: &str = "policy:auto";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The request, or the stored plan, does not allow the step.
    #[error("{0}")]
    Refused(String),
    /// A plan file that is not a readable plan.
    #[error("{0}")]
    Corrupt(String),
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
}

pub type StoreResult<T> = std::result::Result<T, StoreError>;

impl From<ReframeError> for StoreError {
    fn from(e: ReframeError) -> Self {
        Self::Refused(e.to_string())
    }
}

fn refused(message: impl Into<String>) -> StoreError {
    StoreError::Refused(message.into())
}

/// `"9:16"` as `(9, 16)`; both sides positive.
pub fn parse_aspect(aspect: &str) -> StoreResult<(u32, u32)> {
    aspect
        .split_once(':')
        .and_then(|(a, b)| a.parse::<u32>().ok().zip(b.parse::<u32>().ok()))
        .filter(|(w, h)| *w > 0 && *h > 0)
        .ok_or_else(|| {
            refused(format!(
                "invalid aspect {aspect:?}: expected \"W:H\" like 9:16"
            ))
        })
}

/// The aspect a render preset reframes to, when it does. YouTube never reframes; Square
/// needs its own 1:1 plan, distinct from 9:16.
pub fn preset_aspect(preset: Preset) -> Option<&'static str> {
    match preset {
        Preset::YouTube => None,
        Preset::Reels | Preset::TikTok => Some("9:16"),
        Preset::Square => Some("1:1"),
    }
}

/// Whether a `width x height` picture is far enough from the preset's shape to need tracking.
pub fn needs_framing(width: u32, height: u32, preset: Preset) -> bool {
    let source = width as f64 / height.max(1) as f64;
    let target = preset.width() as f64 / preset.height() as f64;
    ((source / target) - 1.0).abs() >= 0.05
}

/// `<analysis_dir>/reframe-<source>-<w>x<h>.json`.
pub fn plan_path(analysis_dir: &Path, source_id: &str, aspect: &str) -> StoreResult<PathBuf> {
    let (w, h) = parse_aspect(aspect)?;
    Ok(analysis_dir.join(format!("reframe-{source_id}-{w}x{h}.json")))
}

/// Every plan writer takes this stable sibling lock, independent of the project lock. It
/// does not wait.
pub fn lock(plan_path: &Path) -> StoreResult<FileLock> {
    let parent = plan_path
        .parent()
        .ok_or_else(|| refused("invalid reframe plan path"))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| refused(format!("creating reframe directory: {e}")))?;
    let mut name = plan_path.as_os_str().to_os_string();
    name.push(".lock");
    FileLock::try_lock_with(Path::new(&name), LockKind::Flock, Duration::ZERO)
        .map_err(|e| refused(format!("reframe plan is busy or cannot be locked: {e}")))
}

/// The plan in the file at `path`.
pub fn read(path: &Path) -> StoreResult<ReframePlan> {
    let bytes = std::fs::read(path).map_err(|source| StoreError::Io {
        context: format!("reading {}", path.display()),
        source,
    })?;
    serde_json::from_slice(&bytes)
        .map_err(|e| StoreError::Corrupt(format!("{}: {e}", path.display())))
}

/// Replaces the plan file at `path` atomically, creating its folder.
pub fn save(path: &Path, plan: &ReframePlan) -> StoreResult<()> {
    let mut bytes = serde_json::to_vec_pretty(plan)
        .map_err(|e| refused(format!("serialising {}: {e}", path.display())))?;
    bytes.push(b'\n');
    rightkit_fs::atomic_write_with(
        path,
        rightkit_fs::AtomicOptions {
            create_parents: true,
            ..Default::default()
        },
        |file| file.write_all(&bytes),
    )
    .map_err(|e| StoreError::Io {
        context: format!("writing {}", path.display()),
        source: e.into(),
    })
}

/// The stored plan of one source and aspect, or `None` when there is none.
pub fn load_if_present(
    analysis_dir: &Path,
    source_id: &str,
    aspect: &str,
) -> StoreResult<Option<ReframePlan>> {
    match read(&plan_path(analysis_dir, source_id, aspect)?) {
        Err(StoreError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            Ok(None)
        }
        result => result.map(Some),
    }
}

/// The stored plan of one source and aspect; refused when there is none.
pub fn load(analysis_dir: &Path, source_id: &str, aspect: &str) -> StoreResult<ReframePlan> {
    load_if_present(analysis_dir, source_id, aspect)?.ok_or_else(|| {
        refused(format!(
            "source {source_id} has no reframe plan for {aspect}; run reframe.analyze first"
        ))
    })
}

/// Policy approval of a plan that still lacks one, under the same receipt a reviewer writes.
/// A centre-crop fallback is refused: only a tracked plan approves itself. `true` means the
/// plan changed and has to be saved.
pub fn auto_approve(
    plan: &mut ReframePlan,
    approved_at: chrono::DateTime<chrono::Utc>,
) -> StoreResult<bool> {
    let pending = plan.approval.is_none() || plan.anchors.iter().any(|a| !a.approved);
    if pending {
        if plan.mode != PlanMode::Tracked {
            return Err(refused(format!(
                "automatic framing analysis failed: {}",
                plan.fallback
                    .as_ref()
                    .map_or("no tracked subject", |f| f.reason.as_str())
            )));
        }
        plan.approve_all(AUTO_APPROVER, approved_at)?;
    }
    plan.require_approved()?;
    Ok(pending)
}

/// FaceCenter fit for a delivery: every video clip occurrence whose source shape differs from
/// the preset's must be covered by an approved plan whose hash, size and target aspect still
/// match. Each occurrence gets its own track keyed by clip id, holding the plan's anchors in
/// source milliseconds: the clip samples it at `source_in + frame time`, so repeated
/// placements and multi-source timelines never share or interpolate across boundaries.
/// Audio-only placements impose nothing. `None` when the preset does not reframe or every
/// placed source already has its shape.
pub fn approved_face_tracks(
    analysis_dir: &Path,
    timeline: &Timeline,
    preset: Preset,
) -> StoreResult<Option<FaceTracks>> {
    let Some(aspect) = preset_aspect(preset) else {
        return Ok(None);
    };
    let mut plans: BTreeMap<String, ReframePlan> = BTreeMap::new();
    let mut tracks = FaceTracks::default();
    let mut needed = false;
    for clip in timeline.video_tracks.iter().flat_map(|t| &t.clips) {
        let Some(info) = timeline.source(&clip.source) else {
            continue;
        };
        let Some(video) = &info.video else {
            continue;
        };
        if !needs_framing(video.width, video.height, preset) {
            continue;
        }
        needed = true;
        let sid = info.id.as_str();
        if !plans.contains_key(sid) {
            let plan = load(analysis_dir, sid, aspect)?;
            if plan.source_blake3 != sid {
                return Err(refused(format!(
                    "reframe plan for {sid} does not match the registered source hash"
                )));
            }
            if (plan.source_width, plan.source_height) != (video.width, video.height) {
                return Err(refused(format!(
                    "reframe plan for {sid} is {}x{} but the source is {}x{}",
                    plan.source_width, plan.source_height, video.width, video.height
                )));
            }
            if plan.target_aspect != aspect {
                return Err(refused(format!(
                    "reframe plan for {sid} targets {} but this export needs {aspect}",
                    plan.target_aspect
                )));
            }
            plan.require_approved().map_err(|e| {
                refused(format!(
                    "vertical delivery requires an approved reframe plan: {e}"
                ))
            })?;
            plans.insert(sid.to_string(), plan);
        }
        tracks
            .clips
            .insert(clip.id.clone(), plans[sid].to_face_track());
    }
    Ok(needed.then_some(tracks))
}

/// Whether `name` is one file name: no separator, drive prefix, `.` or `..`, so joining it
/// onto a folder stays in that folder.
pub fn is_plain_file_name(name: &str) -> bool {
    !name.contains(['/', '\\'])
        && std::path::Path::new(name).file_name() == Some(std::ffi::OsStr::new(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::DetectorInfo;
    use crate::plan::{Anchor, Fallback, PlanStats, PLAN_SCHEMA};

    fn plan(mode: PlanMode) -> ReframePlan {
        ReframePlan {
            schema: PLAN_SCHEMA.into(),
            source_blake3: "s".into(),
            source_width: 1920,
            source_height: 1080,
            duration_ms: 1000,
            target_aspect: "9:16".into(),
            output_width: 1080,
            output_height: 1920,
            crop_width: 608,
            crop_height: 1080,
            interval_ms: 250,
            detector: DetectorInfo {
                model: "m".into(),
                model_sha256: "s".into(),
                license: "l".into(),
                execution_provider: "cpu".into(),
                requested_provider: "cpu".into(),
                fallback_reason: None,
                ort_dylib: "x".into(),
            },
            mode,
            fallback: (mode == PlanMode::CentreFallback).then(|| Fallback {
                reason: "no face".into(),
                tracked_fraction: 0.0,
                mean_confidence: 0.0,
            }),
            stats: PlanStats {
                samples: 0,
                face_samples: 0,
                active_speaker_samples: 0,
                saliency_samples: 0,
                manual_samples: 0,
                gap_samples: 0,
                tracked_fraction: 1.0,
                mean_confidence: 1.0,
            },
            keyframes: vec![],
            anchors: vec![Anchor {
                start_ms: 0,
                end_ms: 1000,
                center_x: 0.5,
                center_y: 0.5,
                confidence: 0.9,
                source: "face".into(),
                gap: false,
                manual: false,
                approved: false,
            }],
            approval: None,
        }
    }

    #[test]
    fn a_plan_is_stored_per_source_and_aspect() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_if_present(dir.path(), "s", "9:16").unwrap().is_none());
        let saved = plan(PlanMode::Tracked);
        let path = plan_path(dir.path(), "s", "9:16").unwrap();
        save(&path, &saved).unwrap();
        assert_eq!(load(dir.path(), "s", "9:16").unwrap(), saved);
        assert!(load(dir.path(), "s", "1:1").is_err());
        std::fs::write(&path, b"{").unwrap();
        assert!(matches!(
            load(dir.path(), "s", "9:16"),
            Err(StoreError::Corrupt(_))
        ));
        assert!(plan_path(dir.path(), "s", "9:0").is_err());
    }

    #[test]
    fn policy_approves_only_a_tracked_plan_and_only_once() {
        let mut fallback = plan(PlanMode::CentreFallback);
        assert!(auto_approve(&mut fallback, chrono::Utc::now()).is_err());
        assert!(fallback.approval.is_none());
        let mut tracked = plan(PlanMode::Tracked);
        assert!(auto_approve(&mut tracked, chrono::Utc::now()).unwrap());
        assert_eq!(tracked.approval.as_ref().unwrap().approver, AUTO_APPROVER);
        assert!(!auto_approve(&mut tracked, chrono::Utc::now()).unwrap());
    }
}

#[cfg(test)]
mod file_name_tests {
    use super::is_plain_file_name;

    #[test]
    fn only_one_file_name_is_plain() {
        assert!(is_plain_file_name("clip.mp4"));
        for bad in ["", ".", "..", "a/b.mp4", "a\\b.mp4", "/x.mp4"] {
            assert!(!is_plain_file_name(bad), "{bad}");
        }
        #[cfg(windows)]
        assert!(!is_plain_file_name("C:x.mp4"));
    }
}
