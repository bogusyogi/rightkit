#![cfg(unix)]

use std::{io::Write, path::PathBuf};

use super::*;
use crate::FfmpegArg;

/// A stand-in binary: the runner only needs the path it runs.
struct FakeBinary {
    path: PathBuf,
}

impl FakeBinary {
    fn unverified(path: PathBuf) -> Self {
        Self { path }
    }
}

impl FfmpegBinary for FakeBinary {
    fn ffmpeg_path(&self) -> &Path {
        &self.path
    }
}

/// A POSIX shell stand-in for FFmpeg: `body` runs with the arguments in `$@`.
fn fake_ffmpeg(dir: &std::path::Path, body: &str) -> FakeBinary {
    use std::os::unix::fs::PermissionsExt;
    let path: PathBuf = dir.join("fake-ffmpeg");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    FakeBinary::unverified(path)
}

fn policy_opts(timeout: Duration, cancel: &CancellationToken) -> RunOptions<'static> {
    RunOptions::new(timeout, cancel.clone())
}

/// The deadline fires with zero kill grace while the child is exiting on its own and the
/// exit watcher is reaping it. The caller must see `TimedOut` (or the child's own result
/// when it finished first), never `RunError::Io` from the kill racing the exit.
#[test]
fn a_deadline_with_zero_grace_is_a_timeout_even_when_the_child_exits_during_the_kill() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ffmpeg(dir.path(), "exec sleep 0.05");
    let token = CancellationToken::new();
    for round in 0..200u64 {
        let opts = RunOptions::new(Duration::from_millis(30 + round % 40), token.clone())
            .with_kill_grace(Duration::ZERO);
        match run_with_progress(&bin, &FfmpegCommand::base("error"), opts) {
            Ok(_) | Err(RunError::TimedOut(_)) => {}
            other => {
                panic!("round {round}: expected TimedOut or a finished run, got {other:?}")
            }
        }
    }
}

fn read_pid_file(path: &Path) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(pid) = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| text.trim().parse().ok())
        {
            return pid;
        }
        assert!(Instant::now() < deadline, "pid file was not written");
        thread::sleep(Duration::from_millis(2));
    }
}

/// Running, and not a zombie that only waits for a reaper.
fn process_running(pid: i32) -> bool {
    let state = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .unwrap_or_default();
    !state.is_empty() && !state.starts_with('Z')
}

fn assert_dies_soon(pid: i32, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while process_running(pid) {
        assert!(Instant::now() < deadline, "{what}: process {pid} survived");
        thread::sleep(Duration::from_millis(5));
    }
}

/// A leader that leaves on TERM, and a straggler in its group that ignores TERM and holds
/// both output pipes. The straggler publishes its pid only after it set its trap, so a
/// cancel issued once the pid is known cannot race the trap.
fn term_resistant_straggler(dir: &Path) -> (FakeBinary, PathBuf) {
    let pid_file = dir.join("straggler.pid");
    let body = format!(
        "sh -c 'trap \"\" TERM; echo $$ > \"$0\"; exec sleep 30' '{}' &\n\
             trap 'exit 0' TERM\n\
             while :; do sleep 0.05; done",
        pid_file.display()
    );
    (fake_ffmpeg(dir, &body), pid_file)
}

/// The leader has already exited on its own and a straggler still holds both pipes.
fn straggler_after_the_leader_left(dir: &Path) -> (FakeBinary, PathBuf) {
    let pid_file = dir.join("straggler.pid");
    let body = format!("sleep 30 &\necho $! > '{}'\nexit 0", pid_file.display());
    (fake_ffmpeg(dir, &body), pid_file)
}

