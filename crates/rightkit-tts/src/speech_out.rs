//! Speech out: say an answer aloud, one utterance at a time, each with its own stop.
//!
//! [`Speaker`] takes text (the `text` of a Pulse answer written with `reply: "speech"`), splits it into
//! sentences, synthesises them one at a time and queues each to the audio sink as soon as it is ready, so
//! the first sentence is audible while the rest is still being made. Every [`speak`](Speaker::speak)
//! returns an [`UtteranceId`]; [`stop`](Speaker::stop) ends that utterance at once, whether it is
//! playing or still waiting, and leaves the others. [`stop_all`](Speaker::stop_all) is the barge-in: it
//! returns after the audio is flushed, so capture can start without the agent's voice in it.
//!
//! The synthesiser and the sink are traits. Adapters for the Qwen worker (`client`), the OS voice
//! (`system`) and a cpal output (`playback`) are below. Nothing here opens a microphone.
//!
//! Measured, not assumed: [`SpeechEvent::FirstAudio`] gives the time from `speak` to the first samples
//! queued. Device latency (`OutputControl::latency`) comes on top. Neither has been measured on the
//! Mac or the Dell.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Longest sentence chunk handed to the synthesiser, in characters.
const MAX_CHUNK_CHARS: usize = 220;
/// How long the speaking thread waits for room in a full sink, or for playout to finish.
const POLL: Duration = Duration::from_millis(10);

/// Names one utterance for its stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UtteranceId(pub u64);

/// Mono audio from a synthesiser.
#[derive(Debug, Clone)]
pub struct SpeechAudio {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

/// Makes audio for one sentence. Runs on the speaking thread.
pub trait SpeechSynth {
    fn synthesize(&mut self, text: &str) -> Result<SpeechAudio, String>;
}

/// Where audio goes. Runs on the speaking thread, so it need not be `Send`.
pub trait SpeechSink {
    /// Rate of the mono samples [`push`](Self::push) takes.
    fn sample_rate(&self) -> u32;
    /// Queue mono samples; returns how many were accepted (the rest are refused because the queue is
    /// full and are offered again).
    fn push(&mut self, samples: &[f32]) -> usize;
    /// Mono samples queued and not yet played.
    fn queued(&self) -> usize;
    /// Periodic upkeep (device recovery, idle release). Called while the thread waits.
    fn service(&mut self) {}
}

/// What other threads may call to stop at once. Both must be safe to call while the speaking thread is
/// inside `synthesize` or `push`.
#[derive(Clone)]
pub struct StopHooks {
    /// Interrupt a synthesis in flight (the Qwen worker's `cancel_active`); a no-op where there is none.
    pub cancel_synthesis: Arc<dyn Fn() + Send + Sync>,
    /// Drop everything queued in the sink (`OutputControl::flush`).
    pub flush_audio: Arc<dyn Fn() + Send + Sync>,
}

/// What a [`Speaker`] reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeechEvent {
    /// The first samples of the utterance were queued, `after_ms` after `speak`.
    FirstAudio {
        id: UtteranceId,
        after_ms: u64,
    },
    /// All of it was played.
    Finished {
        id: UtteranceId,
    },
    /// It was stopped, playing or waiting.
    Stopped {
        id: UtteranceId,
    },
    Failed {
        id: UtteranceId,
        message: String,
    },
}

/// The pieces a [`Speaker`] needs, built on the speaking thread (an audio output is often not `Send`).
pub struct SpeechEngine {
    pub synth: Box<dyn SpeechSynth>,
    pub sink: Box<dyn SpeechSink>,
    pub hooks: StopHooks,
}

struct Job {
    id: UtteranceId,
    text: String,
    submitted: Instant,
}

#[derive(Default)]
struct State {
    active: Option<UtteranceId>,
    stopped: HashSet<u64>,
    /// Every id below this is stopped (`stop_all`).
    floor: u64,
    /// Number of `cut()` hook invocations currently executing outside the lock.
    cuts_in_flight: usize,
    /// Generation incremented whenever a `cut()` begins.
    cut_generation: u64,
    /// Last `cut_generation` drained by the worker before advancing to the next utterance.
    drained_generation: u64,
}

