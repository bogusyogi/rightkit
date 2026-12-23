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
    let output =
        rightkit_child_process::run(cmd, args, &rightkit_child_process::RunOptions::new(timeout))
            .map_err(|e| e.to_string())?;
    Ok(output.status.success() && !output.timed_out)
}
