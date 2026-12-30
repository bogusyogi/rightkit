//! Speed and detection benchmark of the keyword spotter on the worker's own schedule.
//!
//! Usage: kws_bench KWS_DIR ONNXRUNTIME JOBS_JSONL OUTPUT_JSONL [ARM...]
//! A job is {"id", "path", "expected": "stop"|"send"|"cancel"|"none"}. Arms: default, shared_front_end, decoder_table,
//! encoder_state_reuse. Every call to the spotter is timed under what it did: idle (only the wake word is wanted),
//! armed (the wake word was heard) or fresh (the last 3 seconds are read again to confirm the command).
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn main() -> Result<(), String> {
    use rightkit_dictation_engine::kws::{Kws, KwsSwitches, CONFIRM_TIMEOUT_SAMPLES};
    use rightkit_dictation_runtime::worker::replay_policy as policy;
    use serde_json::{json, Value};
    use std::{fs, io::Write, path::Path, time::Instant};

    const TAIL_SAMPLES: usize = 3 * 16_000;
    const FEED_SAMPLES: usize = 320;

    fn switches(arm: &str) -> Result<KwsSwitches, String> {
        let mut switches = KwsSwitches::default();
        match arm {
            "default" => {}
            "shared_front_end" => switches.shared_front_end = true,
            "decoder_table" => switches.decoder_table = true,
            "encoder_state_reuse" => switches.encoder_state_reuse = true,
            _ => return Err(format!("unknown arm {arm}")),
        }
        Ok(switches)
    }

    let args: Vec<_> = std::env::args().skip(1).collect();
    let [kws_dir, ort, jobs, output, arms @ ..] = args.as_slice() else {
        return Err("usage: kws_bench KWS_DIR ONNXRUNTIME JOBS_JSONL OUTPUT_JSONL [ARM...]".into());
    };
    rightkit_onnx::configure_runtime_with_options(
        [rightkit_onnx::RuntimeCandidate::new(
            Path::new(ort).to_path_buf(),
            rightkit_onnx::CandidateSource::Explicit,
        )],
        &rightkit_onnx::RuntimeBindingOptions {
            force_replace: true,
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    let rows: Vec<Value> = fs::read_to_string(jobs)
        .map_err(|e| e.to_string())?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let mut output = fs::File::create(output).map_err(|e| e.to_string())?;
    let default = ["default".to_string()];
    let arms = if arms.is_empty() { &default } else { arms };
    for arm in arms {
        let began = Instant::now();
        let mut kws = Kws::load_with_switches(Path::new(kws_dir), switches(arm)?)?;
        let load_ms = began.elapsed().as_secs_f64() * 1e3;
        writeln!(output, "{}", json!({"arm": arm, "load_ms": load_ms}))
            .map_err(|e| e.to_string())?;
        for row in &rows {
            let path = row["path"].as_str().ok_or("missing path")?;
            let wav = rightkit_audio::wav::read_wav_mono_f32(Path::new(path))
                .map_err(|e| e.to_string())?;
            if wav.sample_rate != 16_000 {
                return Err(format!("{path}: 16 kHz only"));
            }
            let mut audio = wav.samples;
            let spoken = audio.len();
            audio.resize(spoken + CONFIRM_TIMEOUT_SAMPLES, 0.0);
            kws.reset_stream()?;
            let mut calls: [Vec<f64>; 3] = Default::default();
            let (mut armed, mut armed_since, mut last_full) = (false, None, 0usize);
            let (mut heard, mut fired, mut wake) = (String::new(), None, None);
            let mut live = 0;
            while live < audio.len() {
                live = (live + FEED_SAMPLES).min(audio.len());
                if armed_since.is_some_and(|since| {
                    policy::tail_prefix_expired_samples(live.saturating_sub(since))
                }) {
                    armed = false;
                    armed_since = None;
                }
                if !policy::tail_probe_due(live, true) {
                    continue;
                }
                let start = live.saturating_sub(TAIL_SAMPLES);
                let fresh =
                    armed && policy::full_tail_fallback_due(armed, live.saturating_sub(last_full));
                let began = Instant::now();
                let (result, at) = if fresh {
                    last_full = live;
                    let (result, at, _) = kws.transcribe_scheduled_probe_result_with_wake_start(
                        &audio[start..live],
                        start,
                        live,
                        armed,
                        true,
                    )?;
                    (result, at)
                } else {
                    kws.transcribe_cascade_result_with_wake_start(
                        &audio[start..live],
                        start,
                        live,
                        armed,
                    )?
                };
                calls[if fresh { 2 } else { usize::from(armed) }]
                    .push(began.elapsed().as_secs_f64() * 1e3);
                if result.text.starts_with("zephyr ") {
                    heard = result.text["zephyr ".len()..].to_string();
                    fired = Some(live);
                    wake = at;
                    break;
                }
                armed = policy::candidate_armed_after_result(&result.text);
                if armed {
                    armed_since.get_or_insert(live);
                } else {
                    armed_since = None;
                }
            }
            let line = json!({
                "arm": arm, "id": row["id"], "expected": row["expected"], "heard": heard,
                "spoken_samples": spoken, "read_samples": live, "fired_sample": fired, "wake_sample": wake,
                "idle_ms": calls[0], "armed_ms": calls[1], "fresh_ms": calls[2],
            });
            writeln!(output, "{line}").map_err(|e| e.to_string())?;
        }
    }
    println!("{} recordings, {} arms", rows.len(), arms.len());
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn main() {
    eprintln!("kws_bench requires macOS or Windows");
}
