//! A command run for an agent: a bounded view on the terminal, the whole output in a file.

use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_child_process::{CaptureOptions, CapturedOutput, OwnedCommand, run_command_capture};

const VIEW_BYTES: usize = 4 * 1024;
const RETAIN_BYTES: usize = 64 * 1024 * 1024;
const SPILL_KEEP: Duration = Duration::from_secs(24 * 60 * 60);
const RUN_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const TIMEOUT_EXIT: u8 = 124;

/// What names a captured run.
pub struct Spec<'a> {
    /// The command as the user types it, which starts every message.
    pub command: &'a str,
    pub app_name: &'a str,
    pub organisation: &'a str,
    /// The start of each kept file's name.
    pub spill_prefix: &'a str,
}

/// Runs `words` as a command, prints a bounded view of each stream, keeps the whole output in a
/// private file in the app's cache folder and returns the command's exit code.
pub fn run(spec: &Spec<'_>, words: &[String], env: &dyn Fn(&str) -> Option<OsString>) -> u8 {
    let words = match words.first().map(String::as_str) {
        Some("--") => &words[1..],
        _ => words,
    };
    let Some((program, rest)) = words.split_first() else {
        eprintln!("usage: {} -- <command> [arguments…]", spec.command);
        return 2;
    };
    let mut command = OwnedCommand::new(program);
    command.command_mut().args(rest);
    command.kill_on_parent_exit(true);
    let options = CaptureOptions::new()
        .timeout(RUN_TIMEOUT)
        .stdout_cap(RETAIN_BYTES)
        .stderr_cap(RETAIN_BYTES);
    let output = match run_command_capture(command, Some(&[]), &options) {
        Ok(output) => output,
        Err(error) => {
            eprintln!("{}: cannot run {program}: {error}", spec.command);
            return 127;
        }
    };
    let spill = write_spill(spec, env, &output.stdout, &output.stderr);
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    let wrote = out
        .write_all(&view(&output.stdout))
        .and_then(|()| out.flush())
        .and_then(|()| err.write_all(&view(&output.stderr)))
        .and_then(|()| match &spill {
            Ok(path) => writeln!(
                err,
                "{}: stdout {} bytes, stderr {} bytes, full output in {}",
                spec.command,
                output.stdout.total_bytes,
                output.stderr.total_bytes,
                path.display()
            ),
            Err(error) => writeln!(err, "{}: full output not kept: {error}", spec.command),
        })
        .and_then(|()| {
            if output.timed_out {
                writeln!(
                    err,
                    "{}: {program} did not finish within {} minutes and was stopped",
                    spec.command,
                    RUN_TIMEOUT.as_secs() / 60
                )
            } else {
                Ok(())
            }
        });
    if wrote.is_err() {
        return 1;
    }
    if output.timed_out {
        return TIMEOUT_EXIT;
    }
    exit_code(output.status)
}

fn view(captured: &CapturedOutput) -> Vec<u8> {
    let bytes = &captured.bytes;
    if captured.total_bytes <= (2 * VIEW_BYTES) as u64 {
        return bytes.clone();
    }
    let shown_bytes = if captured.truncated { 1 } else { 2 } * VIEW_BYTES as u64;
    let omitted = captured.total_bytes - shown_bytes;
    let mut shown = bytes[..VIEW_BYTES].to_vec();
    shown.extend_from_slice(format!("\n… {omitted} bytes omitted …\n").as_bytes());
    if captured.truncated {
        shown.extend_from_slice(b"(output passed the kept 64 MiB; its end is not shown)\n");
    } else {
        shown.extend_from_slice(&bytes[bytes.len() - VIEW_BYTES..]);
    }
    shown
}

fn write_spill(
    spec: &Spec<'_>,
    env: &dyn Fn(&str) -> Option<OsString>,
    stdout: &CapturedOutput,
    stderr: &CapturedOutput,
) -> Result<std::path::PathBuf, String> {
    let dirs = rightkit_fs::AppDirs::resolve_with(
        &rightkit_fs::AppId::new(spec.app_name, Some(spec.organisation)),
        &rightkit_fs::AppDirsOptions::new(rightkit_fs::AppDirsOs::current()),
        env,
    )
    .map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&dirs.cache).map_err(|error| error.to_string())?;
    remove_old_spills(spec, &dirs.cache);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_nanos();
    let path = dirs
        .cache
        .join(format!(
            "{}-{}-{stamp}.txt",
            spec.spill_prefix,
            std::process::id()
        ));
    let mut file = rightkit_fs::create_private_new(&path).map_err(|error| error.to_string())?;
    let written = file
        .write_all(&stdout.bytes)
        .and_then(|()| file.write_all(b"\n--- stderr ---\n"))
        .and_then(|()| file.write_all(&stderr.bytes))
        .and_then(|()| file.sync_all());
    if let Err(error) = written {
        drop(file);
        return Err(match std::fs::remove_file(&path) {
            Ok(()) => error.to_string(),
            Err(remove_error) => format!(
                "{error}; the partial file {} was not removed: {remove_error}",
                path.display()
            ),
        });
    }
    Ok(path)
}

fn remove_old_spills(spec: &Spec<'_>, dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(spec.spill_prefix) || !name.ends_with(".txt") {
            continue;
        }
        let old = entry
            .metadata()
            .ok()
            .filter(std::fs::Metadata::is_file)
            .and_then(|meta| meta.modified().ok())
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > SPILL_KEEP);
        if old
            && let Err(error) = std::fs::remove_file(entry.path())
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "{}: could not remove the old output file {}: {error}",
                spec.command,
                entry.path().display()
            );
        }
    }
}

fn exit_code(status: std::process::ExitStatus) -> u8 {
    if let Some(code) = status.code() {
        return u8::try_from(code & 0xff).unwrap_or(1);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return u8::try_from(128 + signal).unwrap_or(1);
        }
    }
    1
}
