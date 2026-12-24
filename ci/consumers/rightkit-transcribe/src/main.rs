use std::path::Path;
use std::sync::{Arc, Mutex};

use rightkit_transcribe::rightkit_speech_client::HostRole;
use rightkit_transcribe::{transcribe, Event, Options, TranscribeError};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    let source = std::env::temp_dir().join(format!("rightkit-transcribe-{}", std::process::id()));
    check(
        "the source is written",
        std::fs::write(&source, b"x").is_ok(),
    );

    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let mut options = Options::new(HostRole::Neutral, "consumer", &["decode"], "en");
    options.on_event = Some(Arc::new(move |event: &Event<'_>| {
        if let Ok(mut log) = log.lock() {
            log.push(format!("{event:?}"));
        }
    }));
    let result = transcribe(&source, Path::new("no-such-ffmpeg"), &options);
    check(
        "a missing ffmpeg is an audio error",
        matches!(result, Err(TranscribeError::Audio(_))),
    );
    check(
        "the run reports its start and the decode",
        seen.lock()
            .is_ok_and(|log| *log == ["Starting", "Decoding"]),
    );
    println!("OK rightkit-transcribe 0.1.0 (registry consumer, public API)");
}
