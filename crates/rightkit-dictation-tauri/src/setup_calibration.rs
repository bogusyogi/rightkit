//! The setup step that records a passage, tests speech recognition on it and brings the resident
//! engine back: capture start, stop and cancel, the progress events, and the PCM lifetime.
//!
//! The recorder, the session order and the result mapping are `rightkit-audio`'s. The application
//! keeps the command entry points, the settings in [`CalibrationHost`] and every word the user
//! reads ([`CalibrationHost::wording`], [`CalibrationText`]). Every function here blocks: run it
//! off the async runtime.

use std::path::{Path, PathBuf};

use rightkit_audio::setup::calibration_capture::{
    sweep_files_with_extension, CaptureDevice, CaptureSettings, Recorder, StartHooks,
};
use rightkit_audio::setup::calibration_result::{
    cancel_accepted, resident_failure_text, settle, start_error_message, EngineCalibration,
    EngineRoute, Rejection, SetupCodes, SetupProgress, SetupResult, SetupStarted, Situation,
    PHASE_CAPTURED, PHASE_RECORDING,
};
use rightkit_audio::setup::calibration_session::{
    finish, sweep_dead_runs, Cleanup, ResidentFailure, SessionHooks,
};
use rightkit_audio::setup::media_guard::{MediaLifecycle, MediaPauseGuard};
use rightkit_audio::setup::mic_meter::MicMeter;

use crate::model_host::{ModelHost, ModelUnavailable, RestartFailure};

/// A hidden window keeps no microphone: the onboarding level meter stops and the setup capture is
/// cancelled.
pub fn stop_capture_when_hidden(meter: &MicMeter, setup: &CalibrationHost) {
    meter.stop();
    setup.cancel_when_hidden();
}

/// The words of the step that are not tied to a result.
#[derive(Clone, Copy)]
pub struct CalibrationText {
    /// Progress message while recording.
    pub recording: &'static str,
    /// Progress message while the captured passage is tested.
    pub captured: &'static str,
    pub not_recording: &'static str,
    pub session_mismatch: &'static str,
    pub pcm_dir_failed: &'static str,
    pub pcm_write_failed: &'static str,
    /// Prefix of the error when the capture thread could not be spawned.
    pub start_failed: &'static str,
}

/// The application's side of the step.
pub struct CalibrationHost {
    pub recorder: &'static Recorder,
    pub capture: CaptureSettings,
    pub reference_version: &'static str,
    /// Directory the recorded audio is kept in while the engine reads it. Must be a folder only
    /// this computer writes, such as the app's per-user app-data folder: a start removes what
    /// earlier runs left there, a shared folder's live recordings of another computer included.
    pub pcm_dir: fn() -> PathBuf,
    /// Ownership label of the recorded audio files.
    pub pcm_owner: &'static str,
    /// Extension of the recorded audio files, without a dot.
    pub pcm_extension: &'static str,
    pub progress_event: &'static str,
    /// Failure code of an engine that did not start after a passing test.
    pub engine_start_failed_code: &'static str,
    pub model: &'static ModelHost,
    pub select_device: fn() -> Result<CaptureDevice, String>,
    pub media: fn() -> MediaLifecycle,
    pub new_session_id: fn() -> String,
    pub run_engine: fn(&Path) -> Result<EngineCalibration, String>,
    /// The progress message and result message of a finished session; the second argument is the
    /// model or engine error text where there is one.
    pub wording: fn(Situation, &str) -> (&'static str, String),
    pub text: CalibrationText,
    pub sink: fn(&str, &str),
}

/// Sends one progress event under the given event name.
pub type EmitProgress<'a> = dyn Fn(&str, &SetupProgress<'_>) -> Result<(), String> + 'a;

impl CalibrationHost {
    fn progress(&self, emit: &EmitProgress<'_>, session_id: &str, phase: &str, message: &str) {
        if let Err(error) = emit(
            self.progress_event,
            &SetupProgress::new(session_id, phase, message),
        ) {
            (self.sink)("onboarding_setup_progress_emit_failed", &error);
        }
    }

