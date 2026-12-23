//! The unit tests in `owner_diagnostics.rs` exercise the writer helpers directly.
//! They cannot catch the failure mode that matters in the field: the public
//! capture API is fire-and-forget over a channel, and the background writer only
//! logs a warning if a write fails, so a wrong root or an unwritable directory
//! would look exactly like success to the caller. This test drives the real
//! `capture_audio_parts` / `record_event` entry points with the real opt-in
//! marker and asserts the bytes exist.
//!
//! Single test on purpose: the app data root is injected once per process.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use rightkit_dictation_runtime::owner_diagnostics;

fn wait_for<T>(mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    // The writer is asynchronous; poll rather than sleeping a fixed slice.
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Some(found) = probe() {
            return Some(found);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    None
}

#[test]
fn owner_diagnostics_write_audio_and_unredacted_text_to_the_override_dir() {
    let base = std::env::temp_dir().join(format!(
        "rightkit-owner-runtime-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let app_data = base.join("app-data");
    let root = base.join("captures");
    std::fs::create_dir_all(&app_data).unwrap();
    assert!(rightkit_dictation_core::app_paths::set_app_data_root(
        app_data.clone()
    ));
    std::fs::write(
        app_data.join("owner-diagnostics.enabled"),
        root.to_str().expect("utf-8 temp path"),
    )
    .unwrap();

    // Text that MUST survive verbatim: this is the whole point of the owner
    // lane. The ordinary diagnostics log redacts transcripts; this one must not.
    let secret = "What is broken? Zephyr s";
    let session = "session-runtime-proof";

    // 0.25s of a 440Hz tone so the WAV has real, checkable content.
    let samples: Vec<f32> = (0..4000)
        .map(|n| (n as f32 * 440.0 * std::f32::consts::TAU / 16_000.0).sin() * 0.5)
        .collect();
    let (head, tail) = samples.split_at(3000);

    owner_diagnostics::capture_audio_parts(session, head, tail);
    owner_diagnostics::record_event(serde_json::json!({
        "event": "runtime_proof",
        "session_id": session,
        "raw_transcript": secret,
    }));

    let wav: PathBuf = wait_for(|| {
        std::fs::read_dir(root.join("audio"))
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ext| ext == "wav"))
    })
    .unwrap_or_else(|| panic!("no WAV written under {}", root.display()));

    let audio =
        rightkit_audio::wav::read_wav_mono_f32(&wav).expect("captured WAV must be readable");
    assert_eq!(audio.sample_rate, 16_000);
    let decoded: Vec<i16> = audio
        .samples
        .iter()
        .map(|v| (v * i16::MAX as f32).round() as i16)
        .collect();
    assert_eq!(
        decoded.len(),
        samples.len(),
        "capture must join the buffer and its tail, losing nothing"
    );
    assert!(
        decoded.iter().any(|s| s.abs() > 1000),
        "captured audio must contain the real signal, not silence"
    );

    let log = wait_for(|| {
        let body = std::fs::read_to_string(root.join("transcripts.jsonl")).ok()?;
        body.contains("runtime_proof").then_some(body)
    })
    .unwrap_or_else(|| panic!("no transcripts.jsonl under {}", root.display()));
    assert!(
        log.contains(secret),
        "owner transcript log must keep the text verbatim, got: {log}"
    );
    assert!(
        !log.contains("[redacted"),
        "owner transcript log must never be redacted, got: {log}"
    );

    let _ = std::fs::remove_dir_all(&base);
}
