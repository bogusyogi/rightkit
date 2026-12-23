//! A companion program run hidden as a child that only draws one window and answers reads of it,
//! for an owner session with no live window to inspect. The host names the program, finds the
//! window and verifies the process; a panel owned by another process is never substituted.
//!
//! The child reads the greeting on stdin, then one operation byte per read. Each reply on stdout is
//! `[operation u8][window u32 BE][length u32 BE][data]`, the first one `W` with no data.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{ChildStdin, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use rightkit_child_process::{OwnedChild, OwnedCommand};

const ENVIRONMENT: [&str; 11] = [
    "HOME",
    "USER",
    "TMPDIR",
    "LANG",
    "SystemRoot",
    "USERPROFILE",
    "LOCALAPPDATA",
    "APPDATA",
    "ProgramData",
    "TEMP",
    "TMP",
];

const MAX_REPLY_BYTES: u32 = 8 * 1024 * 1024;

#[derive(Clone, Copy)]
pub struct ViewOptions {
    /// The argument that starts the program as a view.
    pub argument: &'static str,
    /// The line it expects on stdin first.
    pub greeting: &'static [u8],
    /// The reader thread's name.
    pub thread: &'static str,
}

struct Panel {
    child: OwnedChild,
    input: ChildStdin,
    view: View,
}

/// At most one view child; keep it in a `static`.
pub struct OwnedView {
    options: ViewOptions,
    panel: Mutex<Option<Panel>>,
}

impl OwnedView {
    pub const fn new(options: ViewOptions) -> Self {
        Self {
            options,
            panel: Mutex::new(None),
        }
    }

    pub fn shutdown(&self) {
        let panel = self
            .panel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(panel);
    }

    /// The child's process and window, starting it when there is none. `locate` answers the
    /// window's handle once `number`, the id the child reported, is on screen as its own;
    /// `verify` is asked last whether the process is still the program.
    pub fn find(
        &self,
        program: &Path,
        mut locate: impl FnMut(u32, u32) -> Option<isize>,
        verify: impl FnOnce(u32) -> bool,
    ) -> Option<(u32, isize)> {
        let mut current = self.panel.lock().ok()?;
        let needs_panel = match current.as_mut() {
            Some(panel) => panel.child.try_wait().ok()?.is_some(),
            None => true,
        };
        if needs_panel {
            *current = Some(start(&self.options, program)?);
        }
        let panel = current.as_mut()?;
        let number = panel.view.window;
        let child = &mut panel.child;
        let pid = child.id();
        let window = rightkit_wait::named("the owned offscreen view to render").poll_until(
            Instant::now() + Duration::from_secs(12),
            Duration::from_millis(125),
            || match child.try_wait() {
                Ok(None) => locate(pid, number).map(Some),
                _ => Some(None),
            },
        )??;
        if !verify(pid) {
            return None;
        }
        child.try_wait().ok()?.is_none().then_some((pid, window))
    }

    /// The reply to one `operation` for the window `find` returned. A failed read drops the child.
    pub fn read(&self, pid: u32, window: u32, operation: u8) -> Option<Vec<u8>> {
        let mut current = self.panel.lock().ok()?;
        let panel = current.as_mut()?;
        if panel.child.id() != pid
            || panel.view.window != window
            || panel.child.try_wait().ok()?.is_some()
        {
            return None;
        }
        let result = panel
            .input
            .write_all(&[operation])
            .ok()
            .and_then(|()| panel.view.replies.recv_timeout(Duration::from_secs(5)).ok())
            .filter(|reply| {
                reply.window == window && reply.operation == operation && !reply.data.is_empty()
            });
        if result.is_none() {
            *current = None;
        }
        result.map(|reply| reply.data)
    }
}

fn start(options: &ViewOptions, program: &Path) -> Option<Panel> {
    let mut command = OwnedCommand::new(program);
    command.kill_on_parent_exit(true);
    let process = command.command_mut();
    process
        .arg(options.argument)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for name in ENVIRONMENT {
        if let Some(value) = rightkit_env::var_os(name) {
            process.env(name, value);
        }
    }
    command.inherit_handles_only([]);
    #[cfg(windows)]
    {
        use rightkit_child_process::{WindowsSpawnConfig, WindowsStdio};
        command
            .windows_hide()
            .windows_spawn_config(WindowsSpawnConfig {
                stdin: WindowsStdio::Piped,
                stdout: WindowsStdio::Piped,
                stderr: WindowsStdio::Null,
                inherit_environment: false,
                raw_arguments: Vec::new(),
            });
    }
    let mut child = command.spawn().ok()?;
    let mut input = child.take_stdin()?;
    input.write_all(options.greeting).ok()?;
    Some(Panel {
        view: View::connect(options.thread, &mut child)?,
        child,
        input,
    })
}

struct ViewReply {
    operation: u8,
    window: u32,
    data: Vec<u8>,
}

impl ViewReply {
    fn read(pipe: &mut impl Read) -> Option<Self> {
        let mut header = [0; 9];
        pipe.read_exact(&mut header).ok()?;
        let window = u32::from_be_bytes(header[1..5].try_into().ok()?);
        let len = u32::from_be_bytes(header[5..9].try_into().ok()?);
        if window == 0 || len > MAX_REPLY_BYTES {
            return None;
        }
        let mut data = vec![0; len as usize];
        pipe.read_exact(&mut data).ok()?;
        Some(Self {
            operation: header[0],
            window,
            data,
        })
    }
}

struct View {
    replies: std::sync::mpsc::Receiver<ViewReply>,
    window: u32,
}

impl View {
    fn connect(thread: &str, child: &mut OwnedChild) -> Option<Self> {
        let mut pipe = child.take_stdout()?;
        let (tx, replies) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name(thread.into())
            .spawn(move || {
                while let Some(reply) = ViewReply::read(&mut pipe) {
                    if tx.send(reply).is_err() {
                        return;
                    }
                }
            })
            .ok()?;
        let hello = replies.recv_timeout(Duration::from_secs(12)).ok()?;
        (hello.operation == b'W' && hello.data.is_empty()).then_some(Self {
            replies,
            window: hello.window,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_needs_a_window_and_a_bounded_length() {
        let frame = |window: u32, len: u32, data: &[u8]| {
            let mut bytes = vec![b'P'];
            bytes.extend(window.to_be_bytes());
            bytes.extend(len.to_be_bytes());
            bytes.extend(data);
            bytes
        };
        let reply = ViewReply::read(&mut frame(7, 2, b"ok").as_slice()).expect("a reply");
        assert_eq!(
            (reply.operation, reply.window, reply.data),
            (b'P', 7, b"ok".to_vec())
        );
        assert!(ViewReply::read(&mut frame(0, 0, b"").as_slice()).is_none());
        assert!(ViewReply::read(&mut frame(7, MAX_REPLY_BYTES + 1, b"").as_slice()).is_none());
    }
}
