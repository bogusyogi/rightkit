//! Optional 16 kHz mono replays next to kws/ and runtime/ in RIGHTKIT_TEST_ZEPHYR.
#![cfg(target_os = "macos")]
use rightkit_dictation_inference::kws::Kws;
use std::path::PathBuf;
#[test]
fn full_command_survives_preceding_speech() {
    let Some(dir) = std::env::var_os("RIGHTKIT_TEST_ZEPHYR").map(PathBuf::from) else {
        return;
    };
    let resources = &dir;
    let audio = rightkit_audio::wav::read_wav_mono_f32(&dir.join("send.wav"))
        .unwrap()
        .samples;
    rightkit_onnx::configure_runtime_with_options(
        [rightkit_onnx::RuntimeCandidate::new(
            resources.join("runtime/libonnxruntime.dylib"),
            rightkit_onnx::CandidateSource::Explicit,
        )],
        &rightkit_onnx::RuntimeBindingOptions {
            force_replace: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut kws = Kws::load(&resources.join("kws")).unwrap();
    let negative = rightkit_audio::wav::read_wav_mono_f32(&dir.join("no-command.wav"))
        .unwrap()
        .samples;
    for (sample, expected) in [(&audio[..], true), (&negative[..], false)] {
        let audio = sample;
        for phase in [0, 80, 160, 240] {
            kws.reset_stream().unwrap();
            let mut pending = false;
            let mut last = 0;
            let mut sent = false;
            for end in (4159usize + phase..=audio.len()).step_by(320) {
                let start = end.saturating_sub(48000);
                let fresh = pending && end - last >= 800;
                if fresh {
                    last = end;
                }
                let (r, _, _) = kws
                    .transcribe_scheduled_probe_result_with_wake_start(
                        &audio[start..end],
                        start,
                        end,
                        pending,
                        fresh,
                    )
                    .unwrap();
                pending = r.text.trim() == "zephyr";

                if r.text.split_whitespace().count() > 1 {
                    sent = r.text.trim() == "zephyr send";
                    break;
                }
            }
            assert_eq!(sent, expected);
        }
    }
}
