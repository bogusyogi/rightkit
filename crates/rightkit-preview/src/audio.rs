//! Preview audio: a feeder thread decodes the timeline mix in bounded chunks into
//! `rightkit_audio::playback::OutputSession`, resampled to the chosen speed.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rightkit_audio::playback::{OutputControl, OutputSession};
use rightkit_compose::native::AudioStreamer;
use serde_json::{json, Value};

/// Decode-ahead granularity: 2 s of mix per ffmpeg pass.
const AUDIO_CHUNK: i64 = 96_000;

/// Preview output gain as `f32` bits in `0.0..=1.0`. Process-wide so the
/// chosen volume survives session reopen; exports never read it.
static PLAYBACK_GAIN: AtomicU32 = AtomicU32::new(0x3f80_0000);

/// Sets preview output gain. `value` is clamped to `0.0..=1.0` (non-finite maps to
/// mute); `0.0` mutes. Returns the stored gain. Playback path only: no export reads it.
pub fn set_gain(value: f64) -> f64 {
    let gain = if value.is_finite() {
        value.clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    PLAYBACK_GAIN.store(gain.to_bits(), Ordering::Relaxed);
    f64::from(gain)
}

fn sync_preview_gain(control: &OutputControl) -> Result<(), String> {
    let gain = f32::from_bits(PLAYBACK_GAIN.load(Ordering::Relaxed));
    control.set_volume(gain).map_err(|e| e.to_string())?;
    let muted = gain == 0.0;
    control.set_muted(muted);
    Ok(())
}

/// Timeline coordinates for the device clock since its last flush.
/// The producer checks `generation` under this lock before pushing, so a seek
/// cannot enqueue stale decode work after flushing the output queue.
struct AudioTimeline {
    origin: f64,
    speed: f64,
    generation: u64,
}

impl AudioTimeline {
    fn cursor(&self, control: &OutputControl, mix_rate: i64, mix_len: i64) -> i64 {
        (self.origin + control.position().as_secs_f64() * mix_rate as f64 * self.speed)
            .clamp(0.0, mix_len as f64) as i64
    }
}

/// The mix producer and timeline mapping. `OutputSession` alone owns
/// output buffering, device lifetime, pause/mute, latency and recovery.
pub(crate) struct PreviewAudio {
    control: OutputControl,
    timeline: Arc<Mutex<AudioTimeline>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    mix_rate: i64,
    mix_len: i64,
}

impl PreviewAudio {
    pub(crate) fn cursor_samples(&self) -> i64 {
        self.timeline
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cursor(&self.control, self.mix_rate, self.mix_len)
    }

    pub(crate) fn start(streamer: AudioStreamer, mix_rate: i64) -> Result<Self, String> {
        if mix_rate <= 0 {
            return Err("preview mix sample rate must be positive".to_string());
        }
        let mix_len = streamer.total_frames();
        let timeline = Arc::new(Mutex::new(AudioTimeline {
            origin: 0.0,
            speed: 1.0,
            generation: 0,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<Result<OutputControl, String>>();
        // OutputSession stays on its producer thread: native streams need not be Send.
        let join = thread::Builder::new()
            .name("preview-mix".to_string())
            .spawn({
                let timeline = Arc::clone(&timeline);
                let stop = Arc::clone(&stop);
                move || {
                    let output = OutputSession::open(None).map_err(|e| e.to_string());
                    let output = match output {
                        Ok(output) => output,
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            return;
                        }
                    };
                    output.pause();
                    if let Err(e) = sync_preview_gain(&output) {
                        let _ = tx.send(Err(e));
                        return;
                    }
                    if tx.send(Ok(output.control())).is_err() {
                        return;
                    }
                    if let Err(e) = feed_preview_mix(output, streamer, mix_rate, timeline, stop) {
                        eprintln!("preview audio feed failed: {e}");
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let opened = rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|e| e.to_string())
            .and_then(|result| result);
        let control = match opened {
            Ok(control) => control,
            Err(e) => {
                stop.store(true, Ordering::Relaxed);
                let _ = join.join();
                return Err(e);
            }
        };
        Ok(Self {
            control,
            timeline,
            stop,
            join: Some(join),
            mix_rate,
            mix_len,
        })
    }

    pub(crate) fn set_speed(&self, speed: f32) {
        let mut timeline = self.timeline.lock().unwrap_or_else(|e| e.into_inner());
        if timeline.speed != f64::from(speed) {
            timeline.origin = timeline.cursor(&self.control, self.mix_rate, self.mix_len) as f64;
            self.control.flush();
            timeline.speed = f64::from(speed);
            timeline.generation = timeline.generation.wrapping_add(1);
        }
    }

    pub(crate) fn set_playing(&self, playing: bool) {
        if playing {
            self.control.resume();
        } else {
            self.control.pause();
        }
    }

    pub(crate) fn seek_samples(&self, samples: i64) {
        let mut timeline = self.timeline.lock().unwrap_or_else(|e| e.into_inner());
        self.control.flush();
        timeline.origin = samples.clamp(0, self.mix_len) as f64;
        timeline.generation = timeline.generation.wrapping_add(1);
    }

    pub(crate) fn stats(&self) -> Value {
        let stats = self.control.stats();
        json!({
            "underruns": stats.underruns,
            "underrun_samples": stats.underrun_samples,
            "overruns": stats.overruns,
            "overrun_samples": stats.overrun_samples,
            "stream_errors": stats.stream_errors,
            "recoveries": stats.recoveries,
            "queued_samples": stats.queued_samples,
            "needs_recovery": stats.needs_recovery,
        })
    }
}

impl Drop for PreviewAudio {
    fn drop(&mut self) {
        self.control.pause();
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// Decode the timeline mix, then interpolate into the device's rate/channels
/// at the selected speed before pushing. Memory is bounded by one decode
/// chunk plus the output capacity, independent of timeline length.
fn feed_preview_mix(
    mut output: OutputSession,
    streamer: AudioStreamer,
    mix_rate: i64,
    timeline: Arc<Mutex<AudioTimeline>>,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    let format = output.format();
    let channels = usize::from(format.channels);
    let mix_len = streamer.total_frames() as f64;
    let mut generation = u64::MAX;
    let mut next_frame = 0.0_f64;
    let mut next_recovery = Instant::now();
    let mut recovery_error = None;
    while !stop.load(Ordering::Relaxed) {
        sync_preview_gain(&output)?;
        if output.stats().needs_recovery {
            if Instant::now() >= next_recovery {
                match output.recover() {
                    Ok(_) => recovery_error = None,
                    Err(e) => {
                        let error = e.to_string();
                        if recovery_error.as_ref() != Some(&error) {
                            eprintln!("preview audio recovery failed: {error}");
                            recovery_error = Some(error);
                        }
                    }
                }
                next_recovery = Instant::now() + Duration::from_millis(250);
            }
            thread::sleep(Duration::from_millis(15));
            continue;
        }
        let (current_generation, origin, speed) = {
            let state = timeline.lock().unwrap_or_else(|e| e.into_inner());
            (state.generation, state.origin, state.speed)
        };
        if generation != current_generation {
            generation = current_generation;
            next_frame = origin;
        }
        let free_frames = output.free_samples() / channels;
        if output.is_paused() || free_frames == 0 || next_frame >= mix_len {
            thread::sleep(Duration::from_millis(15));
            continue;
        }
        let step = speed * mix_rate as f64 / f64::from(format.sample_rate);
        let chunk_frames = ((AUDIO_CHUNK as f64 / step).floor() as usize).max(1);
        // Refill in substantial windows instead of spawning FFmpeg per device callback.
        let refill_frames = (format.capacity_samples / channels / 2)
            .max(1)
            .min(chunk_frames);
        if free_frames < refill_frames {
            thread::sleep(Duration::from_millis(15));
            continue;
        }
        let frames = free_frames
            .min(chunk_frames)
            .min(((mix_len - next_frame) / step).ceil() as usize);
        let start = next_frame.floor() as i64;
        let fraction = next_frame - start as f64;
        // Include the neighbour needed to interpolate the last output frame.
        let source_frames = (fraction + (frames - 1) as f64 * step).floor() as usize + 2;
        let decoded = streamer
            .decode_range(start, source_frames)
            .map_err(|e| e.to_string())?;
        let mut converted = Vec::with_capacity(frames * channels);
        for frame in 0..frames {
            let source = fraction + frame as f64 * step;
            let index = source.floor() as usize;
            let t = (source - index as f64) as f32;
            for channel in 0..channels {
                let c = channel.min(1);
                let a = decoded[index * 2 + c];
                let b = decoded[(index + 1) * 2 + c];
                converted.push(a + (b - a) * t);
            }
        }
        let state = timeline.lock().unwrap_or_else(|e| e.into_inner());
        if state.generation != generation || stop.load(Ordering::Relaxed) || output.is_paused() {
            continue;
        }
        // Controls may have changed while FFmpeg decoded this window.
        sync_preview_gain(&output)?;
        let accepted = output.push_samples(&converted);
        // A partial push retries from the first unaccepted timeline frame.
        next_frame += (accepted / channels) as f64 * step;
        drop(state);
    }
    Ok(())
}
