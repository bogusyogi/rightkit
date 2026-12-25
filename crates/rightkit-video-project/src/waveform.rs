//! Summaries of a source's decoded audio: the per-10 ms RMS envelope the editorial engine reads,
//! and `media.waveform`, the cached peak bars an editor timeline draws.
//!
//! Requires the `engine-commands` feature.

use std::path::Path;

use rightkit_cache::{Config as CacheConfig, DiskCache, Key as CacheKey};
use rightkit_engine_host::env::Env;
use rightkit_ffmpeg::mono16k::stream_16k_mono;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::engine::{bad, find_source, io_err, media_tools};
use crate::source::verify_record;
use crate::{Access, Project, ProjectError};

/// RMS level of each 10 ms frame of 16 kHz mono samples, starting at sample 0. A short last frame
/// is averaged over the samples it has.
pub fn rms_envelope(samples: &[f32]) -> Vec<f32> {
    let mut envelope = RmsEnvelope::default();
    envelope.push(samples);
    envelope.finish()
}

/// [`rms_envelope`] for samples that arrive in pieces.
#[derive(Debug, Default)]
pub struct RmsEnvelope {
    sum: f32,
    count: usize,
    frames: Vec<f32>,
}

impl RmsEnvelope {
    pub fn push(&mut self, samples: &[f32]) {
        for s in samples {
            self.sum += s * s;
            self.count += 1;
            if self.count == 160 {
                self.close();
            }
        }
    }

    pub fn finish(mut self) -> Vec<f32> {
        if self.count > 0 {
            self.close();
        }
        self.frames
    }

    fn close(&mut self) {
        self.frames.push((self.sum / self.count as f32).sqrt());
        self.sum = 0.0;
        self.count = 0;
    }
}

/// Samples per entry of the loudest-sample list: 1 ms at 16 kHz.
const BLOCK: u64 = 16;

/// The sample bar `i` starts at: `i / bars` of the way through, so edge `bars` is the end.
fn bar_edge(i: usize, samples: u64, bars: usize) -> u64 {
    (i as u128 * u128::from(samples) / bars as u128) as u64
}

/// The peak of each of `bars` equal spans of `samples` samples, from the loudest sample of each
/// block. A block cut by an edge counts for both bars, so no bar is empty.
fn peaks(loudest: &[f32], samples: u64, bars: usize) -> Vec<f32> {
    (0..bars)
        .map(|i| {
            let start = bar_edge(i, samples, bars);
            let end = bar_edge(i + 1, samples, bars).max(start + 1);
            let from = (start / BLOCK) as usize;
            let to = end.div_ceil(BLOCK) as usize;
            loudest[from.min(loudest.len())..to.min(loudest.len())]
                .iter()
                .fold(0f32, |m, s| m.max(s.abs()))
        })
        .collect()
}

/// `media.waveform {dir, source, bars?}`: max-bucketed peak waveform (0..1). Decodes through the
/// host's ffmpeg (16 kHz mono PCM), buckets to `bars` (default 600), cached in `.cache/waveform`
/// (rightkit-cache, keyed by source and bars; the source is BLAKE3-immutable so the key is
/// stable). Dry-run computes but writes no cache entry.
pub fn m_media_waveform(
    dir: &Path,
    params: &Value,
    env: &Env,
    ffmpeg_variants: &[&str],
    dry_run: bool,
) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        source: String,
        bars: Option<usize>,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let bars = q.bars.unwrap_or(600).clamp(16, 8192);
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?.clone();
    let cache_root = p.dir.join(".cache").join("waveform");
    let key = waveform_key(record.id.as_str(), bars);
    // A dry run writes nothing: it reads an existing cache through the read-only
    // handle (no temp cleanup, no trim) and skips a missing one.
    let cache = if dry_run {
        if cache_root.is_dir() {
            Some(open_waveform_cache_read_only(&cache_root)?)
        } else {
            None
        }
    } else {
        Some(open_waveform_cache(&cache_root)?)
    };
    if let Some(bytes) = cache.as_ref().and_then(|c| c.get(&key)) {
        let peaks: Vec<f32> = serde_json::from_slice(&bytes)
            .map_err(|e| ProjectError::Corrupt(format!("{}: {e}", cache_root.display())))?;
        return Ok(json!({
            "status": "ok",
            "source": record.id.as_str(),
            "bars": bars,
            "peaks": peaks,
            "cached": true,
        }));
    }
    // The peaks are cached under the source's content id: decode only a file that still has it.
    let media = verify_record(&p, &record)?;
    let tools = media_tools(env)?;
    // The loudest sample of each millisecond: enough for any bar count, without holding the audio.
    let mut loudest = Vec::new();
    let (mut peak, mut count, mut samples) = (0f32, 0u64, 0u64);
    stream_16k_mono(&tools.ffmpeg, ffmpeg_variants, &media, &mut |piece| {
        for s in piece {
            peak = peak.max(s.abs());
            count += 1;
            samples += 1;
            if count == BLOCK {
                loudest.push(peak);
                (peak, count) = (0.0, 0);
            }
        }
    })
    .map_err(|e| bad(format!("decoding {} for waveform: {e}", media.display())))?;
    if count > 0 {
        loudest.push(peak);
    }
    let peaks = peaks(&loudest, samples, bars);
    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "status": "ok",
            "source": record.id.as_str(),
            "bars": bars,
            "peaks": peaks,
        }));
    }
    if let Some(cache) = &cache {
        let mut bytes = serde_json::to_vec_pretty(&peaks)
            .map_err(|e| bad(format!("serialising waveform: {e}")))?;
        bytes.push(b'\n');
        cache
            .put(&key, &bytes)
            .map_err(io_err(format!("writing {}", cache_root.display())))?;
    }
    Ok(json!({
        "status": "ok",
        "source": record.id.as_str(),
        "bars": bars,
        "peaks": peaks,
        "cached": false,
    }))
}