impl State {
    fn is_stopped(&self, id: UtteranceId) -> bool {
        id.0 < self.floor || self.stopped.contains(&id.0)
    }
}

#[derive(Default)]
struct SharedState {
    state: Mutex<State>,
    cut_done: Condvar,
}

struct CutGuard<'a> {
    shared: &'a SharedState,
}

impl Drop for CutGuard<'_> {
    fn drop(&mut self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.cuts_in_flight = state.cuts_in_flight.saturating_sub(1);
        self.shared.cut_done.notify_all();
    }
}

/// Speaks utterances in order on one thread.
pub struct Speaker {
    jobs: Sender<Job>,
    shared: Arc<SharedState>,
    hooks: StopHooks,
    next_id: AtomicU64,
}

impl Speaker {
    /// Start the speaking thread. `build` runs on that thread and makes the synthesiser, sink and stop
    /// hooks; its error is returned here. Events go to `events`.
    pub fn start<F>(build: F, events: Sender<SpeechEvent>) -> Result<Self, String>
    where
        F: FnOnce() -> Result<SpeechEngine, String> + Send + 'static,
    {
        let (jobs, job_rx) = channel::<Job>();
        let (ready_tx, ready_rx) = channel::<Result<StopHooks, String>>();
        let shared = Arc::new(SharedState::default());
        let thread_shared = Arc::clone(&shared);
        thread::Builder::new()
            .name("rightkit-speech-out".to_string())
            .spawn(move || match build() {
                Ok(engine) => {
                    let _ = ready_tx.send(Ok(engine.hooks.clone()));
                    run(engine, &thread_shared, &job_rx, &events);
                }
                Err(message) => {
                    let _ = ready_tx.send(Err(message));
                }
            })
            .map_err(|error| format!("speech thread: {error}"))?;
        let hooks = ready_rx
            .recv()
            .map_err(|_| "speech thread ended before it was ready".to_string())??;
        Ok(Self {
            jobs,
            shared,
            hooks,
            next_id: AtomicU64::new(1),
        })
    }

    /// Queue `text` behind what is already being said. Returns the id to stop it with.
    pub fn speak(&self, text: impl Into<String>) -> UtteranceId {
        let id = UtteranceId(self.next_id.fetch_add(1, Ordering::SeqCst));
        let _ = self.jobs.send(Job {
            id,
            text: text.into(),
            submitted: Instant::now(),
        });
        id
    }

    /// Stop one utterance at once: if it is playing, synthesis is interrupted and the queued audio
    /// dropped before this returns; if it is waiting, it will not start. Others are untouched. Stopping
    /// speech does not cancel the task whose answer it was.
    pub fn stop(&self, id: UtteranceId) {
        let should_cut = {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.stopped.insert(id.0);
            if state.active == Some(id) {
                state.cuts_in_flight += 1;
                state.cut_generation = state.cut_generation.wrapping_add(1);
                true
            } else {
                false
            }
        };
        if should_cut {
            self.cut();
        }
    }

    /// Stop everything, playing and waiting: the barge-in. Returns after the audio is flushed.
    pub fn stop_all(&self) {
        let should_cut = {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.floor = self.next_id.load(Ordering::SeqCst);
            state.stopped.clear();
            if state.active.is_some() || state.cuts_in_flight > 0 {
                state.cuts_in_flight += 1;
                state.cut_generation = state.cut_generation.wrapping_add(1);
                true
            } else {
                false
            }
        };
        if should_cut {
            self.cut();
        }
    }

    /// Whether an utterance is being said now.
    pub fn is_speaking(&self) -> bool {
        self.shared
            .state
            .lock()
            .map(|state| state.active.is_some())
            .unwrap_or(false)
    }

    fn cut(&self) {
        let _guard = CutGuard {
            shared: &self.shared,
        };
        (self.hooks.cancel_synthesis)();
        (self.hooks.flush_audio)();
    }
}

enum Outcome {
    Finished,
    Stopped,
    Failed(String),
}

