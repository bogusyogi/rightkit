//! Sidecar worker, runtime state machine, JSON-RPC host, and diagnostics.

// Crate-wide lint waivers, explained (finding A02; Adrian, 7 December 2026: "Explain or drop the
// lint waiver now"). They came in with the engine moved from HeardRight, which is built and linted
// only on macOS and Windows; this file cannot drop one without a clippy run on both, so each stays
// with its reason and is reviewed at the next native clippy run (bogusyogi/rightkit#2099).
// - too_many_arguments: `worker::capture_recovery::windows_capture_lifecycle_payload` and
//   `worker::probe_decisions::observe_voice_chunk_with_terminal_silence` take more than seven
//   parameters (counted from source on 7 December 2026).
// - result_large_err, large_enum_variant, doc_lazy_continuation, manual_clamp: not yet traced to
//   the items they cover (no native clippy run was possible when this note was written). They stay
//   so that the macOS and Windows clippy rows, which deny warnings, do not go red unverified; the
//   next native run with each removed in turn either drops it or names its items here.
#![allow(
    clippy::result_large_err,
    clippy::large_enum_variant,
    clippy::too_many_arguments,
    clippy::doc_lazy_continuation,
    clippy::manual_clamp
)]

// The resident engine (runtime, worker, IPC host, speech service and the entry point) is built
// only on macOS and Windows: `calibration` exists only there, and the finalize path builds its
// polish contexts under the same gate. Those modules, and the roots only they use, carry the same
// gate; Linux builds and lints the portable remainder (crash capture, owner diagnostics, the
// lifecycle stub and the re-exports).
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod cli;
pub mod crash_capture;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod engine_paths;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod entry;
pub mod host;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod ipc;
pub mod owner_diagnostics;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod runtime;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod speech_service;
pub mod windows_audio_lifecycle;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod worker;

static RESIDENT_CAPTURE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Select one reusable input stream with ordinary streaming resampling. Call during
/// host configuration before launching any workers. Other hosts retain timed capture.
pub fn use_resident_capture() {
    rightkit_audio::capture::use_system_default_input();
    RESIDENT_CAPTURE.store(true, std::sync::atomic::Ordering::Release);
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn resident_capture() -> bool {
    RESIDENT_CAPTURE.load(std::sync::atomic::Ordering::Acquire)
}

#[cfg(target_os = "macos")]
pub use rightkit_dictation_command_host::macos_input;
pub use rightkit_dictation_command_host::{
    app_launch, command_classify, command_dispatch, delivery, focus,
};
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub use rightkit_dictation_inference::kws;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub use rightkit_dictation_inference::{asr, calibration, trigger_audio_cut};
#[cfg(target_os = "macos")]
pub use rightkit_dictation_inference::{av_decode, coreml, coreml_asr, whisper_coreml};
pub use rightkit_dictation_inference::{file_transcribe, inference_gate, vad};
#[cfg(target_os = "windows")]
pub use rightkit_dictation_inference::{whisper_win, whisper_win_ffi};
pub use rightkit_dictation_text_pipeline::{
    canonical_polish_harness, guardrail_replay, l1c1_serialize, l3_cleanup, screen_vocab, settings,
    text_polish, vocabulary,
};

#[cfg(all(test, any(target_os = "macos", target_os = "windows")))]
pub(crate) mod test_support {
    /// One temporary app data root for this test binary, injected through the seam a dev tool
    /// uses. A test that reads settings or writes under the root calls this first, so it never
    /// resolves a real per-user folder.
    pub(crate) fn data_root() {
        static ROOT: std::sync::Once = std::sync::Once::new();
        ROOT.call_once(|| {
            let root = std::env::temp_dir().join(format!(
                "rightkit-dictation-runtime-test-{}",
                std::process::id()
            ));
            std::fs::create_dir_all(&root).expect("create test data root");
            assert!(rightkit_dictation_core::app_paths::set_app_data_root(root));
        });
    }
}
