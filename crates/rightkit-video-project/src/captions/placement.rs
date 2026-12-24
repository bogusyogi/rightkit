//! Automatic horizontal caption placement from fitted source frames: three samples per distinct
//! video clip range. No source file changes.

use std::collections::BTreeSet;

use rightkit_captions::placement::{band_edges, band_text_rows, prefers_upper_band};
use rightkit_ffmpeg::FfmpegCommand;
use rightkit_timeline::Preset;
use serde_json::{json, Value};

use crate::worker::{spawn_ffmpeg, wait_with_output, StdioMode, StdioPolicy};
use crate::{MediaTools, Project, ProjectError};

// Keep UI glyph strokes connected after fitting (48 px text on a 1920x1200 screen becomes about
// 17 px here, rather than about 9 px at the old sample size).
const SAMPLE_WIDTH: usize = 768;
const SAMPLE_HEIGHT: usize = 432;

/// The caption style a YouTube render without one should use, and the measured evidence.
/// Other presets keep their placement and give no evidence.
pub fn choose(
    project: &Project,
    tools: &MediaTools,
    preset: Preset,
) -> Result<(Option<String>, Value), ProjectError> {
    if preset != Preset::YouTube {
        return Ok((None, Value::Null));
    }
    let mut seen = BTreeSet::new();
    let mut evidence = Vec::new();
    let mut total = [0.0; 2];
    let mut text_rows = [0; 2];
    for clip in project
        .timeline()
        .video_tracks
        .iter()
        .flat_map(|t| &t.clips)
    {
        if !seen.insert((clip.source.clone(), clip.source_in, clip.source_out)) {
            continue;
        }
        let record = project.source_record(&clip.source).ok_or_else(|| {
            ProjectError::BadInput(format!("caption placement source {} missing", clip.source))
        })?;
        let start = clip.source_in.to_units(1000);
        let duration = (clip.source_out.to_units(1000) - start).max(1);
        for fraction in [1, 2, 3] {
            let at = start + duration * fraction / 4;
            let mut command = FfmpegCommand::new();
            command
                .texts(["-v", "error", "-ss", &format!("{:.3}", at as f64 / 1000.0)])
                .input(project.source_path(record))
                .texts([
                    "-frames:v", "1", "-vf",
                    &format!("scale={SAMPLE_WIDTH}:{SAMPLE_HEIGHT}:force_original_aspect_ratio=decrease,pad={SAMPLE_WIDTH}:{SAMPLE_HEIGHT}:(ow-iw)/2:(oh-ih)/2,setsar=1,format=rgb24"),
                    "-f", "rawvideo", "-",
                ]);
            let output = spawn_ffmpeg(
                &tools.ffmpeg,
                &command,
                StdioPolicy {
                    stdin: StdioMode::Null,
                    stdout: StdioMode::Piped,
                    stderr: StdioMode::Piped,
                },
            )
            .and_then(wait_with_output)
            .map_err(|e| ProjectError::io("sampling caption placement", e))?;
            if !output.status.success() {
                return Err(ProjectError::BadInput(format!(
                    "caption frame sampling failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                )));
            }
            let rows =
                band_text_rows(&output.stdout, SAMPLE_WIDTH, SAMPLE_HEIGHT).ok_or_else(|| {
                    ProjectError::BadInput("caption sample is not a complete RGB frame".into())
                })?;
            let gray: Vec<_> = output
                .stdout
                .as_chunks::<3>()
                .0
                .iter()
                .map(|p| ((p[0] as u32 * 77 + p[1] as u32 * 150 + p[2] as u32 * 29) / 256) as u8)
                .collect();
            let edges = band_edges(&gray, SAMPLE_WIDTH, SAMPLE_HEIGHT).ok_or_else(|| {
                ProjectError::BadInput("caption sample is not a complete grayscale frame".into())
            })?;
            total[0] += edges[0];
            total[1] += edges[1];
            text_rows[0] += rows[0];
            text_rows[1] += rows[1];
            evidence.push(
                json!({"source": clip.source.as_str(), "source_ms": at, "band_edges": edges, "text_rows": rows}),
            );
        }
    }
    let top = prefers_upper_band(total, text_rows);
    Ok((
        top.then(|| "screen-safe-top".into()),
        json!({
            "method": "sampled_text_rows_and_edges", "band": if top { "top" } else { "bottom" },
            "band_edges": total, "text_rows": text_rows, "samples": evidence,
        }),
    ))
}