/// Cancels the run once the straggler has said it ignores TERM. Before the fix the exit
/// watcher reaped the leader as soon as TERM ended it, so the owner never escalated, the
/// straggler kept the pipes, and the run blocked joining its readers until the straggler
/// (30 s here) ended on its own.
fn cancelled_run_kills_a_term_resistant_straggler(
    run: impl FnOnce(&FakeBinary, CancellationToken) -> RunError,
) {
    let dir = tempfile::tempdir().unwrap();
    let (bin, pid_file) = term_resistant_straggler(dir.path());
    let token = CancellationToken::new();
    let canceller = token.clone();
    let (pid_tx, pid_rx) = mpsc::channel();
    let trigger = thread::spawn(move || {
        let pid = read_pid_file(&pid_file);
        pid_tx.send(pid).unwrap();
        canceller.cancel();
    });
    let started = Instant::now();
    let error = run(&bin, token);
    let elapsed = started.elapsed();
    trigger.join().unwrap();
    let straggler = pid_rx.recv().unwrap();
    assert!(matches!(error, RunError::Cancelled), "{error:?}");
    assert!(
        elapsed < Duration::from_secs(20),
        "the run waited {elapsed:?} for a straggler that ignores TERM"
    );
    assert_dies_soon(straggler, "cancelled run");
}

#[test]
fn a_cancelled_progress_run_kills_a_term_resistant_straggler_instead_of_waiting_for_it() {
    cancelled_run_kills_a_term_resistant_straggler(|bin, token| {
        let opts = RunOptions::unbounded(token).with_kill_grace(Duration::from_secs(5));
        run_with_progress(bin, &FfmpegCommand::base("error"), opts).unwrap_err()
    });
}

#[test]
fn a_cancelled_capture_run_kills_a_term_resistant_straggler_instead_of_waiting_for_it() {
    cancelled_run_kills_a_term_resistant_straggler(|bin, token| {
        let opts = RunOptions::unbounded(token).with_kill_grace(Duration::from_secs(5));
        run_capture_with(bin, &FfmpegCommand::base("error"), opts).unwrap_err()
    });
}

/// The deadline must stay live while the pipes drain: the leader is gone at once, a
/// straggler keeps both pipes open, and the run still ends at its deadline with the
/// straggler dead. Before the fix the deadline was dropped once the leader exited, and the
/// reader joins ran unbounded.
fn deadline_applies_while_a_straggler_holds_the_pipes(
    run: impl FnOnce(&FakeBinary, Duration) -> RunError,
) {
    let dir = tempfile::tempdir().unwrap();
    let (bin, pid_file) = straggler_after_the_leader_left(dir.path());
    let started = Instant::now();
    // The deadline must outlast the fake leader's start-up (shell launch, `sleep` spawn,
    // pid file write): under host load a 400 ms deadline fired first, killed the leader
    // before the straggler existed, and the pid file never appeared. The straggler sleeps
    // 30 s, so the run still has to end at the deadline, not at the straggler's end.
    let error = run(&bin, Duration::from_secs(4));
    let elapsed = started.elapsed();
    assert!(matches!(error, RunError::TimedOut(_)), "{error:?}");
    assert!(
        elapsed < Duration::from_secs(20),
        "the deadline was ignored for {elapsed:?} while a straggler held the pipes"
    );
    assert_dies_soon(read_pid_file(&pid_file), "timed out run");
}

#[test]
fn a_progress_run_still_times_out_while_a_straggler_holds_the_pipes_after_the_leader_exited() {
    deadline_applies_while_a_straggler_holds_the_pipes(|bin, timeout| {
        let opts = RunOptions::new(timeout, CancellationToken::new())
            .with_kill_grace(Duration::from_secs(5));
        run_with_progress(bin, &FfmpegCommand::base("error"), opts).unwrap_err()
    });
}

#[test]
fn a_capture_run_still_times_out_while_a_straggler_holds_the_pipes_after_the_leader_exited() {
    deadline_applies_while_a_straggler_holds_the_pipes(|bin, timeout| {
        let opts = RunOptions::new(timeout, CancellationToken::new())
            .with_kill_grace(Duration::from_secs(5));
        run_capture_with(bin, &FfmpegCommand::base("error"), opts).unwrap_err()
    });
}