    fn sweep_stale_pcm(&self) {
        let dir = (self.pcm_dir)();
        sweep_files_with_extension(&dir, self.pcm_extension);
        sweep_dead_runs(&dir, self.pcm_owner);
    }

    fn note_cleanup(&self, cleanup: Cleanup) {
        if cleanup == Cleanup::Failed {
            (self.sink)(
                "onboarding_pcm_cleanup_failed",
                "eligible for recovery after the owner exits",
            );
        }
    }

    /// Start recording. A capture left by a lost session is replaced.
    pub fn start(&self, emit: &EmitProgress<'_>) -> Result<SetupStarted, String> {
        let setup_id = self
            .recorder
            .start(
                &self.capture,
                StartHooks {
                    sweep_stale: &|| self.sweep_stale_pcm(),
                    new_session_id: &self.new_session_id,
                    select_device: &self.select_device,
                    begin_media: &|setup_id| MediaPauseGuard::begin(setup_id, (self.media)()),
                    on_recording: &|setup_id| {
                        self.progress(emit, setup_id, PHASE_RECORDING, self.text.recording)
                    },
                },
            )
            .map_err(|error| start_error_message(error, self.text.start_failed))?;
        Ok(SetupStarted::new(
            setup_id,
            &self.capture,
            self.reference_version,
        ))
    }

    /// [`CalibrationHost::start`] after the level meter has let go of the microphone.
    pub fn start_after_meter(
        &self,
        meter: &MicMeter,
        emit: &EmitProgress<'_>,
    ) -> Result<SetupStarted, String> {
        meter.stop();
        self.start(emit)
    }

    /// Cancel the recording of `session_id`. An idle recorder is not an error.
    pub fn cancel(&self, session_id: &str) -> Result<(), String> {
        if cancel_accepted(&self.recorder.cancel(session_id, "capture_cancelled")) {
            Ok(())
        } else {
            Err(self.text.session_mismatch.to_string())
        }
    }

    /// Cancel a capture whose window was hidden.
    pub fn cancel_when_hidden(&self) {
        self.recorder.cancel_when_hidden();
    }

    /// Stop recording, test recognition on the passage and restart the resident engine when the
    /// test passed.
    pub fn stop(
        &self,
        session_id: &str,
        emit: &EmitProgress<'_>,
    ) -> Result<SetupResult<EngineRoute>, String> {
        let dir = (self.pcm_dir)();
        let outcome = finish(
            self.recorder,
            &self.capture,
            session_id,
            &SessionHooks {
                pcm_dir: &dir,
                owner: self.pcm_owner,
                extension: self.pcm_extension,
                restore_reason: "capture_stopped",
                on_captured: &|| {
                    self.progress(emit, session_id, PHASE_CAPTURED, self.text.captured)
                },
                activate_model: &|| self.model.ensure_active().map_err(|error| error.0),
                run_engine: &self.run_engine,
                restart_resident: &|| {
                    self.model
                        .restart_resident()
                        .map_err(resident_failure)
                        .inspect_err(|failure| {
                            (self.sink)(
                                "onboarding_resident_restart_failed",
                                &resident_failure_text(
                                    failure,
                                    ModelUnavailable::CODE,
                                    self.engine_start_failed_code,
                                ),
                            );
                        })
                },
            },
        );
        let codes = SetupCodes {
            model_unavailable: ModelUnavailable::CODE,
            engine_start_failed: self.engine_start_failed_code,
        };
        let settled = settle(outcome, &codes).map_err(|rejection| match rejection {
            Rejection::NotRecording => self.text.not_recording.to_string(),
            Rejection::SessionMismatch => self.text.session_mismatch.to_string(),
            Rejection::PcmDirFailed => self.text.pcm_dir_failed.to_string(),
            Rejection::PcmWriteFailed { cleanup } => {
                self.note_cleanup(cleanup);
                self.text.pcm_write_failed.to_string()
            }
        })?;
        self.note_cleanup(settled.cleanup);
        let detail = settled.detail.as_deref().unwrap_or_default();
        if settled.situation == Situation::ModelUnavailable {
            (self.sink)(
                "onboarding_model_activation_failed",
                &format!("{}: {detail}", ModelUnavailable::CODE),
            );
        }
        let (progress, message) = (self.wording)(settled.situation, detail);
        self.progress(emit, session_id, settled.situation.phase(), progress);
        Ok(settled.summary.into_result(message))
    }
}

