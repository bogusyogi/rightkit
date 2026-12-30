//! Tier 1: one command, pinned when the owner approved it, run with the credential in one environment variable.
//! The agent gets the exit code and the output with the credential removed, never the environment.
//!
//! "Pinned" covers the program's path and bytes, every argument, the bytes of every argument that names a file, the
//! working directory and the variable's name. A file the program reads without naming it on the command line is not
//! covered: the owner approves the command knowing that.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::shape::scrub;

const MAX_OUTPUT: u64 = 256 * 1024;
const MAX_FILE: u64 = 256 * 1024 * 1024;

/// A command as the agent asked for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pinned {
    /// Absolute path.
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Absolute path.
    pub cwd: PathBuf,
    /// The variable the credential is put in.
    pub variable: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// `None` when a signal ended it or it ran out of time.
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub timed_out: bool,
}

fn variable_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !matches!(name, "PATH" | "HOME" | "IFS" | "SHELL")
        && !name.starts_with("LD_")
        && !name.starts_with("DYLD_")
}

fn hash_file(path: &Path, into: &mut Sha256) -> io::Result<()> {
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() > MAX_FILE {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut inner = Sha256::new();
    let mut reader = file.take(MAX_FILE);
    let mut block = [0u8; 16 * 1024];
    loop {
        let n = reader.read(&mut block)?;
        if n == 0 {
            break;
        }
        inner.update(&block[..n]);
    }
    into.update(inner.finalize());
    Ok(())
}

impl Pinned {
    /// The command's hash, from the files as they are now. An error means it cannot be pinned.
    pub fn hash(&self) -> io::Result<String> {
        if !self.program.is_absolute() || !self.cwd.is_dir() || !variable_ok(&self.variable) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if self.args.len() > 64 || self.args.iter().any(|a| a.len() > 4096 || a.contains('\0')) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut hasher = Sha256::new();
        let mut part = |bytes: &[u8]| {
            hasher.update((bytes.len() as u64).to_be_bytes());
            hasher.update(bytes);
        };
        part(self.program.as_os_str().as_encoded_bytes());
        part(self.cwd.as_os_str().as_encoded_bytes());
        part(self.variable.as_bytes());
        for arg in &self.args {
            part(arg.as_bytes());
        }
        hash_file(&self.program, &mut hasher)?;
        for arg in &self.args {
            // `--file=path` names a file too.
            let named = arg.split_once('=').map_or(arg.as_str(), |(_, v)| v);
            let path = self.cwd.join(named);
            if !named.is_empty() && path.is_file() {
                hash_file(&path, &mut hasher)?;
            }
        }
        let digest = hasher.finalize();
        let bytes: &[u8] = digest.as_ref();
        Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }

    /// Run it, if it still hashes to `approved`. The environment is emptied but for a fixed `PATH` and the
    /// credential; standard input is closed.
    /// `stopped` is asked while it runs: once it answers true the program is killed.
    pub fn run(
        &self,
        approved: &str,
        secret: &str,
        timeout: Duration,
        stopped: &dyn Fn() -> bool,
    ) -> io::Result<Output> {
        if self.hash()? != approved {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the command or a file it names has changed",
            ));
        }
        if secret.len() < crate::plan::MIN_SECRET_LEN || secret.contains('\0') {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .current_dir(&self.cwd)
            .env_clear()
            .env(
                "PATH",
                if cfg!(windows) {
                    r"C:\Windows\System32;C:\Windows"
                } else {
                    "/usr/local/bin:/usr/bin:/bin"
                },
            )
            .env(&self.variable, secret)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let stdout = drain(child.stdout.take());
        let stderr = drain(child.stderr.take());
        let started = Instant::now();
        let mut timed_out = false;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            if started.elapsed() >= timeout || stopped() {
                timed_out = true;
                // It may have ended between the two calls.
                let _ended = child.kill();
                let _reaped = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        // A program the child left behind may hold the pipes: wait only briefly for what is already there.
        let wait = Duration::from_secs(2);
        let (out, out_cut) = stdout.recv_timeout(wait).unwrap_or((Vec::new(), true));
        let (err, err_cut) = stderr.recv_timeout(wait).unwrap_or((Vec::new(), true));
        let clean = |bytes: Vec<u8>, cut: bool| {
            let mut text = scrub(&String::from_utf8_lossy(&bytes), secret);
            if cut {
                // A cut can leave the front of the credential at the end.
                let keep = text.len().saturating_sub(secret.len() * 4);
                let keep = (0..=keep)
                    .rev()
                    .find(|n| text.is_char_boundary(*n))
                    .unwrap_or(0);
                text.truncate(keep);
            }
            text
        };
        Ok(Output {
            exit_code: status.and_then(|s| s.code()),
            stdout: clean(out, out_cut),
            stderr: clean(err, err_cut),
            truncated: out_cut || err_cut,
            timed_out,
        })
    }
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<(Vec<u8>, bool)> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut cut = false;
        if let Some(mut pipe) = pipe {
            let mut block = [0u8; 8 * 1024];
            while let Ok(n) = pipe.read(&mut block) {
                if n == 0 {
                    break;
                }
                let room = (MAX_OUTPUT as usize).saturating_sub(out.len());
                cut |= n > room;
                out.extend_from_slice(&block[..n.min(room)]);
            }
        }
        // Nobody is left to tell when the caller stopped waiting.
        let _sent = send.send((out, cut));
    });
    receive
}
