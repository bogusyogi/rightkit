//! Automatic horizontal caption placement from fitted source frames: three samples per distinct
//! video clip range, over at most `MAX_CLIPS` ranges spread along the timeline. No source file
//! changes.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rightkit_captions::placement::{band_edges, band_text_rows, prefers_upper_band};
use rightkit_ffmpeg::FfmpegCommand;
use rightkit_timeline::Preset;
use serde_json::{json, Value};

use crate::worker::capture_ffmpeg_until;
use crate::{MediaTools, Project, ProjectError};

// Keep UI glyph strokes connected after fitting (48 px text on a 1920x1200 screen becomes about
// 17 px here, rather than about 9 px at the old sample size).
const SAMPLE_WIDTH: usize = 768;
const SAMPLE_HEIGHT: usize = 432;
/// Most clip ranges sampled for one render, so a timeline of hundreds of cuts stays bounded.
const MAX_CLIPS: usize = 40;
const FRAME_TIMEOUT: Duration = Duration::from_secs(30);

/// Which of `len` items to sample: all of them, or `max` spread evenly from the first.
fn spread(len: usize, max: usize) -> impl Iterator<Item = usize> {
    let count = len.min(max);
    (0..count).map(move |i| i * len / count)
}

/// The caption style a YouTube render without one should use, and the measured evidence.
/// Other presets keep their placement and give no evidence. The choice is one band for the whole
/// render, so clips that were not sampled are captioned like the rest. Ends with
/// [`ProjectError::RenderCancelled`] once `cancel` is set.
pub fn choose(
    project: &Project,
    tools: &MediaTools,
    preset: Preset,
    cancel: &Arc<AtomicBool>,
) -> Result<(Option<String>, Value), ProjectError> {
    let stop = || match cancel.load(Ordering::Relaxed) {
        true => Err(ProjectError::RenderCancelled),
        false => Ok(()),
    };
    if preset != Preset::YouTube {
        return Ok((None, Value::Null));
    }
    let mut seen = BTreeSet::new();
    let mut evidence = Vec::new();
    let mut total = [0.0; 2];
    let mut text_rows = [0; 2];
    let clips: Vec<_> = project
        .timeline()
        .video_tracks
        .iter()
        .flat_map(|t| &t.clips)
        .filter(|c| seen.insert((c.source.clone(), c.source_in, c.source_out)))
        .collect();
    for index in spread(clips.len(), MAX_CLIPS) {
        let clip = clips[index];
        let record = project.source_record(&clip.source).ok_or_else(|| {
            ProjectError::BadInput(format!("caption placement source {} missing", clip.source))
        })?;
        if crate::fsutil::on_network(&record.path) {
            return Err(ProjectError::BadInput(format!(
                "caption placement source {} is on a network path, which is not opened",
                clip.source
            )));
        }
        let start = clip.source_in.to_units(1000);
        let duration = (clip.source_out.to_units(1000) - start).max(1);
        for fraction in [1, 2, 3] {
            stop()?;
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
            let output = capture_ffmpeg_until(&tools.ffmpeg, &command, FRAME_TIMEOUT, cancel)?;
            if !output.status.success() {
                return Err(ProjectError::BadInput(format!(
                    "caption frame sampling failed: {}",
                    output.stderr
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
    stop()?;
    let top = prefers_upper_band(total, text_rows);
    Ok((
        top.then(|| "screen-safe-top".into()),
        json!({
            "method": "sampled_text_rows_and_edges", "band": if top { "top" } else { "bottom" },
            "band_edges": total, "text_rows": text_rows, "samples": evidence,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::{choose, spread};
    use crate::{MediaTools, ProjectError};
    use rightkit_timeline::Preset;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    #[test]
    fn a_cancelled_render_gets_no_caption_choice() {
        let dir = tempfile::tempdir().unwrap();
        let (project, _) =
            crate::testing::project_with_source(&dir.path().join("p"), b"audio").unwrap();
        let tools = MediaTools {
            ffmpeg: "no-such-ffmpeg".into(),
            ffprobe: "no-such-ffprobe".into(),
        };
        let cancelled = Arc::new(AtomicBool::new(true));
        let chosen = choose(&project, &tools, Preset::YouTube, &cancelled);
        assert!(matches!(chosen, Err(ProjectError::RenderCancelled)));
    }

    #[test]
    fn a_long_timeline_is_sampled_at_a_bounded_number_of_clips() {
        assert_eq!(spread(3, 40).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(spread(100, 4).collect::<Vec<_>>(), [0, 25, 50, 75]);
        assert_eq!(spread(0, 4).count(), 0);
    }
}