fn wait_and_begin(engine: &SpeechEngine, shared: &SharedState, id: UtteranceId) -> bool {
    let mut state = shared
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    loop {
        state = shared
            .cut_done
            .wait_while(state, |s| s.cuts_in_flight > 0)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.drained_generation != state.cut_generation {
            let generation = state.cut_generation;
            drop(state);
            // Drain any audio pushed while the previous cut raced the worker, outside the lock
            // and before the next utterance can start.
            (engine.hooks.flush_audio)();
            state = shared
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.cuts_in_flight > 0 || state.cut_generation != generation {
                continue;
            }
            state.drained_generation = generation;
        }
        if state.is_stopped(id) {
            return false;
        }
        state.active = Some(id);
        return true;
    }
}

fn run(
    mut engine: SpeechEngine,
    shared: &Arc<SharedState>,
    jobs: &Receiver<Job>,
    events: &Sender<SpeechEvent>,
) {
    while let Ok(job) = jobs.recv() {
        let id = job.id;
        let stopped = |shared: &Arc<SharedState>| {
            shared
                .state
                .lock()
                .map(|state| state.is_stopped(id))
                .unwrap_or(true)
        };
        let outcome = if !wait_and_begin(&engine, shared, id) {
            Outcome::Stopped
        } else {
            let outcome = speak_one(&mut engine, &job, &|| stopped(shared), events);
            let mut state = shared
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.active = None;
            outcome
        };
        if matches!(outcome, Outcome::Stopped) {
            // A push that raced the stop's flush must not play.
            (engine.hooks.flush_audio)();
        }
        {
            let mut state = shared
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.stopped.remove(&id.0);
        }
        let event = match outcome {
            Outcome::Finished => SpeechEvent::Finished { id },
            Outcome::Stopped => SpeechEvent::Stopped { id },
            Outcome::Failed(message) => SpeechEvent::Failed { id, message },
        };
        let _ = events.send(event);
    }
}

fn speak_one(
    engine: &mut SpeechEngine,
    job: &Job,
    stopped: &dyn Fn() -> bool,
    events: &Sender<SpeechEvent>,
) -> Outcome {
    let rate = engine.sink.sample_rate();
    let mut first_audio = true;
    for sentence in split_sentences(&job.text, MAX_CHUNK_CHARS) {
        if stopped() {
            return Outcome::Stopped;
        }
        let audio = match engine.synth.synthesize(&sentence) {
            Ok(audio) => audio,
            Err(_) if stopped() => return Outcome::Stopped,
            Err(message) => return Outcome::Failed(message),
        };
        let mono = resample_linear(&audio.samples, audio.sample_rate, rate);
        let mut offset = 0;
        while offset < mono.len() {
            if stopped() {
                return Outcome::Stopped;
            }
            let accepted = engine.sink.push(&mono[offset..]);
            if accepted > 0 && first_audio {
                first_audio = false;
                let _ = events.send(SpeechEvent::FirstAudio {
                    id: job.id,
                    after_ms: job.submitted.elapsed().as_millis() as u64,
                });
            }
            offset += accepted;
            if accepted == 0 {
                engine.sink.service();
                thread::sleep(POLL);
            }
        }
    }
    while engine.sink.queued() > 0 {
        if stopped() {
            return Outcome::Stopped;
        }
        engine.sink.service();
        thread::sleep(POLL);
    }
    Outcome::Finished
}

/// Split `text` into sentences (`.`, `!`, `?` or a line break ends one), breaking a long one at a space
/// once it passes `max_chars`. Empty pieces are dropped.
pub fn split_sentences(text: &str, max_chars: usize) -> Vec<String> {
    let max_chars = max_chars.max(20);
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\n' {
            push_trimmed(&mut out, &mut current);
            continue;
        }
        current.push(c);
        let sentence_end =
            matches!(c, '.' | '!' | '?') && chars.peek().is_none_or(|next| next.is_whitespace());
        let too_long = c == ' ' && current.chars().count() >= max_chars;
        if sentence_end || too_long {
            push_trimmed(&mut out, &mut current);
        }
    }
    push_trimmed(&mut out, &mut current);
    out
}

