use std::{io, path::Path, thread, time::Duration};

use rightkit_child_process::{OwnedCommand, ProcessPriority, RunnerFailure, RunnerPhase};
use rightkit_ffmpeg::{
    runner::{run_with_progress, RunError, RunOptions},
    CancellationToken, VerifiedFfmpeg,
};

use crate::args::normalize_ffmpeg_command;
use crate::ssrf_proxy::EgressProxy;

/// Ceiling for one normalize run. The original app had no timeout before; this only
/// bounds a wedged FFmpeg, and 20-90 minute media finishes far inside it.
const FFMPEG_TIMEOUT: Duration = Duration::from_secs(6 * 60 * 60);
/// How often the calling thread samples `should_cancel` while FFmpeg runs.
const FFMPEG_CANCEL_POLL: Duration = Duration::from_millis(50);

/// Run the verified ffmpeg to convert `input` → `out_wav` (16 kHz mono PCM s16le).
///
/// The binary was already verified by the caller, which also hands the same
/// path to yt-dlp. Cancellation is sampled from `should_cancel` on this thread
/// and forwarded to the `rightkit-ffmpeg` runner, which stops the whole FFmpeg
/// tree. The run is placed at the same priority as the fetch children.
pub(crate) fn run_ffmpeg_cancelable(
    ffmpeg: &VerifiedFfmpeg,
    input: &Path,
    out_wav: &Path,
    should_cancel: &impl Fn() -> bool,
) -> Result<(), String> {
    let command = normalize_ffmpeg_command(input, out_wav);
    let token = CancellationToken::new();
    let worker_result = thread::scope(|scope| {
        let worker = scope.spawn(|| {
            run_with_progress(
                ffmpeg,
                &command,
                RunOptions::new(FFMPEG_TIMEOUT, token.clone()).with_priority(FETCH_CHILD_PRIORITY),
            )
        });
        while !worker.is_finished() {
            if should_cancel() {
                token.cancel();
            }
            thread::sleep(FFMPEG_CANCEL_POLL);
        }
        worker.join()
    });
    let report = worker_result.map_err(|_| "ffmpeg worker panicked".to_string())?;
    match report {
        Ok(_) => Ok(()),
        Err(RunError::Cancelled) => Err("cancelled".into()),
        Err(RunError::Failed {
            status,
            stderr_tail,
        }) => Err(format!(
            "ffmpeg exited with {status}: {}",
            crate::stderr_tail(&stderr_tail)
        )),
        Err(RunError::TimedOut(limit)) => Err(format!("ffmpeg timed out after {limit:?}")),
        Err(RunError::Spawn(error)) => Err(format!(
            "failed to launch ffmpeg ({}): {error}",
            ffmpeg.path().display()
        )),
        Err(RunError::Io(error)) => Err(format!("ffmpeg i/o failure: {error}")),
        // RunError is non-exhaustive; this crate never sets a working directory,
        // so anything else is reported as a launch failure with the crate's text.
        Err(error) => Err(format!(
            "failed to launch ffmpeg ({}): {error}",
            ffmpeg.path().display()
        )),
    }
}

/// Fetch children (yt-dlp) run at `Efficient` priority: `BelowNormal`
/// plus the platform's energy class, so the app stays responsive (#184). The
/// ffmpeg runs in this crate take the same priority through `RunOptions`.
pub(crate) const FETCH_CHILD_PRIORITY: ProcessPriority = ProcessPriority::Efficient;

/// Most stdout kept from a fetch child (`StreamOptions::stdout_tail_cap`). yt-dlp prints the
/// `SR_TITLE=` / `SR_DURATION=` records before the download and then one `[download]` progress
/// line per update, so the tail must outlast a long download for the earlier records to survive.
pub(crate) const FETCH_STDOUT_CAP: usize = 16 * 1024 * 1024;

