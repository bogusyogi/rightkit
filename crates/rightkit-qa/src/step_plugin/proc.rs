use super::link::{Child, Link};
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, Instant};

const STDERR_TAIL: usize = 64 * 1024;
const DRAIN_MS: u64 = 10_000;

pub struct Ran {
    pub exit: i64,
    pub stdout: String,
    pub stderr: String,
    pub elapsed_ms: u64,
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

fn tail(bytes: Vec<u8>) -> String {
    let from = bytes.len().saturating_sub(STDERR_TAIL);
    String::from_utf8_lossy(&bytes[from..]).into_owned()
}

fn drive(
    link: &mut Link,
    child: &Child,
    stdin: Option<&str>,
    timeout: Duration,
) -> Result<(i64, String), String> {
    if let Some(data) = stdin {
        link.write(&child.id, data)?;
        link.close_stdin(&child.id)?;
    }
    let waited = link.wait(&child.id, millis(timeout))?;
    if waited.get("exited").and_then(Value::as_bool) != Some(true) {
        return Err(format!("did not exit within {} s", timeout.as_secs()));
    }
    let code = waited.get("code").and_then(Value::as_i64).unwrap_or(-1);
    let out = link.read(&child.id, "eof", DRAIN_MS)?;
    let stdout = out
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Ok((code, stdout))
}

pub fn run(
    link: &mut Link,
    program: &Path,
    args: &[String],
    stdin: Option<&str>,
    timeout: Duration,
    label: &str,
) -> Result<Ran, String> {
    let began = Instant::now();
    let child = link.start(&program.to_string_lossy(), args, stdin.is_some(), label)?;
    let outcome = drive(link, &child, stdin, timeout);
    if outcome.is_err() {
        if let Err(why) = link.kill(&child.id) {
            eprintln!("qa steps: could not stop {label}: {why}");
        }
    }
    let (exit, stdout) =
        outcome.map_err(|why| format!("{} {}: {why}", program.display(), args.join(" ")))?;
    let stderr = std::fs::read(&child.stderr_log)
        .map(tail)
        .unwrap_or_default();
    Ok(Ran {
        exit,
        stdout,
        stderr,
        elapsed_ms: millis(began.elapsed()),
    })
}

pub fn run_ok(
    link: &mut Link,
    program: &Path,
    args: &[&str],
    timeout: Duration,
    label: &str,
) -> Result<Ran, String> {
    let owned: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let ran = run(link, program, &owned, None, timeout, label)?;
    if ran.exit == 0 {
        Ok(ran)
    } else {
        Err(format!(
            "{} exited {}: {}",
            program.display(),
            ran.exit,
            ran.stderr.trim()
        ))
    }
}