/// Waveform cache size cap. Entries are regenerable, so eviction only costs a recompute.
const WAVEFORM_CACHE_MAX_BYTES: u64 = 256 * 1024 * 1024;

fn open_waveform_cache(root: &Path) -> Result<DiskCache, ProjectError> {
    DiskCache::open(root, CacheConfig::new(WAVEFORM_CACHE_MAX_BYTES))
        .map_err(io_err(format!("opening {}", root.display())))
}

/// Dry-run form: indexes an existing cache with zero filesystem writes. The root must exist.
fn open_waveform_cache_read_only(root: &Path) -> Result<DiskCache, ProjectError> {
    DiskCache::open_read_only(root).map_err(io_err(format!("opening {}", root.display())))
}

/// One waveform per (source, bars). Grouped by source so a source's peaks can be invalidated together.
fn waveform_key(source_id: &str, bars: usize) -> CacheKey {
    let bars = bars.to_string();
    CacheKey::grouped(&[source_id], &[bars.as_str()])
}

#[cfg(test)]
mod tests {
    use super::{bar_edge, m_media_waveform, peaks, rms_envelope, BLOCK};
    use crate::ProjectError;
    use rightkit_engine_host::env::Env;
    use serde_json::json;

    #[test]
    fn a_replaced_source_file_is_refused_before_any_decode() {
        let dir = tempfile::tempdir().unwrap();
        let (project, record) = crate::testing::project_with_source(dir.path(), b"one").unwrap();
        std::fs::write(project.source_path(&record), b"two").unwrap();
        drop(project);
        let suite = rightkit_roots::Suite::per_run_temp("video-project-waveform").unwrap();
        let env = Env::new("windows", None, suite.app_root("app").unwrap(), None);
        let params = json!({"source": record.id.as_str()});
        let refused = m_media_waveform(dir.path(), &params, &env, &[], false);
        assert!(matches!(
            refused,
            Err(ProjectError::SourceHashMismatch { .. })
        ));
    }

    #[test]
    fn envelope_has_one_rms_value_per_10_ms_and_keeps_a_short_tail() {
        let mut samples = vec![0.5f32; 160];
        samples.extend([-1.0f32; 3]);
        assert_eq!(rms_envelope(&samples), vec![0.5, 1.0]);
        assert!(rms_envelope(&[]).is_empty());
    }

    #[test]
    fn an_envelope_fed_in_pieces_is_the_envelope_of_the_whole() {
        let samples: Vec<f32> = (0..500).map(|i| (i as f32 / 500.0) - 0.5).collect();
        let mut pieces = super::RmsEnvelope::default();
        samples.chunks(7).for_each(|p| pieces.push(p));
        assert_eq!(pieces.finish(), rms_envelope(&samples));
    }

    #[test]
    fn peaks_are_the_loudest_sample_of_each_bar_and_silent_with_no_audio() {
        assert_eq!(peaks(&[0.1, -0.9, 0.3, 0.2], 64, 2), vec![0.9, 0.3]);
        assert_eq!(peaks(&[0.4, 0.5], 32, 4), vec![0.4, 0.4, 0.5, 0.5]);
        assert_eq!(peaks(&[], 0, 2), vec![0.0, 0.0]);
    }

    #[test]
    fn every_bar_is_filled_and_the_last_edge_is_the_end() {
        for seconds in [5u64, 3 * 60 * 60] {
            let samples = seconds * 16_000;
            let loudest = vec![0.5f32; samples.div_ceil(BLOCK) as usize];
            for bars in [16, 600, 8192] {
                assert_eq!(bar_edge(bars, samples, bars), samples);
                assert!(
                    (0..bars).all(|i| bar_edge(i, samples, bars) < bar_edge(i + 1, samples, bars))
                );
                assert!(peaks(&loudest, samples, bars).iter().all(|p| *p == 0.5));
            }
        }
    }
}
