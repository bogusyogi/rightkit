//! Video scopes of one frame: a luma waveform and a vectorscope PNG, plus the `signalstats` numbers
//! of the same frame.

use std::path::Path;

use rightkit_ffmpeg::FfmpegCommand;
use serde::{Deserialize, Serialize};

use crate::{run_media_capture, ColorError};

/// Luma at or beyond these 8-bit limited-range rails counts as clipped.
const LUMA_LOW: f64 = 16.0;
const LUMA_HIGH: f64 = 235.0;

/// The `signalstats` numbers of one frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ScopeStats {
    pub y_min: f64,
    pub y_max: f64,
    pub y_avg: f64,
    pub sat_avg: f64,
    pub sat_max: f64,
}

impl ScopeStats {
    pub fn clipped_low(&self) -> bool {
        self.y_min <= LUMA_LOW
    }

    pub fn clipped_high(&self) -> bool {
        self.y_max >= LUMA_HIGH
    }
}

/// One frame to scope and where its two images go.
#[derive(Debug, Clone, Copy)]
pub struct ScopeRequest<'a> {
    pub media: &'a Path,
    /// Frame time; not negative.
    pub at_ms: i64,
    /// Width in px of both scopes; even.
    pub width: u32,
    /// The filter chain the frame goes through first (`null` for none).
    pub chain: &'a str,
    pub waveform: &'a Path,
    pub vectorscope: &'a Path,
}

/// `metadata=print` output of one frame -> the five statistics; every one must be present.
fn parse_stats(text: &str) -> Option<ScopeStats> {
    const KEYS: [&str; 5] = ["YMIN", "YMAX", "YAVG", "SATAVG", "SATMAX"];
    let mut found: [Option<f64>; 5] = [None; 5];
    for line in text.lines() {
        let Some((key, v)) = line
            .strip_prefix("lavfi.signalstats.")
            .and_then(|r| r.split_once('='))
        else {
            continue;
        };
        if let Some(i) = KEYS.iter().position(|k| *k == key) {
            found[i] = v.trim().parse::<f64>().ok();
        }
    }
    let [y_min, y_max, y_avg, sat_avg, sat_max] = found;
    Some(ScopeStats {
        y_min: y_min?,
        y_max: y_max?,
        y_avg: y_avg?,
        sat_avg: sat_avg?,
        sat_max: sat_max?,
    })
}

/// One ffmpeg run: the frame through the chain, written as a luma waveform (column mode, lowpass,
/// IRE graticule) and a vectorscope (`color2`, colour graticule) PNG. The waveform is `width` x 256,
/// the vectorscope is 256 x 256 scaled up to `width` x `width`. `None` when there is no frame at
/// that time.
pub fn render_scopes(
    ffmpeg: &Path,
    request: &ScopeRequest<'_>,
) -> Result<Option<ScopeStats>, ColorError> {
    let ScopeRequest {
        media,
        at_ms,
        width,
        chain,
        waveform,
        vectorscope,
    } = *request;
    let ss = format!("{}.{:03}", at_ms / 1000, at_ms % 1000);
    let graph = format!(
        "[0:v:0]{chain},scale={width}:-2,format=yuv420p,split=3[a][b][c];\
         [a]waveform=mode=column:filter=lowpass:display=overlay:intensity=0.2:graticule=green:\
         flags=numbers+dots:scale=ire[w];\
         [b]vectorscope=mode=color2:graticule=color:intensity=0.1:flags=name,\
         scale={width}:{width}:flags=neighbor[v];\
         [c]signalstats,metadata=print:file=-[s]"
    );
    let mut cmd = FfmpegCommand::new();
    cmd.texts([
        "-hide_banner",
        "-nostdin",
        "-y",
        "-loglevel",
        "error",
        "-ss",
        &ss,
        "-i",
    ]);
    cmd.path(media);
    cmd.texts(["-an", "-filter_complex", &graph]);
    for (label, out) in [("[w]", waveform), ("[v]", vectorscope)] {
        cmd.texts([
            "-map",
            label,
            "-frames:v",
            "1",
            "-update",
            "1",
            "-f",
            "image2",
        ]);
        cmd.path(out);
    }
    cmd.texts(["-map", "[s]", "-frames:v", "1", "-f", "null", "-"]);
    let out = run_media_capture(ffmpeg, &cmd)?;
    if !out.status.success() {
        return Err(ColorError::Process(format!(
            "scopes pass exited with {}: {}",
            out.status,
            out.stderr.trim()
        )));
    }
    Ok(parse_stats(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_need_all_five_numbers() {
        let line = |key: &str, v: &str| format!("lavfi.signalstats.{key}={v}\n");
        let four = [
            ("YMIN", "16"),
            ("YMAX", "200"),
            ("YAVG", "90"),
            ("SATAVG", "20"),
        ]
        .map(|(k, v)| line(k, v))
        .concat();
        assert_eq!(parse_stats(&four), None);
        let all = parse_stats(&(four + &line("SATMAX", "80"))).expect("five numbers");
        assert!(all.clipped_low() && !all.clipped_high());
    }
}
