//! Turn-taking: has the speaker finished?
//!
//! Silence alone ends a turn too early when someone pauses mid-sentence and too late when they are
//! done. [`TurnTracker`] separates the two questions: voice activity says whether the last stretch was
//! silent, and an optional [`TurnModel`] says whether what was said sounds finished. With no model it
//! falls back to a fixed silence, which is the behaviour every build has without a download.
//!
//! A model is a download and a decision (the blueprint's candidate is smart-turn); nothing here loads
//! one. A host that has one implements [`TurnModel`] and passes it to [`TurnTracker::new`].

use std::collections::VecDeque;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

/// Sample rate of the audio a tracker and a model see.
pub const TURN_RATE: u32 = 16_000;
/// RMS above which a chunk counts as voiced for [`is_voiced`].
const VOICED_RMS: f32 = 0.02;
/// How long a push waits for the model; past it the silence fallback decides.
const MODEL_DEADLINE: Duration = Duration::from_millis(500);

/// A model of whether a stretch of speech is a finished turn.
pub trait TurnModel: Send {
    /// Probability from 0 to 1 that the speaker has finished, given the tail of the audio so far
    /// (mono, [`TURN_RATE`], at most [`TurnPolicy::tail_secs`] seconds). An error makes the tracker use
    /// the silence fallback for this decision. So does an answer later than 500 ms: the model runs on
    /// its own thread, never on the audio path.
    fn end_of_turn(&mut self, tail: &[f32]) -> Result<f32, String>;
}

/// When a turn may end.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TurnPolicy {
    /// With a model: silence, in milliseconds, before the model is first asked.
    pub ask_after_ms: u32,
    /// With a model: the model is asked again each time silence grows by this much.
    pub ask_every_ms: u32,
    /// With a model: the probability at or above which the turn is over.
    pub threshold: f32,
    /// Without a model, or after a model error: silence, in milliseconds, that ends the turn.
    pub fallback_silence_ms: u32,
    /// With a model: silence that ends the turn whatever the model says.
    pub max_silence_ms: u32,
    /// Seconds of audio the model is given.
    pub tail_secs: u32,
}

impl Default for TurnPolicy {
    fn default() -> Self {
        Self {
            ask_after_ms: 250,
            ask_every_ms: 100,
            threshold: 0.5,
            fallback_silence_ms: 700,
            max_silence_ms: 1_800,
            tail_secs: 8,
        }
    }
}

/// What the tracker decided after a chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnDecision {
    /// Still speaking, or not yet spoken.
    Listening,
    /// The turn is over.
    Ended,
}

/// Whether `chunk` (mono, any rate) is loud enough to be speech. Model-free.
pub fn is_voiced(chunk: &[f32]) -> bool {
    !chunk.is_empty()
        && (chunk.iter().map(|sample| sample * sample).sum::<f32>() / chunk.len() as f32).sqrt()
            >= VOICED_RMS
}

/// Milliseconds as samples at [`TURN_RATE`]: the one conversion every window uses.
fn ms_to_samples(ms: u32) -> usize {
    ms as usize * TURN_RATE as usize / 1_000
}

/// The model's thread: asks go in, answers come out, and at most one ask is unanswered at a time.
struct ModelWorker {
    asks: mpsc::Sender<Vec<f32>>,
    answers: mpsc::Receiver<Result<f32, String>>,
    /// An ask whose answer has not come back yet.
    pending: bool,
}

/// Moves the model onto its own thread; `None` when no thread can start, so silence decides.
fn spawn_worker(mut model: Box<dyn TurnModel>) -> Option<ModelWorker> {
    let (asks, ask_rx) = mpsc::channel::<Vec<f32>>();
    let (answer_tx, answers) = mpsc::channel::<Result<f32, String>>();
    std::thread::Builder::new()
        .name("turn-model".into())
        .spawn(move || {
            while let Ok(tail) = ask_rx.recv() {
                if answer_tx.send(model.end_of_turn(&tail)).is_err() {
                    break;
                }
            }
        })
        .ok()?;
    Some(ModelWorker {
        asks,
        answers,
        pending: false,
    })
}

/// Follows one utterance and says when its turn ends.
pub struct TurnTracker {
    policy: TurnPolicy,
    model: Option<ModelWorker>,
    tail: VecDeque<f32>,
    heard_voice: bool,
    silence_samples: usize,
    /// Silence, in samples, at which the model was last asked.
    asked_at: Option<usize>,
}

impl TurnTracker {
    pub fn new(policy: TurnPolicy, model: Option<Box<dyn TurnModel>>) -> Self {
        Self {
            policy,
            model: model.and_then(spawn_worker),
            tail: VecDeque::new(),
            heard_voice: false,
            silence_samples: 0,
            asked_at: None,
        }
    }