/// The leader exits 0 and both pipes close at once, yet a descendant that sent its output
/// elsewhere keeps running. A normal completion must take the group down: before, the final
/// reap was a bare `wait`, which ended the group's killability and left the sleeper behind.
fn redirected_descendant(dir: &Path) -> (FakeBinary, PathBuf) {
    let pid_file = dir.join("sleeper.pid");
    let body = format!(
        "sleep 600 </dev/null >/dev/null 2>&1 &\necho $! > '{}'\nexit 0",
        pid_file.display()
    );
    (fake_ffmpeg(dir, &body), pid_file)
}

#[test]
fn a_normal_progress_run_does_not_leave_a_redirected_descendant_running() {
    let dir = tempfile::tempdir().unwrap();
    let (bin, pid_file) = redirected_descendant(dir.path());
    let opts = RunOptions::new(Duration::from_secs(20), CancellationToken::new());
    run_with_progress(&bin, &FfmpegCommand::base("error"), opts).unwrap();
    assert_dies_soon(read_pid_file(&pid_file), "completed progress run");
}

#[test]
fn a_normal_capture_run_does_not_leave_a_redirected_descendant_running() {
    let dir = tempfile::tempdir().unwrap();
    let (bin, pid_file) = redirected_descendant(dir.path());
    let opts = RunOptions::new(Duration::from_secs(20), CancellationToken::new());
    run_capture_with(&bin, &FfmpegCommand::base("error"), opts).unwrap();
    assert_dies_soon(read_pid_file(&pid_file), "completed capture run");
}

/// A descendant that kept the run's stdin pipe open blocks the feed once the pipe is full.
/// The run must stop that descendant before it joins the writer, so it returns promptly with
/// the descendant dead instead of waiting on a write nobody will read.
///
/// A background command in a non-interactive shell gets `/dev/null` for stdin unless it is
/// redirected explicitly, so the script saves the incoming pipe on descriptor 3, gives it to
/// the sleeper with `<&3`, and closes its own copy. The leader then stays alive until the
/// writer is observed stuck (no progress for a while with the pipe full), so the cleanup
/// is proven to run against a writer that is blocked, not one that has not started yet.
#[test]
fn a_descendant_holding_stdin_cannot_block_the_writer_join() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    const CHUNK: usize = 4 * 1024;
    const CHUNKS: usize = 4096; // 16 MiB, far more than any pipe buffer
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("sleeper.pid");
    let go_file = dir.path().join("writer-is-blocked");
    let bin = fake_ffmpeg(
        dir.path(),
        &format!(
            "exec 3<&0\nsleep 600 <&3 >/dev/null 2>&1 &\necho $! > '{pid}'\nexec 3<&-\n\
                 while [ ! -e '{go}' ]; do sleep 0.01; done\nexit 0",
            pid = pid_file.display(),
            go = go_file.display(),
        ),
    );
    let mut cmd = FfmpegCommand::base("error");
    cmd.stdin_piped(true).texts(["-i", "pipe:0"]);
    let opts = RunOptions::new(Duration::from_secs(20), CancellationToken::new());
    let written = AtomicUsize::new(0);
    let blocked_seen = AtomicUsize::new(usize::MAX);
    let started = Instant::now();
    let result = run_with_stdin(&bin, &cmd, opts, |mut stdin| {
        let finished = AtomicBool::new(false);
        thread::scope(|scope| {
            // Watches the progress counter; once it has stood still for 300 ms with bytes
            // written, the pipe is full and the write is blocked: let the leader exit.
            scope.spawn(|| {
                let mut last = usize::MAX;
                let mut still_since = Instant::now();
                while !finished.load(Ordering::SeqCst) {
                    let now = written.load(Ordering::SeqCst);
                    if now != last {
                        last = now;
                        still_since = Instant::now();
                    } else if now > 0 && still_since.elapsed() >= Duration::from_millis(300) {
                        blocked_seen.store(now, Ordering::SeqCst);
                        std::fs::write(&go_file, b"go").unwrap();
                        return;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            });
            let chunk = vec![0u8; CHUNK];
            let outcome = (|| -> io::Result<()> {
                for _ in 0..CHUNKS {
                    stdin.write_all(&chunk)?;
                    written.fetch_add(CHUNK, Ordering::SeqCst);
                }
                Ok(())
            })();
            finished.store(true, Ordering::SeqCst);
            outcome
        })
    });
    let elapsed = started.elapsed();
    assert!(result.is_ok(), "{result:?}");
    let seen = blocked_seen.load(Ordering::SeqCst);
    assert!(
        seen != usize::MAX && seen < CHUNK * CHUNKS,
        "the writer was never observed blocked on a full pipe (progress {seen})"
    );
    assert!(
        elapsed < Duration::from_secs(15),
        "the writer join waited {elapsed:?} on a descendant holding stdin"
    );
    assert_dies_soon(read_pid_file(&pid_file), "run with a stdin holder");
}

/// stderr that never contains a newline must not grow the retained text or the reader's
/// buffer: one megabyte in, at most the cap out.
#[test]
fn unterminated_stderr_is_bounded_in_the_failure_tail() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ffmpeg(
        dir.path(),
        "head -c 1048576 /dev/zero | tr '\\0' x >&2\nexit 1",
    );
    let opts = RunOptions::new(Duration::from_secs(20), CancellationToken::new());
    let error = run_with_progress(&bin, &FfmpegCommand::base("error"), opts).unwrap_err();
    let RunError::Failed { stderr_tail, .. } = error else {
        panic!("expected Failed, got {error:?}");
    };
    assert!(
        stderr_tail.len() <= STDERR_TAIL_BYTES,
        "kept {} bytes",
        stderr_tail.len()
    );
    assert!(stderr_tail.contains("dropped"), "{stderr_tail}");
}