/// The yt-dlp command from the configured `ytdlp_cmd` (executable plus leading arguments),
/// owned, at fetch priority and gone with this process however it ends, ready for
/// `rightkit_child_process::run_streaming`.
pub(crate) fn fetch_command(ytdlp_cmd: &[String]) -> Result<OwnedCommand, String> {
    let (exe, leading) = ytdlp_cmd
        .split_first()
        .ok_or_else(|| "ytdlp_cmd is empty".to_string())?;
    let mut command = OwnedCommand::new(exe);
    command.command_mut().args(leading);
    command.process_priority(FETCH_CHILD_PRIORITY);
    command.kill_on_parent_exit(true);
    Ok(command)
}

/// Proxy settings a child would otherwise take from the environment.
const PROXY_VARIABLES: [&str; 10] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "FTP_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "ftp_proxy",
    "all_proxy",
    "no_proxy",
];

/// [`fetch_command`] for a remote URL: yt-dlp takes `proxy` for every request, and no proxy
/// setting of the environment sends one around it. `args` are the run's yt-dlp arguments.
pub(crate) fn proxied_fetch_command(
    ytdlp_cmd: &[String],
    args: &[String],
    proxy: &EgressProxy,
) -> Result<OwnedCommand, String> {
    let mut command = fetch_command(ytdlp_cmd)?;
    let child = command.command_mut();
    for name in PROXY_VARIABLES {
        child.env_remove(name);
    }
    // No configuration file of the host or the working directory adds to these arguments.
    child
        .args(["--ignore-config", "--proxy"])
        .arg(proxy.url())
        .args(args);
    Ok(command)
}

