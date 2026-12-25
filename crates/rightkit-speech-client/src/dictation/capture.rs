use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use rightkit_audio::capture::{CaptureSession, OutDType, SessionConfig};

use super::code::VoiceCode;
use super::session::{Captured, Recorder, MIN_RECORDING_MS};

pub const CAPTURE_RATE: u32 = 16_000;

pub const MAX_RECORDING: Duration = Duration::from_secs(600);

const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(100);

type Outcome = Result<Captured, VoiceCode>;

/// The recording, and why it ended early when it did.
type Recorded = Result<(Captured, Option<VoiceCode>), VoiceCode>;

pub struct CpalRecorder {
    thread_name: String,
    stop: Arc<AtomicBool>,
    keep: Arc<AtomicBool>,
    worker: Option<JoinHandle<Recorded>>,
    cut_short: Option<VoiceCode>,
}

impl CpalRecorder {
    pub fn new(thread_name: impl Into<String>) -> Self {
        Self {
            thread_name: thread_name.into(),
            stop: Arc::new(AtomicBool::new(false)),
            keep: Arc::new(AtomicBool::new(true)),
            worker: None,
            cut_short: None,
        }
    }

    fn finish(&mut self) -> Option<Outcome> {
        self.stop.store(true, Ordering::SeqCst);
        let worker = self.worker.take()?;
        let recorded = worker.join().unwrap_or(Err(VoiceCode::MicFailed));
        Some(recorded.map(|(captured, cut_short)| {
            self.cut_short = cut_short;
            captured
        }))
    }
}

/// A recorder let go of without `stop` or `cancel` still closes the microphone. Its thread is not
/// joined, so a drop never waits.
impl Drop for CpalRecorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Recorder for CpalRecorder {
    fn start(&mut self) -> Result<(), VoiceCode> {
        let (opened_tx, opened_rx) = mpsc::channel::<Result<(), VoiceCode>>();
        let stop = self.stop.clone();
        let keep = self.keep.clone();
        let worker = std::thread::Builder::new()
            .name(self.thread_name.clone())
            .spawn(move || run(stop, keep, opened_tx))
            .map_err(|_| VoiceCode::MicFailed)?;
        match opened_rx.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(())) => {
                self.worker = Some(worker);
                Ok(())
            }
            Ok(Err(code)) => {
                if let Err(error) = worker.join() {
                    eprintln!("[voice] join failed and was ignored: {error:?}");
                }
                Err(code)
            }
            Err(_) => {
                self.stop.store(true, Ordering::SeqCst);
                Err(VoiceCode::MicFailed)
            }
        }
    }

    fn stop(&mut self) -> Outcome {
        self.finish().unwrap_or(Err(VoiceCode::MicFailed))
    }

    fn cut_short(&self) -> Option<VoiceCode> {
        self.cut_short
    }

    fn cancel(&mut self) {
        self.keep.store(false, Ordering::SeqCst);
        let _ = self.finish();
    }
}

fn run(
    stop: Arc<AtomicBool>,
    keep: Arc<AtomicBool>,
    opened: mpsc::Sender<Result<(), VoiceCode>>,
) -> Recorded {
    let config = SessionConfig {
        device_id: None,
        device_platform_id: None,
        target_rate: CAPTURE_RATE,
        target_channels: 1,
        target_dtype: OutDType::Float32,
        block_ms: 20,
    };
    let mut session = match CaptureSession::start(config) {
        Ok(session) => session,
        Err(error) => {
            let code = VoiceCode::from_capture(&error.0);
            if let Err(error) = opened.send(Err(code)) {
                eprintln!("[voice] send failed and was ignored: {error:?}");
            }
            return Err(code);
        }
    };
    if let Err(error) = opened.send(Ok(())) {
        eprintln!("[voice] send failed and was ignored: {error:?}");
    }
    let limit = MAX_RECORDING.as_secs() as usize * CAPTURE_RATE as usize;
    let mut samples: Vec<f32> = Vec::new();
    let mut failure = None;
    while !stop.load(Ordering::SeqCst) && samples.len() < limit {
        session.wait_for_audio(POLL);
        match session.read_f32(CAPTURE_RATE as usize) {
            Ok(chunk) => samples.extend(chunk),
            Err(error) => {
                failure = Some(VoiceCode::from_capture(&error.0));
                break;
            }
        }
    }
    if failure.is_none() {
        if let Ok(rest) = session.read_f32(usize::MAX / 2) {
            samples.extend(rest);
        }
    }
    session.stop();
    drop(session);
    recorded(samples, failure, keep.load(Ordering::SeqCst))
}

/// A microphone lost while recording does not take what it had heard with it.
fn recorded(mut samples: Vec<f32>, failure: Option<VoiceCode>, keep: bool) -> Recorded {
    if let Some(code) = failure {
        let worth_keeping = MIN_RECORDING_MS as usize * CAPTURE_RATE as usize / 1000;
        if samples.len() < worth_keeping {
            return Err(code);
        }
    }
    if !keep {
        samples = Vec::new();
    }
    let captured = Captured {
        samples,
        sample_rate: CAPTURE_RATE,
    };
    Ok((captured, failure))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_a_recorder_closes_its_microphone() {
        let recorder = CpalRecorder::new("test");
        let stop = recorder.stop.clone();
        drop(recorder);
        assert!(stop.load(Ordering::SeqCst));
    }

    #[test]
    fn a_lost_microphone_keeps_what_it_heard() {
        let (captured, cut_short) =
            recorded(vec![0.5; 16_000], Some(VoiceCode::MicMissing), true).unwrap();
        assert_eq!(captured.samples.len(), 16_000);
        assert_eq!(cut_short, Some(VoiceCode::MicMissing));
        let nothing = recorded(vec![0.5; 100], Some(VoiceCode::MicMissing), true);
        assert_eq!(nothing.unwrap_err(), VoiceCode::MicMissing);
        let cancelled = recorded(vec![0.5; 16_000], None, false).unwrap();
        assert!(cancelled.0.samples.is_empty());
    }
}