fn resident_failure(failure: RestartFailure) -> ResidentFailure {
    match failure {
        RestartFailure::Model(error) => ResidentFailure::Model(error),
        RestartFailure::Engine(error) => ResidentFailure::Engine(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_host::ModelPolicy;

    static RECORDER: Recorder = Recorder::new(|_, _| {});
    static MODEL: ModelHost = ModelHost(ModelPolicy {
        launch_backend: String::new,
        shared_backend: "shared",
        finalize_retired_switch: || Ok(()),
        model_present: |_| false,
        reclaim_superseded: || {},
        busy: "busy",
        not_installed: "not installed",
    });

    fn pcm_dir() -> PathBuf {
        std::env::temp_dir().join(format!("rk-setup-calibration-{}", std::process::id()))
    }

    static HOST: CalibrationHost = CalibrationHost {
        recorder: &RECORDER,
        capture: CaptureSettings {
            sample_rate: 16_000,
            min_seconds: 1,
            target_seconds: 2,
            max_seconds: 3,
        },
        reference_version: "test",
        pcm_dir,
        pcm_owner: "setup-calibration-test",
        pcm_extension: "f32le",
        progress_event: "progress",
        engine_start_failed_code: "engine_start_failed",
        model: &MODEL,
        select_device: || Err("no device".to_string()),
        media: || MediaLifecycle::new(|_| {}, |_, _| {}),
        new_session_id: || "session".to_string(),
        run_engine: |_| Err("no engine".to_string()),
        wording: |_, _| ("progress", "message".to_string()),
        text: CalibrationText {
            recording: "recording",
            captured: "captured",
            not_recording: "not recording",
            session_mismatch: "mismatch",
            pcm_dir_failed: "dir failed",
            pcm_write_failed: "write failed",
            start_failed: "start failed",
        },
        sink: |_, _| {},
    };

    #[test]
    fn the_meter_stops_before_a_capture_asks_for_the_device() {
        static STEPS: std::sync::Mutex<Vec<&str>> = std::sync::Mutex::new(Vec::new());
        fn note(step: &'static str) {
            STEPS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(step);
        }
        static OWN_RECORDER: Recorder = Recorder::new(|_, _| {});
        let host = CalibrationHost {
            recorder: &OWN_RECORDER,
            select_device: || {
                note("device");
                Err("no device".to_string())
            },
            ..HOST
        };
        let meter = MicMeter::new(|event, _| {
            if event == "onboarding_mic_meter_stopping" {
                note("meter stopped");
            }
        });
        meter.begin();
        assert!(host.start_after_meter(&meter, &|_, _| Ok(())).is_err());
        assert_eq!(
            *STEPS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            ["meter stopped", "device"]
        );
    }

    #[test]
    fn stopping_an_idle_recorder_is_refused_without_a_progress_event() {
        let result = HOST.stop("session", &|_, _| panic!("no progress"));
        assert_eq!(result.err(), Some("not recording".to_string()));
    }

    #[test]
    fn cancelling_an_idle_recorder_is_accepted() {
        assert_eq!(HOST.cancel("session"), Ok(()));
    }

    #[test]
    fn restart_failures_keep_their_kind() {
        assert_eq!(
            resident_failure(RestartFailure::Model("m".into())),
            ResidentFailure::Model("m".into())
        );
        assert_eq!(
            resident_failure(RestartFailure::Engine("e".into())),
            ResidentFailure::Engine("e".into())
        );
    }
}
