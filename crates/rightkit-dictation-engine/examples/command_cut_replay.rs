//! Replay recordings that end in a spoken "zephyr stop" or "zephyr send" through the production spotter, the production
//! recogniser and the production cut, and time the model alignment that the cut replaced on the same transcript.
//!
//! Usage: command_cut_replay MODELS_DIR KWS_DIR ONNXRUNTIME JOBS_JSONL OUTPUT_JSONL
//! A job is {"id", "path", "intent": "stop"|"send"}. The output holds the spoken words: keep it out of the repository.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn main() -> Result<(), String> {
    use rightkit_dictation_engine::asr::{AsrEp, AsrRuntime};
    use rightkit_dictation_engine::kws::{Kws, CONFIRM_TIMEOUT_SAMPLES};
    use rightkit_dictation_inference::control_cleanup::{
        cleanup_confirmed_control_with_exact_retry, cut_confirmed_command,
    };
    use rightkit_text_polish::text_pipeline::ControlIntent;
    use serde_json::{json, Value};
    use std::{fs, io::Write, path::Path, time::Instant};

    const TAIL_SAMPLES: usize = 3 * 16_000;
    const STEP_SAMPLES: usize = 800;

    fn wake(kws: &mut Kws, audio: &[f32], command: &str) -> Result<Option<usize>, String> {
        kws.reset_stream()?;
        let mut audio = audio.to_vec();
        audio.resize(audio.len() + CONFIRM_TIMEOUT_SAMPLES, 0.0);
        let (mut armed, mut last) = (false, None);
        let mut live = 0;
        while live < audio.len() {
            live = (live + STEP_SAMPLES).min(audio.len());
            let start = live.saturating_sub(TAIL_SAMPLES);
            let (heard, at) = kws.transcribe_cascade_result_with_wake_start(
                &audio[start..live],
                start,
                live,
                armed,
            )?;
            armed = heard.text == "zephyr";
            if heard.text.starts_with("zephyr ") {
                if heard.text == command {
                    last = at;
                }
                kws.reset_stream()?;
            }
        }
        Ok(last)
    }

    let args: Vec<_> = std::env::args().skip(1).collect();
    let [models, kws_dir, ort, jobs, output] = args.as_slice() else {
        return Err(
            "usage: command_cut_replay MODELS_DIR KWS_DIR ONNXRUNTIME JOBS_JSONL OUTPUT_JSONL"
                .into(),
        );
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
    rightkit_dictation_core::app_paths::configure_app_data_dir_name("command-cut-replay");
    let mut kws = Kws::load(Path::new(kws_dir))?;
    #[cfg(target_os = "windows")]
    std::env::set_var("RIGHTKIT_ASR_BACKEND", "parakeet-tdt");
    let mut asr = AsrRuntime::load(Path::new(models), AsrEp::resolve_default())?;
    let rows: Vec<Value> = fs::read_to_string(jobs)
        .map_err(|e| e.to_string())?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let mut output = fs::File::create(output).map_err(|e| e.to_string())?;
    for row in &rows {
        let path = row["path"].as_str().ok_or("missing path")?;
        let wav =
            rightkit_audio::wav::read_wav_mono_f32(Path::new(path)).map_err(|e| e.to_string())?;
        if wav.sample_rate != 16_000 {
            return Err(format!("{path}: 16 kHz only"));
        }
        let audio = wav.samples;
        let (intent, command) = match row["intent"].as_str() {
            Some("stop") => (ControlIntent::Stop, "zephyr stop"),
            Some("send") => (ControlIntent::Send, "zephyr send"),
            _ => return Err("intent is stop or send".into()),
        };
        let began = Instant::now();
        let at = wake(&mut kws, &audio, command)?;
        let kws_ms = began.elapsed().as_secs_f64() * 1e3;
        let conditioned = rightkit_dictation_core::audio_conditioning::condition_for_asr(
            &audio, 16_000, "default",
        );
        let began = Instant::now();
        let full = asr.transcribe_final_result_under_lease(&conditioned)?;
        let asr_ms = began.elapsed().as_secs_f64() * 1e3;
        let words: Vec<_> = full
            .tokens
            .iter()
            .map(|token| json!([token.text, token.start, token.end]))
            .collect();
        let began = Instant::now();
        let (new, _) = cut_confirmed_command(full.clone(), intent, at.unwrap_or(0));
        let new_us = began.elapsed().as_secs_f64() * 1e6;
        let began = Instant::now();
        let old = cleanup_confirmed_control_with_exact_retry(
            full.clone(),
            &audio,
            intent,
            at.unwrap_or(0),
            |conditioned, command, earliest, exact| {
                #[cfg(target_os = "windows")]
                if exact {
                    return asr.align_control_suffix_exact_under_lease(
                        conditioned,
                        command,
                        earliest,
                    );
                }
                let _ = exact;
                asr.align_control_suffix_under_lease(conditioned, command, earliest)
            },
        );
        let old_ms = began.elapsed().as_secs_f64() * 1e3;
        let line = json!({
            "id": row["id"], "intent": row["intent"], "audio_sec": audio.len() as f64 / 16e3,
            "wake_sample": at, "kws_ms": kws_ms, "asr_ms": asr_ms, "text": full.text, "tokens": words,
            "new": {"text": new.transcript.text, "method": new.method, "boundary": new.boundary_sec, "us": new_us},
            "old": {"text": old.transcript.text, "method": old.method, "boundary": old.boundary_sec, "ms": old_ms},
        });
        writeln!(output, "{line}").map_err(|e| e.to_string())?;
    }
    println!("replayed {} recordings", rows.len());
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn main() {
    eprintln!("command_cut_replay requires macOS or Windows");
}