    /// A tracker with no model: silence alone, [`TurnPolicy::fallback_silence_ms`].
    pub fn without_model(policy: TurnPolicy) -> Self {
        Self::new(policy, None)
    }

    /// Start a new utterance.
    pub fn reset(&mut self) {
        self.tail.clear();
        self.heard_voice = false;
        self.silence_samples = 0;
        self.asked_at = None;
    }

    /// Feed the next chunk (mono, [`TURN_RATE`]) and whether voice activity found speech in it.
    pub fn push(&mut self, chunk: &[f32], voiced: bool) -> TurnDecision {
        self.tail.extend(chunk.iter().copied());
        let keep = self.policy.tail_secs as usize * TURN_RATE as usize;
        while self.tail.len() > keep {
            self.tail.pop_front();
        }
        if voiced {
            self.heard_voice = true;
            self.silence_samples = 0;
            self.asked_at = None;
            return TurnDecision::Listening;
        }
        if !self.heard_voice {
            return TurnDecision::Listening;
        }
        self.silence_samples += chunk.len();
        self.decide()
    }

    fn decide(&mut self) -> TurnDecision {
        let fallback = ms_to_samples(self.policy.fallback_silence_ms);
        if self.model.is_none() {
            return Self::ended_if(self.silence_samples >= fallback);
        }
        if self.silence_samples >= ms_to_samples(self.policy.max_silence_ms) {
            return TurnDecision::Ended;
        }
        let first = ms_to_samples(self.policy.ask_after_ms);
        let step = ms_to_samples(self.policy.ask_every_ms).max(1);
        let due = match self.asked_at {
            None => self.silence_samples >= first,
            Some(last) => self.silence_samples >= last + step,
        };
        if !due {
            return TurnDecision::Listening;
        }
        self.asked_at = Some(self.silence_samples);
        let tail: Vec<f32> = self.tail.iter().copied().collect();
        let answer = self.ask_model(tail);
        match answer {
            Ok(probability) => Self::ended_if(probability >= self.policy.threshold),
            Err(_) => Self::ended_if(self.silence_samples >= fallback),
        }
    }

    /// Asks the model on its own thread and waits at most [`MODEL_DEADLINE`]. A late or busy model
    /// is an error, so the silence fallback decides.
    fn ask_model(&mut self, tail: Vec<f32>) -> Result<f32, String> {
        let worker = self.model.as_mut().ok_or_else(|| "no model".to_string())?;
        // An answer that came back after its deadline frees the model for this ask.
        while worker.answers.try_recv().is_ok() {
            worker.pending = false;
        }
        if worker.pending {
            return Err("model still busy".to_string());
        }
        worker
            .asks
            .send(tail)
            .map_err(|_| "model stopped".to_string())?;
        worker.pending = true;
        match worker.answers.recv_timeout(MODEL_DEADLINE) {
            Ok(answer) => {
                worker.pending = false;
                answer
            }
            Err(RecvTimeoutError::Timeout) => Err("model deadline passed".to_string()),
            Err(RecvTimeoutError::Disconnected) => {
                worker.pending = false;
                Err("model stopped".to_string())
            }
        }
    }

    fn ended_if(ended: bool) -> TurnDecision {
        if ended {
            TurnDecision::Ended
        } else {
            TurnDecision::Listening
        }
    }

    /// Silence since the last voiced chunk, in milliseconds. Zero before any voice is heard.
    pub fn silence_ms(&self) -> u32 {
        if !self.heard_voice {
            return 0;
        }
        (self.silence_samples * 1_000 / TURN_RATE as usize) as u32
    }
}

/// What the barge-in detector decided after a chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BargeInDecision {
    /// Nobody is talking over the voice.
    Quiet,
    /// The user is talking over the voice: stop the voice, keep the task.
    Interrupt,
}

/// When speech over playback counts as an interruption, and how long a reply stays open for a
/// follow-up afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BargeInPolicy {
    /// Unbroken voiced audio, in milliseconds, after echo cancellation, that counts as an interruption.
    pub min_voiced_ms: u32,
    /// After a reply ends, milliseconds during which speech is a follow-up and needs no wake word.
    pub follow_up_ms: u32,
}

impl Default for BargeInPolicy {
    fn default() -> Self {
        Self {
            min_voiced_ms: 150,
            follow_up_ms: 8_000,
        }
    }
}

/// Watches the echo-cancelled microphone while the voice plays and says when the user speaks over it.
/// It stops the voice only; the task the voice was reporting on is the caller's and is untouched.
pub struct BargeInDetector {
    policy: BargeInPolicy,
    voiced_samples: usize,
}

