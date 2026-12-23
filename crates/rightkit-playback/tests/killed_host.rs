//! The host that prepares a copy is killed, so it cleans nothing up: its FFmpeg goes with it. This
//! test binary runs itself again as that host, with a shell script as FFmpeg.
#![cfg(unix)]

use std::num::NonZeroU32;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rightkit_child_process::process_group_exists;
use rightkit_ffmpeg::CancellationToken;
use rightkit_playback::{compatibility_copy, PlaybackSource};

const DIR: &str = "RIGHTKIT_PLAYBACK_KILLED_HOST_DIR";

#[test]
fn a_killed_host_takes_its_ffmpeg_with_it() {
    if let Some(dir) = std::env::var_os(DIR) {
        let dir = Path::new(&dir);
        let _ = compatibility_copy(
            &dir.join("ffmpeg"),
            &PlaybackSource::new(dir.join("clip.mp4")),
            &dir.join("cache"),
            &CancellationToken::new(),
        );
        return;
    }
    let dir = std::env::temp_dir().join(format!("rightkit-playback-killed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("clip.mp4"), b"made-up media").unwrap();
    let ffmpeg = dir.join("ffmpeg");
    let script = "#!/bin/sh\necho $$ > \"$(dirname \"$0\")/ffmpeg.pid\"\nexec sleep 60\n";
    std::fs::write(&ffmpeg, script).unwrap();
    std::fs::set_permissions(&ffmpeg, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut host = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_killed_host_takes_its_ffmpeg_with_it"])
        .env(DIR, &dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let group = loop {
        let said = std::fs::read_to_string(dir.join("ffmpeg.pid")).unwrap_or_default();
        if let Ok(pid) = said.trim().parse::<NonZeroU32>() {
            break pid;
        }
        assert!(Instant::now() < deadline, "FFmpeg did not start");
        std::thread::sleep(Duration::from_millis(10));
    };
    // FFmpeg leads its own group; the tie is armed a few milliseconds after the start.
    let running = || process_group_exists(group).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(running(), "FFmpeg ended by itself");
    host.kill().unwrap();
    host.wait().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while running() {
        assert!(Instant::now() < deadline, "FFmpeg outlived its host");
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_dir_all(&dir);
}
