//! Production cleanup at the 14 s suffix boundary. The portable checks always run.
//! Windows also accepts an explicit local, untracked recording in tests/inputs.local.json.
//! Only a fresh numeric receipt counts as evidence for that optional DirectML replay.
use rightkit_dictation_inference::{
    control_cleanup::{cleanup_confirmed_control_with_exact_retry, strip_explicit_control_tail},
    TranscriptionResult,
};
use rightkit_text_polish::text_pipeline::ControlIntent;

#[test]
fn literal_send_only_removes_the_confirmed_terminal_command() {
    let draft = "Report that Zephyr send was slow. Keep 5% & résumé";
    let spoken = format!("{draft} Zephyr send!");
    let result = cleanup_confirmed_control_with_exact_retry(
        TranscriptionResult {
            text: spoken,
            tokens: Vec::new(),
        },
        &[],
        ControlIntent::Send,
        0,
        |_, _, _, _| panic!("an explicit Send must not enter model alignment"),
    );
    assert_eq!(result.transcript.text, draft);
    assert_eq!(result.joint_calls, 0);
    assert!(result.error.is_none());
    assert!(strip_explicit_control_tail(draft, ControlIntent::Send).is_none());
    assert!(strip_explicit_control_tail("Please send", ControlIntent::Send).is_none());
    assert!(strip_explicit_control_tail("Zephyr stop", ControlIntent::Send).is_none());
}

#[test]
fn no_measured_onset_never_erases_real_words() {
    let text = "Do not delete the beginning or the final word";
    let audio = vec![0.0; 363_519];
    for onset in [0, 1, audio.len() - 224_001, audio.len() + 1] {
        let result = cleanup_confirmed_control_with_exact_retry(
            TranscriptionResult {
                text: text.to_owned(),
                tokens: Vec::new(),
            },
            &audio,
            ControlIntent::Send,
            onset,
            |_, _, _, _| panic!("invalid, stale or out-of-range onset reached a model"),
        );
        assert_eq!(result.transcript.text, text);
        assert_eq!(result.method, "invalid_onset");
        assert!(result.boundary_sec.is_none());
    }
    #[cfg(windows)]
    local_replay::if_configured();
}

#[cfg(windows)]
mod local_replay {
    use super::*;
    use rightkit_dictation_core::audio_conditioning::condition_for_asr;
    use rightkit_dictation_inference::asr::{AsrEp, AsrRuntime};
    use serde::Deserialize;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Case {
        model: PathBuf,
        runtime: PathBuf,
        wav: PathBuf,
        onset: usize,
        samples: usize,
        receipt_dir: PathBuf,
    }

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace()
            .map(|w| {
                w.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase()
            })
            .filter(|s| !s.is_empty())
            .collect()
    }

    pub(super) fn if_configured() {
        let inputs = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/inputs.local.json");
        if !inputs.try_exists().unwrap() {
            eprintln!("DirectML replay not configured. No replay receipt produced.");
            return;
        }
        let case: Case = serde_json::from_slice(&std::fs::read(inputs).unwrap()).unwrap();
        // The decoder normally inherits this from the app's launch. Isolate the
        // replay from live settings, calibration & profile writes.
        let profile = case.receipt_dir.join("isolated");
        std::fs::create_dir_all(&profile).unwrap();
        assert!(rightkit_dictation_core::app_paths::set_app_data_root(
            profile
        ));
        let wav = rightkit_audio::wav::read_wav_mono_f32(&case.wav).unwrap();
        assert_eq!(wav.sample_rate, 16_000);
        let audio = wav.samples;
        assert_eq!(audio.len(), case.samples);
        assert!(
            audio.len() > 224_000 && (audio.len() - 224_000..audio.len()).contains(&case.onset)
        );
        rightkit_onnx::configure_runtime_with_options(
            [rightkit_onnx::RuntimeCandidate::new(
                case.runtime,
                rightkit_onnx::CandidateSource::Explicit,
            )],
            &rightkit_onnx::RuntimeBindingOptions {
                force_replace: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut runtime = AsrRuntime::load(&case.model, AsrEp::Dml).unwrap();
        assert!(runtime.supports_control_cleanup());
        runtime.with_inference_lease("send-regression", |runtime| {
            let reference = runtime.transcribe_final_result_under_lease(
                &condition_for_asr(&audio[..case.onset], 16_000, "default"))?;
            let expected = words(&reference.text);
            assert!(!expected.is_empty());
            let full = runtime.transcribe_final_result_under_lease(
                &condition_for_asr(&audio, 16_000, "default"))?;
            let raw_words = words(&full.text).len();
            let start = Instant::now();
            let deadline = Some(start + Duration::from_millis(400));
            let mut attempts = 0;
            let cleaned = cleanup_confirmed_control_with_exact_retry(
                full, &audio, ControlIntent::Send, case.onset,
                |samples, command, earliest, exact| {
                    attempts += 1;
                    assert_eq!(samples.len(), 224_000);
                    assert_eq!(command, "zephyr send");
                    if exact {
                        runtime.align_control_suffix_exact_until_under_lease(samples, command, earliest, deadline)
                    } else {
                        runtime.align_control_suffix_until_under_lease(samples, command, earliest, deadline)
                    }
                },
            );
            let elapsed = start.elapsed();
            let observed = words(&cleaned.transcript.text);
            let correct = observed == expected;
            let boundary_ok = cleaned.boundary_sec.is_some_and(|at| (at-case.onset as f32 / 16_000.0).abs() < 1.0);
            let receipt = serde_json::json!({
                "samples": audio.len(), "onset": case.onset,
                "full_words": raw_words, "reference_words": expected.len(), "retained_words": observed.len(),
                "words_match": correct, "boundary_sec": cleaned.boundary_sec, "boundary_valid": boundary_ok,
                "method": cleaned.method, "attempts": attempts, "joint_calls": cleaned.joint_calls,
                "elapsed_us": elapsed.as_micros(), "deadline_ms": 400, "error": cleaned.error.is_some()
            });
            let file = case.receipt_dir.join("send-replay.json");
            let out = std::fs::File::create_new(file).unwrap();
            serde_json::to_writer_pretty(out, &receipt).unwrap();
            assert!(cleaned.error.is_none(), "failed cleanup, see count-only receipt");
            assert!((1..=2).contains(&attempts) && cleaned.joint_calls > 0);
            assert!(boundary_ok && raw_words > observed.len());
            assert!(correct, "cleanup changed the precommand words");
            assert!(elapsed <= Duration::from_millis(400));
            Ok(())
        }).unwrap();
    }
}
