//! The engine's macOS startup order with real models: kws/ and runtime/ in RIGHTKIT_TEST_ZEPHYR.
//! One test, because the ORT environment is settled once per process.
#![cfg(target_os = "macos")]
use rightkit_dictation_inference::{
    kws::Kws,
    vad::{initialize_ort, SpeechVad, VadStatus},
};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[test]
fn the_speech_detector_loads_after_keyword_spotting() {
    let Some(dir) = std::env::var_os("RIGHTKIT_TEST_ZEPHYR").map(PathBuf::from) else {
        eprintln!("not run: RIGHTKIT_TEST_ZEPHYR is not set");
        return;
    };
    rightkit_onnx::configure_runtime_with_options(
        [rightkit_onnx::RuntimeCandidate::new(
            dir.join("runtime/libonnxruntime.dylib"),
            rightkit_onnx::CandidateSource::Explicit,
        )],
        &rightkit_onnx::RuntimeBindingOptions {
            force_replace: true,
            ..Default::default()
        },
    )
    .unwrap();
    initialize_ort().unwrap();
    let _kws = Kws::load(&dir.join("kws")).unwrap();

    let model = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../rightkit-vad/assets/silero_vad_16k_op15.onnx");
    let mut vad = SpeechVad::with_model_path(Some(model));
    let started = Instant::now();
    while vad.status() == VadStatus::Loading && started.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(vad.status(), VadStatus::Ready);
}