/// Many short lines keep only the newest ones, within the same byte cap.
#[test]
fn many_stderr_lines_keep_the_newest_within_the_cap() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ffmpeg(
        dir.path(),
        "i=0\nwhile [ $i -lt 3000 ]; do echo \"line $i\" >&2; i=$((i+1)); done\nexit 1",
    );
    let opts = RunOptions::new(Duration::from_secs(20), CancellationToken::new());
    let error = run_with_progress(&bin, &FfmpegCommand::base("error"), opts).unwrap_err();
    let RunError::Failed { stderr_tail, .. } = error else {
        panic!("expected Failed, got {error:?}");
    };
    assert!(stderr_tail.len() <= STDERR_TAIL_BYTES);
    assert!(stderr_tail.ends_with("line 2999"), "{stderr_tail}");
    assert!(!stderr_tail.contains("line 0\n"));
}

/// An unterminated stdout line is read and dropped, never buffered whole, and does not
/// stop later progress from being parsed.
#[test]
fn an_oversized_unterminated_stdout_line_is_dropped_not_buffered() {
    let mut seen = Vec::new();
    let mut data = vec![b'x'; PROGRESS_LINE_LIMIT * 3];
    data.extend_from_slice(b"\nframe=7\nprogress=end\n");
    read_lines(io::Cursor::new(data), |line| seen.push(line));
    assert_eq!(seen, ["frame=7", "progress=end"]);
}

#[test]
fn each_progress_block_reaches_the_callback_and_the_last_one_is_the_report() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ffmpeg(
        dir.path(),
        "echo frame=5; echo out_time_us=500000; echo progress=continue; echo frame=9; echo out_time_us=900000; echo progress=end",
    );
    let token = CancellationToken::new();
    let mut seen = Vec::new();
    let mut on_progress = |event: &ProgressEvent| seen.push(event.clone());
    let mut opts = RunOptions::new(Duration::from_secs(20), token.clone());
    opts.on_progress = Some(&mut on_progress);
    let report = run_with_progress(&bin, &FfmpegCommand::base("error"), opts).unwrap();
    assert_eq!(
        seen,
        [
            ProgressEvent {
                frame: 5,
                out_time_ms: 500,
                end: false,
            },
            ProgressEvent {
                frame: 9,
                out_time_ms: 900,
                end: true,
            },
        ]
    );
    assert_eq!((report.frames, report.out_time_ms), (9, 900));
}