fn push_trimmed(out: &mut Vec<String>, current: &mut String) {
    let piece = current.trim();
    if !piece.is_empty() {
        out.push(piece.to_string());
    }
    current.clear();
}

/// Linear-interpolation resample of mono audio. Speech-grade, not music-grade.
pub fn resample_linear(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || from == 0 || to == 0 || samples.is_empty() {
        return samples.to_vec();
    }
    let out_len = (samples.len() as u64 * u64::from(to) / u64::from(from)) as usize;
    let step = f64::from(from) / f64::from(to);
    (0..out_len)
        .map(|i| {
            let position = i as f64 * step;
            let index = position as usize;
            let fraction = (position - index as f64) as f32;
            let a = samples[index.min(samples.len() - 1)];
            let b = samples[(index + 1).min(samples.len() - 1)];
            a + (b - a) * fraction
        })
        .collect()
}

fn pcm16_wav_to_audio(wav: &[u8]) -> Result<SpeechAudio, String> {
    let (sample_rate, pcm) =
        crate::wav::decode_pcm16(wav).ok_or_else(|| "expected a mono PCM16 WAV".to_string())?;
    if pcm.is_empty() || sample_rate == 0 {
        return Err("empty audio".to_string());
    }
    Ok(SpeechAudio {
        sample_rate,
        samples: pcm
            .iter()
            .map(|sample| f32::from(*sample) / f32::from(i16::MAX))
            .collect(),
    })
}

/// The Qwen3-TTS worker as a synthesiser.
#[cfg(feature = "client")]
pub struct QtsSynth {
    client: crate::client::QtsClient,
    options: crate::client::SynthOptions,
}

#[cfg(feature = "client")]
impl QtsSynth {
    pub fn new(client: crate::client::QtsClient, options: crate::client::SynthOptions) -> Self {
        Self { client, options }
    }

    /// The hook that interrupts a synthesis in flight; pass it as [`StopHooks::cancel_synthesis`].
    pub fn cancel_hook() -> Arc<dyn Fn() + Send + Sync> {
        Arc::new(crate::client::cancel_active)
    }
}

#[cfg(feature = "client")]
impl SpeechSynth for QtsSynth {
    fn synthesize(&mut self, text: &str) -> Result<SpeechAudio, String> {
        let result = self
            .client
            .synthesize(text, &self.options)
            .map_err(|error| error.to_string())?;
        pcm16_wav_to_audio(&result.wav)
    }
}

/// The OS voice (`say`, SAPI) as a synthesiser: no model, no download.
#[cfg(feature = "system")]
pub struct SystemSynth {
    options: crate::system::SystemTtsOptions,
}

#[cfg(feature = "system")]
impl SystemSynth {
    pub fn new(options: crate::system::SystemTtsOptions) -> Self {
        Self { options }
    }
}

#[cfg(feature = "system")]
impl SpeechSynth for SystemSynth {
    fn synthesize(&mut self, text: &str) -> Result<SpeechAudio, String> {
        let result = crate::system::SystemTts
            .synthesize(text, &self.options)
            .map_err(|error| error.to_string())?;
        pcm16_wav_to_audio(&result.wav)
    }
}

/// Maximum mono frames interleaved per `OutputSink::push` call so scratch storage stays bounded
/// regardless of sentence duration or output ring size.
#[cfg(any(feature = "playback", test))]
const MAX_PUSH_FRAMES: usize = 4096;

/// Interleave at most the available whole frames (capped at [`MAX_PUSH_FRAMES`]) into `scratch`
/// and submit them via `push_interleaved`. When no whole frame fits, still invokes
/// `push_interleaved(&[])` so device recovery on the underlying output session keeps running.
#[cfg(any(feature = "playback", test))]
fn push_bounded_interleaved(
    mono: &[f32],
    channels: usize,
    free_samples: usize,
    scratch: &mut Vec<f32>,
    mut push_interleaved: impl FnMut(&[f32]) -> usize,
) -> usize {
    let channels = channels.max(1);
    let frames = mono.len().min(free_samples / channels).min(MAX_PUSH_FRAMES);
    scratch.clear();
    if frames == 0 {
        return push_interleaved(&[]) / channels;
    }
    scratch.reserve(frames * channels);
    for &sample in &mono[..frames] {
        scratch.extend(std::iter::repeat_n(sample, channels));
    }
    push_interleaved(scratch) / channels
}

