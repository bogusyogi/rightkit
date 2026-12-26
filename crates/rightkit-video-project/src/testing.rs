//! A project for tests: one registered source and no media tools needed. Built for this crate's
//! tests, and for other crates' through the `test-support` feature.

use std::path::Path;

use rightkit_timeline::{Action, Fps, SourceInfo, Ticks};

use crate::source::hash_file;
use crate::{Access, Project, ProjectError, SourceMode, SourceRecord};

/// Creates a project in `dir` with one source: `bytes` written to `dir/take.wav` and registered
/// by reference as one second of audio.
pub fn project_with_source(
    dir: &Path,
    bytes: &[u8],
) -> Result<(Project, SourceRecord), ProjectError> {
    Project::init(
        dir,
        Some("test"),
        Fps::new(30, 1).expect("30 fps is a frame rate"),
    )?;
    let mut project = Project::open(dir, Access::Write)?;
    let file = dir.join("take.wav");
    std::fs::write(&file, bytes)
        .map_err(|e| ProjectError::io(format!("writing {}", file.display()), e))?;
    let (id, size) = hash_file(&file)?;
    let record = SourceRecord {
        id: id.clone(),
        name: "take.wav".into(),
        mode: SourceMode::Reference,
        path: file.to_string_lossy().into_owned(),
        size,
        added: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    };
    project.meta.sources.push(record.clone());
    project.save_meta()?;
    project.edit(Action::RegisterSource {
        source: SourceInfo {
            id,
            duration: Ticks::from_millis(1_000),
            video: None,
            has_audio: true,
        },
    })?;
    Ok((project, record))
}