#[test]
fn stdin_feed_reaches_the_child_and_removes_nostdin() {
    let dir = tempfile::tempdir().unwrap();
    // Exits 3 if -nostdin survived, otherwise reports how many bytes it read.
    let bin = fake_ffmpeg(
        dir.path(),
        r#"case " $* " in *" -nostdin "*) exit 3;; esac
n=$(cat | wc -c)
printf 'frame=%s\nout_time_us=2000000\nprogress=end\n' "$n""#,
    );
    let mut cmd = FfmpegCommand::base("error");
    cmd.stdin_piped(true).texts(["-i", "pipe:0"]);
    assert!(!cmd
        .args()
        .iter()
        .any(|a| matches!(a, FfmpegArg::Text(t) if t == "-nostdin")));
    let token = CancellationToken::new();
    let report = run_with_stdin(
        &bin,
        &cmd,
        policy_opts(Duration::from_secs(20), &token),
        |mut stdin| stdin.write_all(b"hello"),
    )
    .unwrap();
    assert_eq!(report.frames, 5);
    assert_eq!(report.out_time_ms, 2000);
    assert_eq!(report.progress_events, 1);
}

#[test]
fn plain_commands_keep_nostdin_and_feeds_need_a_piped_command() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ffmpeg(
        dir.path(),
        r#"case " $* " in *" -nostdin "*) exit 3;; esac
exit 0"#,
    );
    let token = CancellationToken::new();
    let plain = FfmpegCommand::base("error");
    assert!(matches!(
        run_with_progress(&bin, &plain, policy_opts(Duration::from_secs(20), &token)),
        Err(RunError::Failed { .. })
    ));
    let result = run_with_stdin(
        &bin,
        &plain,
        policy_opts(Duration::from_secs(20), &token),
        |_| Ok(()),
    );
    assert!(matches!(
        result,
        Err(RunError::Io(e)) if e.kind() == io::ErrorKind::InvalidInput
    ));
}

#[test]
fn a_feed_error_other_than_broken_pipe_fails_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ffmpeg(dir.path(), "cat >/dev/null");
    let mut cmd = FfmpegCommand::base("error");
    cmd.stdin_piped(true).texts(["-i", "pipe:0"]);
    let token = CancellationToken::new();
    let result = run_with_stdin(
        &bin,
        &cmd,
        policy_opts(Duration::from_secs(20), &token),
        |_| Err(io::Error::other("source vanished")),
    );
    assert!(matches!(result, Err(RunError::Io(_))));
}

#[test]
fn a_child_that_stops_reading_early_after_success_is_not_a_feed_error() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ffmpeg(dir.path(), "exit 0");
    let mut cmd = FfmpegCommand::base("error");
    cmd.stdin_piped(true).texts(["-i", "pipe:0"]);
    let token = CancellationToken::new();
    let result = run_with_stdin(
        &bin,
        &cmd,
        policy_opts(Duration::from_secs(20), &token),
        |mut stdin| {
            // Far more than a pipe buffer, so the write must hit the closed pipe.
            let block = vec![0u8; 1 << 20];
            for _ in 0..8 {
                stdin.write_all(&block)?;
            }
            Ok(())
        },
    );
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn cancelling_a_blocked_feed_stops_the_child_and_returns() {
    let dir = tempfile::tempdir().unwrap();
    // Never reads stdin, so a large write blocks until the child is stopped.
    let bin = fake_ffmpeg(dir.path(), "exec sleep 30");
    let mut cmd = FfmpegCommand::base("error");
    cmd.stdin_piped(true).texts(["-i", "pipe:0"]);
    let token = CancellationToken::new();
    let canceller = token.clone();
    let started = Instant::now();
    let trigger = thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        canceller.cancel();
    });
    let result = run_with_stdin(
        &bin,
        &cmd,
        policy_opts(Duration::from_secs(60), &token),
        |mut stdin| {
            let block = vec![0u8; 16 << 20];
            stdin.write_all(&block)
        },
    );
    trigger.join().unwrap();
    assert!(matches!(result, Err(RunError::Cancelled)), "{result:?}");
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[test]
fn unbounded_runs_finish_without_a_deadline_and_still_honour_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let quick = fake_ffmpeg(dir.path(), "printf 'progress=end\\n'");
    let cmd = FfmpegCommand::base("error");
    let report = run_with_progress(
        &quick,
        &cmd,
        RunOptions::unbounded(CancellationToken::new()),
    )
    .unwrap();
    assert_eq!(report.progress_events, 1);

    let dir2 = tempfile::tempdir().unwrap();
    let slow = fake_ffmpeg(dir2.path(), "exec sleep 30");
    let token = CancellationToken::new();
    let canceller = token.clone();
    let trigger = thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        canceller.cancel();
    });
    let started = Instant::now();
    let result = run_with_progress(&slow, &cmd, RunOptions::unbounded(token));
    trigger.join().unwrap();
    assert!(matches!(result, Err(RunError::Cancelled)), "{result:?}");
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[test]
fn a_deadline_too_large_to_represent_never_fires() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ffmpeg(dir.path(), "printf 'progress=end\\n'");
    let cmd = FfmpegCommand::base("error");
    let report = run_with_progress(
        &bin,
        &cmd,
        RunOptions::new(Duration::MAX, CancellationToken::new()),
    )
    .unwrap();
    assert_eq!(report.progress_events, 1);
    let captured = run_capture_with(
        &bin,
        &cmd,
        RunOptions::unbounded(CancellationToken::new()).with_deadline(Some(Duration::MAX)),
    )
    .unwrap();
    assert!(captured.status.success());
}