impl BargeInDetector {
    pub fn new(policy: BargeInPolicy) -> Self {
        Self {
            policy,
            voiced_samples: 0,
        }
    }

    /// Forget the run in progress (the voice stopped or a new reply started).
    pub fn reset(&mut self) {
        self.voiced_samples = 0;
    }

    /// Feed the next echo-cancelled chunk (mono, [`TURN_RATE`]) and whether voice activity found
    /// speech in it. A silent chunk breaks the run.
    pub fn push(&mut self, chunk: &[f32], voiced: bool) -> BargeInDecision {
        if !voiced {
            self.voiced_samples = 0;
            return BargeInDecision::Quiet;
        }
        self.voiced_samples += chunk.len();
        let needed = ms_to_samples(self.policy.min_voiced_ms);
        if self.voiced_samples >= needed {
            self.voiced_samples = 0;
            BargeInDecision::Interrupt
        } else {
            BargeInDecision::Quiet
        }
    }
}

/// The window after a reply in which the next utterance is a follow-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FollowUpWindow {
    remaining_samples: usize,
}

impl FollowUpWindow {
    /// A window that opens when the reply ends and lasts [`BargeInPolicy::follow_up_ms`].
    pub fn open(policy: BargeInPolicy) -> Self {
        Self {
            remaining_samples: ms_to_samples(policy.follow_up_ms),
        }
    }

    /// Let `samples` of listening time (at [`TURN_RATE`]) pass.
    pub fn advance(&mut self, samples: usize) {
        self.remaining_samples = self.remaining_samples.saturating_sub(samples);
    }

    /// Whether the window is still open.
    pub fn is_open(&self) -> bool {
        self.remaining_samples > 0
    }
}

/// Figures for comparing turn models on the same recordings: time to yield and false interruptions.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct TurnScore {
    yields_ms: Vec<u32>,
    false_interruptions: u32,
}

impl TurnScore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one turn: when the speaker truly finished and when the tracker said so, both in
    /// milliseconds on the same clock. A decision before the speaker finished cut them off and counts
    /// as a false interruption; otherwise the gap is the time to yield.
    pub fn record_turn(&mut self, true_end_ms: u64, decided_ms: u64) {
        if decided_ms < true_end_ms {
            self.false_interruptions += 1;
        } else {
            let gap = (decided_ms - true_end_ms).min(u64::from(u32::MAX));
            self.yields_ms.push(gap as u32);
        }
    }

    /// Turns recorded.
    pub fn turns(&self) -> usize {
        self.yields_ms.len() + self.false_interruptions as usize
    }

    /// Turns the tracker ended before the speaker finished.
    pub fn false_interruptions(&self) -> u32 {
        self.false_interruptions
    }

    /// Mean time to yield over the turns that were not cut off; `None` when there are none.
    pub fn mean_yield_ms(&self) -> Option<f32> {
        if self.yields_ms.is_empty() {
            return None;
        }
        Some(self.yields_ms.iter().map(|&ms| ms as f32).sum::<f32>() / self.yields_ms.len() as f32)
    }

    /// Slowest time to yield; `None` when there are none.
    pub fn worst_yield_ms(&self) -> Option<u32> {
        self.yields_ms.iter().copied().max()
    }
}

#[cfg(test)]
mod model_deadline_tests {
    use super::*;
    use std::time::Instant;

    /// Answers only after `held` has passed, so a push that waits on it is slow.
    struct SlowModel {
        held: Duration,
    }

    impl TurnModel for SlowModel {
        fn end_of_turn(&mut self, _tail: &[f32]) -> Result<f32, String> {
            std::thread::sleep(self.held);
            Ok(1.0)
        }
    }

    #[test]
    fn a_slow_model_does_not_hold_up_the_audio_path() {
        let model = SlowModel {
            held: Duration::from_secs(2),
        };
        let mut tracker = TurnTracker::new(TurnPolicy::default(), Some(Box::new(model)));
        tracker.push(&[0.5f32; 1_600], true);
        let quiet = [0.0f32; 1_600];
        let mut decision = TurnDecision::Listening;
        let mut slowest = Duration::ZERO;
        for _ in 0..40 {
            let started = Instant::now();
            decision = tracker.push(&quiet, false);
            slowest = slowest.max(started.elapsed());
            if decision == TurnDecision::Ended {
                break;
            }
        }
        assert_eq!(decision, TurnDecision::Ended);
        assert!(
            slowest < Duration::from_millis(1_500),
            "a push waited {slowest:?}"
        );
    }
}
