#[cfg(not(target_os = "macos"))]
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rightkit_ingest_protocol::EnginePaths;

/// ORT runtime file readiness — Windows ASR only; macOS ships no ORT dylib.
#[cfg(not(target_os = "macos"))]
pub(crate) fn dylib_exists(paths: &EnginePaths) -> bool {
    crate::ort::resolve_runtime(paths.ort_dylib_path.as_deref().map(Path::new)).is_ok()
}

/// Cold start of a bundled PyInstaller yt-dlp can exceed 30 seconds (#236).
const YTDLP_PROBE_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a yt-dlp that answered `--version` stays verified (#236).
const YTDLP_OK_TTL: Duration = Duration::from_secs(300);

/// Successful yt-dlp probes, by command, with the time each one passed.
static YTDLP_VERIFIED: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

pub(crate) fn command_available_ytdlp(paths: &EnginePaths) -> bool {
    let Some(cmd) = paths
        .ytdlp
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    probe_with_success_cache(&YTDLP_VERIFIED, cmd, YTDLP_OK_TTL, || {
        status_with_timeout(cmd, &["--version"], YTDLP_PROBE_TIMEOUT).unwrap_or(false)
    })
}

/// Run `probe` unless `key` passed within `ttl`. Only a pass is remembered, so
/// a missing tool is probed again on every Doctor run (#236).
fn probe_with_success_cache(
    cache: &Mutex<Vec<(String, Instant)>>,
    key: &str,
    ttl: Duration,
    probe: impl FnOnce() -> bool,
) -> bool {
    {
        let mut entries = cache.lock().unwrap_or_else(|p| p.into_inner());
        entries.retain(|(_, at)| at.elapsed() < ttl);
        if entries.iter().any(|(k, _)| k == key) {
            return true;
        }
    }
    let ok = probe();
    if ok {
        let mut entries = cache.lock().unwrap_or_else(|p| p.into_inner());
        entries.retain(|(k, _)| k != key);
        entries.push((key.to_string(), Instant::now()));
    }
    ok
}

/// Run `cmd args...` with no window and null stdio; `Ok(true)` when it exits
/// successfully within `timeout`, `Ok(false)` when it fails or its process tree
/// is terminated at the deadline, `Err` when it cannot launch.
fn status_with_timeout(cmd: &str, args: &[&str], timeout: Duration) -> Result<bool, String> {
    let output = run_tied(cmd, args, timeout).map_err(|e| e.to_string())?;
    Ok(output.status.success() && !output.timed_out)
}

/// `rightkit_child_process::run` for a program that must not outlive the engine.
pub(crate) fn run_tied(
    program: impl AsRef<std::ffi::OsStr>,
    args: &[&str],
    timeout: Duration,
) -> std::io::Result<rightkit_child_process::RunOutput> {
    let mut command = rightkit_child_process::OwnedCommand::new(program);
    command.command_mut().args(args);
    command.kill_on_parent_exit(true);
    let options = rightkit_child_process::RunOptions::new(timeout);
    rightkit_child_process::run_command(command, None, &options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_with_timeout_reports_success_failure_and_launch_error() {
        let (program, ok, bad): (&str, &[&str], &[&str]) = if cfg!(windows) {
            ("cmd", &["/C", "exit 0"], &["/C", "exit 3"])
        } else {
            ("sh", &["-c", "exit 0"], &["-c", "exit 3"])
        };
        assert_eq!(
            status_with_timeout(program, ok, Duration::from_secs(30)),
            Ok(true)
        );
        assert_eq!(
            status_with_timeout(program, bad, Duration::from_secs(30)),
            Ok(false)
        );
        assert!(status_with_timeout(
            "definitely-not-a-real-binary-xyz",
            &[],
            Duration::from_secs(5)
        )
        .is_err());
    }

    /// The test program runs itself again as the engine, is killed while its probe runs, and
    /// the probed tool must be gone.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_killed_engine_takes_its_probe_with_it() {
        const PID_FILE: &str = "RIGHTKIT_INGEST_ENGINE_KILLED_PID_FILE";
        if let Ok(pid_file) = std::env::var(PID_FILE) {
            let script = "echo $$ > \"$0\"; exec sleep 60";
            let _ = status_with_timeout(
                "/bin/sh",
                &["-c", script, &pid_file],
                Duration::from_secs(60),
            );
            return;
        }
        let dir = tempfile::tempdir().expect("scratch folder");
        let pid_file = dir.path().join("tool.pid");
        let program = std::env::current_exe().expect("this program");
        let mut engine = std::process::Command::new(program)
            .args([
                "--exact",
                "runtime_checks::tests::a_killed_engine_takes_its_probe_with_it",
            ])
            .env(PID_FILE, &pid_file)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("start the engine");
        let deadline = Instant::now() + Duration::from_secs(20);
        let tool = loop {
            let said = std::fs::read_to_string(&pid_file).unwrap_or_default();
            if let Ok(pid) = said.trim().parse::<std::num::NonZeroU32>() {
                break pid;
            }
            assert!(Instant::now() < deadline, "the tool did not start");
            std::thread::sleep(Duration::from_millis(10));
        };
        // The tool leads its own group; the tie is armed a few milliseconds after the start.
        let running = || rightkit_child_process::process_group_exists(tool).expect("group");
        std::thread::sleep(Duration::from_millis(500));
        assert!(running(), "the tool ended by itself");
        engine.kill().expect("kill the engine");
        engine.wait().expect("reap it");
        let deadline = Instant::now() + Duration::from_secs(10);
        while running() {
            assert!(Instant::now() < deadline, "the tool outlived the engine");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn successful_probe_is_remembered_within_ttl() {
        let cache = Mutex::new(Vec::new());
        let mut calls = 0;
        assert!(probe_with_success_cache(
            &cache,
            "yt-dlp",
            Duration::from_secs(60),
            || {
                calls += 1;
                true
            }
        ));
        assert!(probe_with_success_cache(
            &cache,
            "yt-dlp",
            Duration::from_secs(60),
            || {
                calls += 1;
                true
            }
        ));
        assert_eq!(calls, 1);
    }

    #[test]
    fn failed_probe_is_never_remembered() {
        let cache = Mutex::new(Vec::new());
        let mut calls = 0;
        assert!(!probe_with_success_cache(
            &cache,
            "yt-dlp",
            Duration::from_secs(60),
            || {
                calls += 1;
                false
            }
        ));
        assert!(!probe_with_success_cache(
            &cache,
            "yt-dlp",
            Duration::from_secs(60),
            || {
                calls += 1;
                false
            }
        ));
        assert_eq!(calls, 2);
    }

    #[test]
    fn expired_success_is_probed_again() {
        let cache = Mutex::new(Vec::new());
        let mut calls = 0;
        assert!(probe_with_success_cache(
            &cache,
            "yt-dlp",
            Duration::ZERO,
            || {
                calls += 1;
                true
            }
        ));
        assert!(probe_with_success_cache(
            &cache,
            "yt-dlp",
            Duration::ZERO,
            || {
                calls += 1;
                true
            }
        ));
        assert_eq!(calls, 2);
    }

    #[test]
    fn success_is_keyed_by_command() {
        let cache = Mutex::new(Vec::new());
        assert!(probe_with_success_cache(
            &cache,
            "a",
            Duration::from_secs(60),
            || true
        ));
        let mut calls = 0;
        assert!(!probe_with_success_cache(
            &cache,
            "b",
            Duration::from_secs(60),
            || {
                calls += 1;
                false
            }
        ));
        assert_eq!(calls, 1);
    }
}
