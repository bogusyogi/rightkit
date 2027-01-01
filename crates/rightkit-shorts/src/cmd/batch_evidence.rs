//! The QA evidence a durable batch (`rightkit_video_project::batch`) records for one output.

use std::path::Path;

use rightkit_timeline::Timeline;
use rightkit_video_project::batch::{rel, BatchError, BatchQa};

use rightkit_review::render_qa::receipt::receipt_path;
use rightkit_review::render_qa::{qa_gate, verify_receipt, QaExpect, QaReport, QaSpec, QaTools};

/// `report` as the batch state holds it, with the receipt's project-relative path.
pub fn batch_qa(dir: &Path, report: &QaReport) -> BatchQa {
    BatchQa {
        passed: report.passed(),
        status: serde_json::to_value(report.status)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default(),
        receipt: rel(dir, &receipt_path(dir, &report.render.blake3)),
        blocking: report.blocking_ids(),
        render_blake3: report.render.blake3.clone(),
        preset: report.preset.clone(),
    }
}

/// The stored evidence for the render hashing to `hash`, only when its receipt verifies.
pub fn cached_batch_qa(dir: &Path, hash: &str) -> Option<BatchQa> {
    let verified = verify_receipt(dir, hash).ok()?;
    Some(BatchQa {
        preset: verified.receipt.preset,
        ..batch_qa(dir, &verified.report)
    })
}

/// Gates `output` against `timeline`'s own length, for a render of a saved variant: `qa.run`
/// expects the main timeline's.
pub fn gate_timeline(
    dir: &Path,
    tools: &QaTools,
    output: &Path,
    preset: &str,
    timeline: &Timeline,
) -> Result<QaReport, BatchError> {
    let spec = QaSpec::preset(preset).map_err(|e| BatchError::bad(e.to_string()))?;
    let expect = QaExpect::from_timeline(timeline);
    let outcome = qa_gate(dir, tools, output, &spec, &expect)
        .map_err(|e| BatchError::new("qa_failed", e.to_string()))?;
    Ok(outcome.report)
}
