//! The quality gate of `clip.export` (`rightkit_video_project::cmd::clip::ClipHost::gate`), the
//! same gate as `qa.run`. It is here because this crate depends on the project layer, not the
//! other way round.

use std::path::Path;

use rightkit_timeline::{Preset, Timeline};
use rightkit_video_project::engine::bad;
use rightkit_video_project::{MediaTools, ProjectError};
use serde_json::{json, Value};

use crate::render_qa::cmd::QaHost;
use crate::render_qa::{qa_gate, QaExpect, QaSpec};

/// Gates the written `output` of `clip` at `preset` and answers `{status, receipt}`.
pub fn gate_clip(
    dir: &Path,
    host: &QaHost<'_>,
    tools: &MediaTools,
    clip: &Timeline,
    preset: Preset,
    output: &Path,
) -> Result<Value, ProjectError> {
    let qa_tools = (host.qa_tools)(tools.ffmpeg.clone(), tools.ffprobe.clone())
        .map_err(|e| bad(e.to_string()))?;
    let spec = QaSpec::preset(preset.name()).map_err(|e| bad(e.to_string()))?;
    let expect = QaExpect::from_timeline(clip);
    let qa = qa_gate(dir, &qa_tools, output, &spec, &expect)
        .map_err(|e| bad(format!("clip export QA failed: {e}")))?;
    Ok(json!({"status": qa.report.status, "receipt": qa.receipt_path.display().to_string()}))
}