#[test]
fn spawn_streaming_gives_the_caller_both_pipes_and_stops_the_child_on_drop() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ffmpeg(dir.path(), "cat");
    let mut cmd = FfmpegCommand::base("error");
    cmd.stdin_piped(true).texts(["-i", "pipe:0"]);
    let mut child = spawn_streaming(
        &bin,
        &cmd,
        StdioPolicy {
            stdin: StdioMode::Piped,
            stdout: StdioMode::Piped,
            stderr: StdioMode::Null,
        },
    )
    .unwrap();
    let mut stdin = child.take_stdin().unwrap();
    let mut stdout = child.take_stdout().unwrap();
    stdin.write_all(b"streamed").unwrap();
    drop(stdin);
    let mut echoed = Vec::new();
    stdout.read_to_end(&mut echoed).unwrap();
    assert_eq!(echoed, b"streamed");
    assert!(child.wait().unwrap().success());

    let dir2 = tempfile::tempdir().unwrap();
    let slow = fake_ffmpeg(dir2.path(), "exec sleep 30");
    let child =
        spawn_streaming(&slow, &FfmpegCommand::base("error"), StdioPolicy::default()).unwrap();
    let started = Instant::now();
    drop(child);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn spawn_streaming_refuses_stdin_piping_without_a_piped_command() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ffmpeg(dir.path(), "exit 0");
    let result = spawn_streaming(
        &bin,
        &FfmpegCommand::base("error"),
        StdioPolicy {
            stdin: StdioMode::Piped,
            ..StdioPolicy::default()
        },
    );
    assert!(matches!(result, Err(RunError::Io(e)) if e.kind() == io::ErrorKind::InvalidInput));
}

