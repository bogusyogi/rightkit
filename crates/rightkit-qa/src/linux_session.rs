//! The display and session bus a Linux owner-door run starts the app on.
//!
//! The caller's own when `DISPLAY` and `DBUS_SESSION_BUS_ADDRESS` are both set, otherwise a private
//! `Xvfb` and `dbus-daemon` that this runner process starts once and stops when it exits. Each
//! helper leads its own process group, so whatever it starts goes with it. Host packages: `xvfb`
//! and `dbus` (with `dbus-x11` for the session daemon).

use crate::util::{err, Error, Result};
use std::io::BufRead;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const HELPER_START: Duration = Duration::from_secs(20);
const SCREEN: &str = "1600x1000x24";

/// Variables a launch removes: each one opens a second way into the page or a second display.
pub const REMOVED_ENV: &[&str] = &[
    "TAURI_AUTOMATION",
    "TAURI_WEBVIEW_AUTOMATION",
    "WEBKIT_INSPECTOR_SERVER",
    "WAYLAND_DISPLAY",
];

pub struct Session {
    display: String,
    bus_address: String,
    private: bool,
}

static SESSION: OnceLock<std::result::Result<Session, String>> = OnceLock::new();
static HELPERS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

extern "C" fn stop_helpers_at_exit() {
    if let Ok(mut pids) = HELPERS.lock() {
        for pid in pids.drain(..).rev() {
            kill_group(pid);
        }
    }
}

/// Kills every process in the group `leader` leads.
pub fn kill_group(leader: u32) {
    if leader <= 1 {
        return;
    }
    // SAFETY: a negative pid names a process group; SIGKILL to it has no memory effects here.
    unsafe {
        libc::kill(-(leader as libc::pid_t), libc::SIGKILL);
    }
}

fn start_helper(program: &str, args: &[&str], env: &[(&str, &str)], what: &str) -> Result<Child> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    for (key, value) in env {
        command.env(key, value);
    }
    let child = command.spawn().map_err(|e| {
        Error(format!(
            "cannot start {what} ({program}: {e}); a Linux run needs the packages xvfb and dbus-x11, or DISPLAY and DBUS_SESSION_BUS_ADDRESS set"
        ))
    })?;
    if let Ok(mut pids) = HELPERS.lock() {
        pids.push(child.id());
    }
    Ok(child)
}

fn first_line(child: &mut Child, what: &str) -> Result<String> {
    let out = child
        .stdout
        .take()
        .ok_or_else(|| Error(format!("{what} has no output")))?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::BufReader::new(out).read_line(&mut line);
        let _ = tx.send(line);
    });
    let deadline = Instant::now() + HELPER_START;
    let line = rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| {
            Error(format!(
                "{what} did not start within {}s",
                HELPER_START.as_secs()
            ))
        })?;
    let line = line.trim().to_string();
    if line.is_empty() {
        return err(format!("{what} exited before it started"));
    }
    Ok(line)
}

impl Session {
    /// The run's session: opened on first use and kept for every launch and relaunch in this process.
    pub fn get() -> Result<&'static Session> {
        SESSION
            .get_or_init(|| Session::open().map_err(|e| e.0))
            .as_ref()
            .map_err(|e| Error(e.clone()))
    }

    fn open() -> Result<Session> {
        let ambient = |key: &str| std::env::var(key).ok().filter(|v| !v.trim().is_empty());
        if let (Some(display), Some(bus_address)) =
            (ambient("DISPLAY"), ambient("DBUS_SESSION_BUS_ADDRESS"))
        {
            return Ok(Session {
                display,
                bus_address,
                private: false,
            });
        }
        // SAFETY: registers a plain extern "C" function with no captured state.
        unsafe {
            libc::atexit(stop_helpers_at_exit);
        }
        let opened = Session::start_private();
        if opened.is_err() {
            stop_helpers_at_exit();
        }
        let (display, bus_address) = opened?;
        Ok(Session {
            display,
            bus_address,
            private: true,
        })
    }

    fn start_private() -> Result<(String, String)> {
        let mut xvfb = start_helper(
            "Xvfb",
            &[
                "-displayfd",
                "1",
                "-screen",
                "0",
                SCREEN,
                "-nolisten",
                "tcp",
            ],
            &[],
            "the virtual display",
        )?;
        let display = format!(":{}", first_line(&mut xvfb, "Xvfb")?);
        let mut bus = start_helper(
            "dbus-daemon",
            &["--session", "--nofork", "--print-address=1"],
            &[("DISPLAY", &display)],
            "the session bus",
        )?;
        let bus_address = first_line(&mut bus, "dbus-daemon")?;
        Ok((display, bus_address))
    }

    pub fn display(&self) -> &str {
        &self.display
    }

    pub fn bus_address(&self) -> &str {
        &self.bus_address
    }

    /// Whether this run started its own display and bus.
    pub fn is_private(&self) -> bool {
        self.private
    }

    /// Points a command at this session on X11.
    pub fn apply(&self, command: &mut Command) {
        command
            .env("DISPLAY", &self.display)
            .env("DBUS_SESSION_BUS_ADDRESS", &self.bus_address)
            .env("GDK_BACKEND", "x11");
        for name in REMOVED_ENV {
            command.env_remove(name);
        }
    }
}
