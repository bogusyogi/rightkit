use super::{SpeechVad, VadStatus, FRAME_SAMPLES};
// Only the macOS bundling test names these, so importing them unconditionally
// is an unused-import warning on every other platform.
#[cfg(target_os = "macos")]
use super::{model_path_candidates, MODEL_FILE};

#[cfg(target_os = "macos")]
#[test]
fn bundled_macos_default_selects_the_onnx_model() {
    let candidates = model_path_candidates();
    assert!(!candidates.is_empty());
    assert!(candidates
        .iter()
        .all(|path| path.file_name().and_then(|name| name.to_str()) == Some(MODEL_FILE)));
    assert!(candidates
        .iter()
        .all(|path| path.extension().and_then(|ext| ext.to_str()) == Some("onnx")));
}

struct Recorder(std::rc::Rc<std::cell::RefCell<Vec<f32>>>);

impl rightkit_vad::FrameScorer for Recorder {
    fn reset(&mut self) {}
    fn score(&mut self, frame: &[f32; FRAME_SAMPLES]) -> rightkit_vad::Result<f32> {
        self.0.borrow_mut().extend_from_slice(frame);
        Ok(0.0)
    }
}

#[test]
fn chunked_capture_preserves_every_sample_across_silero_frames() {
    let input: Vec<f32> = (0..(FRAME_SAMPLES * 3 + 137))
        .map(|sample| sample as f32)
        .collect();
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut stream = rightkit_vad::FrameStream::new(Recorder(seen.clone()), 0.5);

    for chunk in input.chunks(700) {
        stream.push(chunk).expect("recorder never fails");
    }

    assert_eq!(*seen.borrow(), input[..FRAME_SAMPLES * 3]);
}

#[test]
fn missing_model_does_not_confirm_speech() {
    let mut vad = SpeechVad::with_model_path(None);
    assert!(!vad.observe(&vec![0.8; FRAME_SAMPLES]));
    assert_eq!(vad.status(), VadStatus::Failed);
    assert!(!vad.is_ready());
}

#[test]
fn default_session_options_keep_rightkit_thread_and_warmup_policy() {
    let options = super::session_options();
    assert_eq!((options.intra_threads, options.inter_threads), (1, 1));
    assert!(matches!(options.warmup, rightkit_vad::Warmup::KeepState));
    assert_eq!(options.own_thread_pool, Some(cfg!(target_os = "windows")));
    let expected = if cfg!(target_os = "windows") {
        rightkit_vad::Spinning::Off
    } else {
        rightkit_vad::Spinning::RuntimeDefault
    };
    assert_eq!(options.intra_op_spinning, expected);
    assert_eq!(options.inter_op_spinning, expected);
}