/// A cpal output as the sink. Every sample it queues is also written to the echo reference
/// (`rightkit_audio::echo::reference_tap`), so capture in the same process can take the agent's voice
/// out of the microphone.
#[cfg(feature = "playback")]
pub struct OutputSink {
    session: rightkit_audio::playback::OutputSession,
    rate: u32,
    channels: usize,
    capacity_samples: usize,
    scratch: Vec<f32>,
}

#[cfg(feature = "playback")]
impl OutputSink {
    /// Open `device` (`None` = the default output).
    pub fn open(device: Option<&str>) -> Result<Self, String> {
        let session = rightkit_audio::playback::OutputSession::open(device)
            .map_err(|error| error.to_string())?;
        let format = session.format();
        Ok(Self {
            rate: format.sample_rate,
            channels: usize::from(format.channels.max(1)),
            capacity_samples: format.capacity_samples,
            scratch: Vec::new(),
            session,
        })
    }

    /// The hook that drops everything queued; pass it as [`StopHooks::flush_audio`].
    pub fn flush_hook(&self) -> Arc<dyn Fn() + Send + Sync> {
        let control = self.session.control();
        Arc::new(move || control.flush())
    }
}

#[cfg(feature = "playback")]
impl SpeechSink for OutputSink {
    fn sample_rate(&self) -> u32 {
        self.rate
    }

    fn push(&mut self, samples: &[f32]) -> usize {
        let free = self.session.free_samples();
        let accepted = push_bounded_interleaved(
            samples,
            self.channels,
            free,
            &mut self.scratch,
            |interleaved| self.session.push_samples(interleaved),
        );
        if accepted > 0 {
            let reference = resample_linear(
                &samples[..accepted],
                self.rate,
                rightkit_audio::echo::REFERENCE_RATE,
            );
            rightkit_audio::echo::reference_tap().push(&reference);
        }
        accepted
    }

    fn queued(&self) -> usize {
        self.capacity_samples
            .saturating_sub(self.session.free_samples())
            / self.channels
    }

