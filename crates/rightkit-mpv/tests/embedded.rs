//! The in-process player against a real libmpv. Set `RIGHTKIT_LIBMPV` to its absolute path and run with `--ignored`.

#![cfg(feature = "libmpv")]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use rightkit_mpv::{Control, EmbeddedConfig, EmbeddedMpv, Source, Status};

/// Half a second of silence, as 8 kHz mono WAV.
fn silence() -> Vec<u8> {
    let samples = 4000u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    for word in [16u32, 0x0001_0001, 8000, 16000, 0x0010_0002] {
        wav.extend_from_slice(&word.to_le_bytes());
    }
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    wav.resize(wav.len() + samples as usize * 2, 0);
    wav
}

fn until(player: &EmbeddedMpv, wanted: impl Fn(Status) -> bool) -> Status {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = player.state().status;
        if wanted(status) || Instant::now() > deadline {
            return status;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "needs a libmpv: set RIGHTKIT_LIBMPV"]
fn a_file_plays_pauses_and_ends() {
    let library = PathBuf::from(std::env::var_os("RIGHTKIT_LIBMPV").expect("RIGHTKIT_LIBMPV"));
    let directory = tempfile::tempdir().expect("a directory");
    let file = directory.path().join("silence.wav");
    std::fs::write(&file, silence()).expect("the file is written");

    let player = EmbeddedMpv::start(
        EmbeddedConfig {
            library,
            view: None,
        },
        |_| {},
    )
    .expect("the player starts");
    player.control(Control::Volume(0.0)).expect("muted");
    player.load(&Source::File(file), None).expect("loaded");
    assert_eq!(
        until(&player, |s| s == Status::Playing || s == Status::Ended),
        Status::Playing
    );
    player.control(Control::Pause).expect("paused");
    assert_eq!(until(&player, |s| s == Status::Paused), Status::Paused);
    player.control(Control::Resume).expect("resumed");
    assert_eq!(until(&player, |s| s == Status::Ended), Status::Ended);
    player.stop();
}