#[test]
fn cancel_and_deadline_still_stop_a_waiting_run_promptly() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ffmpeg(dir.path(), "exec sleep 30");
    let cmd = FfmpegCommand::base("error");
    let started = Instant::now();
    let result = run_capture(
        &bin,
        &cmd,
        Duration::from_millis(150),
        &CancellationToken::new(),
    );
    assert!(matches!(result, Err(RunError::TimedOut(_))));
    assert!(started.elapsed() < Duration::from_secs(10));

    let token = CancellationToken::new();
    let canceller = token.clone();
    let helper = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        canceller.cancel();
    });
    let started = Instant::now();
    let result = run_capture_with(&bin, &cmd, RunOptions::unbounded(token));
    helper.join().unwrap();
    assert!(matches!(result, Err(RunError::Cancelled)));
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn current_dir_resolves_relative_files_and_bad_dirs_are_typed_errors() {
    let bin_dir = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("cmds.txt"), "hello").unwrap();
    // Fails (exit 1) unless the relative file is visible; prints it otherwise.
    let bin = fake_ffmpeg(bin_dir.path(), "cat cmds.txt || exit 1");
    let cmd = FfmpegCommand::base("error");
    let token = CancellationToken::new();
    let without = run_capture(&bin, &cmd, Duration::from_secs(20), &token).unwrap();
    assert!(
        !without.status.success(),
        "inherited cwd must not see the file"
    );
    let opts =
        RunOptions::new(Duration::from_secs(20), token.clone()).with_current_dir(work.path());
    let with = run_capture_with(&bin, &cmd, opts).unwrap();
    assert!(with.status.success());
    assert_eq!(with.stdout, b"hello");

    let missing = work.path().join("nope");
    let opts = RunOptions::new(Duration::from_secs(20), token.clone()).with_current_dir(&missing);
    assert!(matches!(
        run_capture_with(&bin, &cmd, opts),
        Err(RunError::InvalidCurrentDir {
            reason: "does not exist",
            ..
        })
    ));
    let file = work.path().join("cmds.txt");
    let opts = RunOptions::new(Duration::from_secs(20), token.clone()).with_current_dir(&file);
    assert!(matches!(
        run_with_progress(&bin, &cmd, opts),
        Err(RunError::InvalidCurrentDir {
            reason: "is not a directory",
            ..
        })
    ));
    assert!(matches!(
        spawn_streaming_in(&bin, &cmd, StdioPolicy::default(), Some(&missing)),
        Err(RunError::InvalidCurrentDir { .. })
    ));
    let mut child =
        spawn_streaming_in(&bin, &cmd, StdioPolicy::default(), Some(work.path())).unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn a_relative_program_path_is_pinned_before_the_directory_changes() {
    let work = tempfile::tempdir().unwrap();
    // A decoy with the same bare name inside the new cwd must never run.
    let decoy = work.path().join("true");
    std::fs::write(&decoy, "#!/bin/sh\nexit 9\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&decoy, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let bin = FakeBinary::unverified(PathBuf::from("true"));
    let opts = RunOptions::new(Duration::from_secs(20), CancellationToken::new())
        .with_current_dir(work.path());
    let out = run_capture_with(&bin, &FfmpegCommand::base("error"), opts).unwrap();
    assert!(out.status.success(), "decoy in cwd must not be executed");
}

/// The process that runs FFmpeg is killed, so it cleans nothing up: its FFmpeg goes with it. This
/// test binary runs itself again as that process, once per runner.
#[test]
fn a_killed_process_takes_its_ffmpeg_with_it() {
    const RUNNER: &str = "RIGHTKIT_FFMPEG_KILLED_RUNNER";
    const DIR: &str = "RIGHTKIT_FFMPEG_KILLED_DIR";
    let long = Duration::from_secs(60);
    if let (Ok(runner), Some(dir)) = (std::env::var(RUNNER), std::env::var_os(DIR)) {
        let bin = fake_ffmpeg(
            Path::new(&dir),
            "echo $$ > \"$(dirname \"$0\")/ffmpeg.pid\"\nexec sleep 60",
        );
        let (cmd, token) = (FfmpegCommand::base("error"), CancellationToken::new());
        if runner == "progress" {
            let _ = run_with_progress(&bin, &cmd, policy_opts(long, &token));
        } else {
            let _ = run_capture(&bin, &cmd, long, &token);
        }
        return;
    }
    for runner in ["progress", "capture"] {
        let dir = tempfile::tempdir().unwrap();
        let mut process = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "runner::tests::a_killed_process_takes_its_ffmpeg_with_it",
            ])
            .env(RUNNER, runner)
            .env(DIR, dir.path())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let ffmpeg = read_pid_file(&dir.path().join("ffmpeg.pid"));
        // The tie is armed a few milliseconds after the start.
        thread::sleep(Duration::from_millis(500));
        assert!(process_running(ffmpeg), "{runner}: it ended by itself");
        process.kill().unwrap();
        process.wait().unwrap();
        assert_dies_soon(ffmpeg, runner);
    }
}