/// The caller-facing text of a failed `run_streaming` call: a spawn failure names the launch,
/// anything else (a read, wait or drain failure) names the tool and the cause.
pub(crate) fn stream_error(label: &str, error: &io::Error) -> String {
    match RunnerFailure::from_io(error).map(RunnerFailure::phase) {
        Some(RunnerPhase::Spawn) => format!("failed to launch {label}: {error}"),
        _ => format!("{label} failed: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_child_process::{run_streaming, StreamOptions};

    #[test]
    fn fetch_children_run_efficient() {
        assert_eq!(FETCH_CHILD_PRIORITY, ProcessPriority::Efficient);
    }

    #[test]
    fn fetch_command_refuses_an_empty_command() {
        assert_eq!(fetch_command(&[]).unwrap_err(), "ytdlp_cmd is empty");
    }

    #[test]
    fn a_remote_fetch_is_told_to_use_the_proxy() {
        let proxy = EgressProxy::start().expect("proxy");
        let mut command = proxied_fetch_command(
            &["yt-dlp".to_string()],
            &["https://example.com/v".to_string()],
            &proxy,
        )
        .expect("command");
        let child = command.command_mut();
        let args: Vec<_> = child.get_args().map(|a| a.to_string_lossy()).collect();
        assert_eq!(
            args,
            [
                "--ignore-config",
                "--proxy",
                &proxy.url(),
                "https://example.com/v"
            ]
        );
        assert!(child
            .get_envs()
            .any(|(name, value)| name.eq_ignore_ascii_case("NO_PROXY") && value.is_none()));
    }

    #[test]
    fn a_missing_program_is_reported_as_a_launch_failure() {
        let command =
            fetch_command(&["rightkit-no-such-yt-dlp-binary".to_string()]).expect("command");
        let error = run_streaming(
            command,
            &StreamOptions::new(),
            &|| false,
            &mut |_| {},
            &mut |_| {},
        )
        .expect_err("a missing program cannot start");
        let text = stream_error("yt-dlp", &error);
        assert!(text.starts_with("failed to launch yt-dlp: "), "{text}");
    }

    #[cfg(not(windows))]
    #[test]
    fn fetch_command_streams_stderr_lines_and_stdout() {
        let mut command = fetch_command(&["sh".to_string(), "-c".to_string()]).expect("command");
        command
            .command_mut()
            .arg(r"printf 'one\rtwo\r\nthree\n' >&2; printf out");
        let mut lines = Vec::new();
        let mut stdout = Vec::new();
        let options = StreamOptions::new().stdout_tail_cap(FETCH_STDOUT_CAP);
        let output = run_streaming(
            command,
            &options,
            &|| false,
            &mut |bytes| stdout.extend_from_slice(bytes),
            &mut |line| lines.push(line.to_string()),
        )
        .expect("test child runs");
        assert_eq!(lines, ["one", "two", "three"]);
        assert_eq!(stdout, b"out");
        assert_eq!(output.stderr_tail, "one\ntwo\nthree");
        assert_eq!(output.stdout_tail, b"out");
    }

    #[cfg(windows)]
    #[test]
    fn fetch_command_streams_stderr_lines_and_stdout() {
        let mut command = fetch_command(&["cmd".to_string(), "/C".to_string()]).expect("command");
        command.command_mut().arg("echo one 1>&2 & echo two 1>&2");
        let mut lines = Vec::new();
        let output = run_streaming(
            command,
            &StreamOptions::new(),
            &|| false,
            &mut |_| {},
            &mut |line| lines.push(line.trim_end().to_string()),
        )
        .expect("test child runs");
        assert_eq!(lines, ["one", "two"]);
        assert!(output.stderr_tail.contains("two"));
    }

    #[test]
    fn cancelable_command_kills_child_process() {
        #[cfg(windows)]
        let mut command = fetch_command(&["cmd".to_string(), "/C".to_string()]).expect("command");
        #[cfg(windows)]
        command.command_mut().arg("ping -n 6 127.0.0.1 > NUL");
        #[cfg(not(windows))]
        let mut command = fetch_command(&["sh".to_string(), "-c".to_string()]).expect("command");
        #[cfg(not(windows))]
        command.command_mut().arg("sleep 5");
        let output = run_streaming(
            command,
            &StreamOptions::new(),
            &|| true,
            &mut |_| {},
            &mut |_| {},
        )
        .expect("a cancelled child is a normal return");
        assert!(output.cancelled);
    }

    /// The process that fetches is killed, so it cleans nothing up: its tool goes with it. This test
    /// binary runs itself again as that process.
    #[cfg(unix)]
    #[test]
    fn a_process_that_is_killed_or_quits_takes_its_fetch_tool_with_it() {
        use std::time::{Duration, Instant};
        const PID_FILE: &str = "RIGHTKIT_MEDIA_FETCH_KILLED_PID_FILE";
        if let Ok(pid_file) = std::env::var(PID_FILE) {
            let tool = [
                "/bin/sh",
                "-c",
                "echo $$ > \"$0\"; exec sleep 60",
                &pid_file,
            ];
            let quit = std::path::PathBuf::from(format!("{pid_file}.quit"));
            std::thread::spawn(move || loop {
                if quit.exists() {
                    std::process::exit(0);
                }
                std::thread::sleep(Duration::from_millis(10));
            });
            let command = fetch_command(&tool.map(String::from)).expect("command");
            let options = StreamOptions::new();
            let _ = run_streaming(command, &options, &|| false, &mut |_| {}, &mut |_| {});
            return;
        }
        for quits in [false, true] {
            let dir = tempfile::tempdir().expect("scratch folder");
            let pid_file = dir.path().join("tool.pid");
            let program = std::env::current_exe().expect("this program");
            let mut process = std::process::Command::new(program)
                .args([
                    "--exact",
                    "process::tests::a_process_that_is_killed_or_quits_takes_its_fetch_tool_with_it",
                ])
                .env(PID_FILE, &pid_file)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("start the fetching process");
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
            if quits {
                std::fs::write(format!("{}.quit", pid_file.display()), "").expect("ask it to quit");
            } else {
                process.kill().expect("kill the fetching process");
            }
            process.wait().expect("reap it");
            let deadline = Instant::now() + Duration::from_secs(10);
            while running() {
                assert!(Instant::now() < deadline, "the tool outlived its process");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}