    fn service(&mut self) {
        self.session.service();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    #[test]
    fn stopping_one_utterance_waits_for_cut_hooks_before_starting_the_next() {
        struct ScriptedSynth {
            b_started: Arc<AtomicBool>,
        }
        impl SpeechSynth for ScriptedSynth {
            fn synthesize(&mut self, text: &str) -> Result<SpeechAudio, String> {
                if text == "B" {
                    self.b_started.store(true, Ordering::SeqCst);
                    Ok(SpeechAudio {
                        sample_rate: 16_000,
                        samples: vec![0.75; 16],
                    })
                } else {
                    Ok(SpeechAudio {
                        sample_rate: 16_000,
                        samples: vec![0.25; 16],
                    })
                }
            }
        }

        struct RecordingSink {
            queued: Arc<Mutex<Vec<f32>>>,
            played: Arc<Mutex<Vec<f32>>>,
            allow_drain: Arc<AtomicBool>,
        }
        impl SpeechSink for RecordingSink {
            fn sample_rate(&self) -> u32 {
                16_000
            }
            fn push(&mut self, samples: &[f32]) -> usize {
                self.queued.lock().unwrap().extend_from_slice(samples);
                samples.len()
            }
            fn queued(&self) -> usize {
                self.queued.lock().unwrap().len()
            }
            fn service(&mut self) {
                if self.allow_drain.load(Ordering::SeqCst) {
                    let mut q = self.queued.lock().unwrap();
                    self.played.lock().unwrap().extend(q.drain(..));
                }
            }
        }

        let queued = Arc::new(Mutex::new(Vec::<f32>::new()));
        let played = Arc::new(Mutex::new(Vec::<f32>::new()));
        let allow_drain = Arc::new(AtomicBool::new(false));
        let b_started = Arc::new(AtomicBool::new(false));

        let (entered_tx, entered_rx) = channel::<()>();
        let (release_tx, release_rx) = channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let entered_tx = Arc::new(Mutex::new(Some(entered_tx)));

        let queued_for_flush = Arc::clone(&queued);
        let b_started_for_synth = Arc::clone(&b_started);
        let queued_for_sink = Arc::clone(&queued);
        let played_for_sink = Arc::clone(&played);
        let drain_for_sink = Arc::clone(&allow_drain);

        let (event_tx, event_rx) = channel();
        let speaker = Arc::new(
            Speaker::start(
                move || {
                    Ok(SpeechEngine {
                        synth: Box::new(ScriptedSynth {
                            b_started: b_started_for_synth,
                        }),
                        sink: Box::new(RecordingSink {
                            queued: queued_for_sink,
                            played: played_for_sink,
                            allow_drain: drain_for_sink,
                        }),
                        hooks: StopHooks {
                            cancel_synthesis: Arc::new(move || {
                                if let Some(tx) = entered_tx.lock().unwrap().take() {
                                    let _ = tx.send(());
                                }
                                let _ = release_rx.lock().unwrap().recv();
                            }),
                            flush_audio: Arc::new(move || {
                                queued_for_flush.lock().unwrap().clear();
                            }),
                        },
                    })
                },
                event_tx,
            )
            .unwrap(),
        );

        let a = speaker.speak("A");
        let b = speaker.speak("B");

        // Wait until A is active and has queued audio.
        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(30)).unwrap(),
            SpeechEvent::FirstAudio { id, .. } if id == a
        ));

        // Stop A on another thread; its cancel hook will block before flush_audio runs.
        let speaker_for_stop = Arc::clone(&speaker);
        let stop_thread = thread::spawn(move || speaker_for_stop.stop(a));
        entered_rx.recv_timeout(Duration::from_secs(30)).unwrap();

        // Worker finishes A while stop(a) is still blocked inside cancel_synthesis.
        assert_eq!(
            event_rx.recv_timeout(Duration::from_secs(30)).unwrap(),
            SpeechEvent::Stopped { id: a }
        );

        // Give the worker time to prove it does not advance to B while cut() is in flight.
        thread::sleep(Duration::from_millis(40));
        assert!(
            !b_started.load(Ordering::SeqCst),
            "utterance B started before stop(A)'s hooks completed"
        );

        // Now allow B to drain and release stop(A)'s blocking cancellation hook.
        allow_drain.store(true, Ordering::SeqCst);
        release_tx.send(()).unwrap();
        stop_thread.join().unwrap();

        // B must play completely intact with none of its samples flushed by stop(A).
        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(30)).unwrap(),
            SpeechEvent::FirstAudio { id, .. } if id == b
        ));
        assert_eq!(
            event_rx.recv_timeout(Duration::from_secs(30)).unwrap(),
            SpeechEvent::Finished { id: b }
        );

        let b_played = played.lock().unwrap();
        assert_eq!(b_played.as_slice(), &[0.75; 16]);
    }

    #[test]
    fn bounded_interleaved_push_scales_linearly_under_backpressure() {
        const TOTAL_FRAMES: usize = 1024;
        const CHANNELS: usize = 2;
        const RING_CAPACITY_FRAMES: usize = 64;

        struct ThrottledSynth;
        impl SpeechSynth for ThrottledSynth {
            fn synthesize(&mut self, _text: &str) -> Result<SpeechAudio, String> {
                Ok(SpeechAudio {
                    sample_rate: 16_000,
                    samples: (0..TOTAL_FRAMES).map(|i| i as f32).collect(),
                })
            }
        }

        struct ThrottledSink {
            ring: Vec<f32>,
            capacity_samples: usize,
            scratch: Vec<f32>,
            delivered: Arc<Mutex<Vec<f32>>>,
            interleaved_converted: Arc<AtomicUsize>,
            empty_pushes: Arc<AtomicUsize>,
            max_scratch_cap: Arc<AtomicUsize>,
        }

        impl SpeechSink for ThrottledSink {
            fn sample_rate(&self) -> u32 {
                16_000
            }

            fn push(&mut self, samples: &[f32]) -> usize {
                let free = self.capacity_samples.saturating_sub(self.ring.len());
                let converted = Arc::clone(&self.interleaved_converted);
                let empty_pushes = Arc::clone(&self.empty_pushes);
                let ring = &mut self.ring;
                let capacity = self.capacity_samples;
                let accepted = push_bounded_interleaved(
                    samples,
                    CHANNELS,
                    free,
                    &mut self.scratch,
                    |interleaved| {
                        converted.fetch_add(interleaved.len(), Ordering::Relaxed);
                        if interleaved.is_empty() {
                            empty_pushes.fetch_add(1, Ordering::Relaxed);
                            return 0;
                        }
                        let room = capacity.saturating_sub(ring.len());
                        let whole = (interleaved.len().min(room) / CHANNELS) * CHANNELS;
                        ring.extend_from_slice(&interleaved[..whole]);
                        whole
                    },
                );
                self.max_scratch_cap
                    .fetch_max(self.scratch.capacity(), Ordering::Relaxed);
                accepted
            }

            fn queued(&self) -> usize {
                self.ring.len() / CHANNELS
            }

            fn service(&mut self) {
                self.delivered.lock().unwrap().extend(self.ring.drain(..));
            }
        }

        let delivered = Arc::new(Mutex::new(Vec::<f32>::new()));
        let interleaved_converted = Arc::new(AtomicUsize::new(0));
        let empty_pushes = Arc::new(AtomicUsize::new(0));
        let max_scratch_cap = Arc::new(AtomicUsize::new(0));

        let delivered_sink = Arc::clone(&delivered);
        let converted_sink = Arc::clone(&interleaved_converted);
        let empty_sink = Arc::clone(&empty_pushes);
        let scratch_sink = Arc::clone(&max_scratch_cap);

        let (event_tx, event_rx) = channel();
        let speaker = Speaker::start(
            move || {
                Ok(SpeechEngine {
                    synth: Box::new(ThrottledSynth),
                    sink: Box::new(ThrottledSink {
                        ring: Vec::new(),
                        capacity_samples: RING_CAPACITY_FRAMES * CHANNELS,
                        scratch: Vec::new(),
                        delivered: delivered_sink,
                        interleaved_converted: converted_sink,
                        empty_pushes: empty_sink,
                        max_scratch_cap: scratch_sink,
                    }),
                    hooks: StopHooks {
                        cancel_synthesis: Arc::new(|| {}),
                        flush_audio: Arc::new(|| {}),
                    },
                })
            },
            event_tx,
        )
        .unwrap();

        let id = speaker.speak("Long sentence");
        assert!(matches!(
            event_rx.recv_timeout(Duration::from_secs(30)).unwrap(),
            SpeechEvent::FirstAudio { id: got, .. } if got == id
        ));
        assert_eq!(
            event_rx.recv_timeout(Duration::from_secs(30)).unwrap(),
            SpeechEvent::Finished { id }
        );

        let expected: Vec<f32> = (0..TOTAL_FRAMES)
            .flat_map(|i| [i as f32; CHANNELS])
            .collect();
        assert_eq!(delivered.lock().unwrap().as_slice(), expected.as_slice());
        assert_eq!(
            interleaved_converted.load(Ordering::Relaxed),
            TOTAL_FRAMES * CHANNELS,
            "interleaving work must scale linearly with delivered frames"
        );
        assert!(
            empty_pushes.load(Ordering::Relaxed) > 0,
            "full ring must still call push_samples(&[]) to service recovery"
        );
        assert!(
            max_scratch_cap.load(Ordering::Relaxed) <= RING_CAPACITY_FRAMES * CHANNELS * 2,
            "reusable scratch buffer grew beyond ring bound"
        );
    }
}
