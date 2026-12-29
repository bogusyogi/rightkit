//! The in-process player against a real libmpv. Set `RIGHTKIT_LIBMPV` to its absolute path and run with `--ignored`.

#![cfg(feature = "libmpv")]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use rightkit_mpv::{Control, EmbeddedConfig, EmbeddedMpv, Source, Status, SubtitleStyle};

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

#[test]
#[ignore = "needs a libmpv: set RIGHTKIT_LIBMPV"]
fn external_subtitle_loads_and_reports_delay() {
    let library = PathBuf::from(std::env::var_os("RIGHTKIT_LIBMPV").expect("RIGHTKIT_LIBMPV"));
    let directory = tempfile::tempdir().expect("a directory");
    let audio = directory.path().join("silence.wav");
    let srt = directory.path().join("sample.srt");
    std::fs::write(&audio, silence()).expect("the audio file is written");
    std::fs::write(&srt, "1\n00:00:00,000 --> 00:00:00,400\nHello\n").expect("the srt is written");

    let player = EmbeddedMpv::start(
        EmbeddedConfig {
            library,
            view: None,
        },
        |_| {},
    )
    .expect("the player starts");
    player.control(Control::Volume(0.0)).expect("muted");
    player.load(&Source::File(audio), None).expect("loaded");
    assert_eq!(
        until(&player, |s| s == Status::Playing || s == Status::Ended),
        Status::Playing
    );
    player
        .control(Control::AddSubtitle {
            source: Source::File(srt),
            title: Some("English".into()),
            lang: Some("eng".into()),
        })
        .expect("subtitle added");
    player
        .control(Control::SubtitleStyle(SubtitleStyle::TranslucentBox))
        .expect("subtitle style");
    player
        .control(Control::SubtitleDelay(1.5))
        .expect("subtitle delay");

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let s = player.state();
        if s.subtitle_tracks.iter().any(|t| t.external) && (s.sub_delay - 1.5).abs() < 0.01 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let state = player.state();
    assert!(
        state.subtitle_tracks.iter().any(|t| t.external),
        "external subtitle track was not reported in PlayerState"
    );
    assert!(
        (state.sub_delay - 1.5).abs() < 0.01,
        "expected sub_delay ~1.5, got {}",
        state.sub_delay
    );
    player.stop();
}
