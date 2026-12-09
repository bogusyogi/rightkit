//! The display and session bus a Linux owner-door run starts the app on.
//!
//! The caller's own when `DISPLAY` and `DBUS_SESSION_BUS_ADDRESS` are both set, otherwise a private
//! `Xvfb`, `dbus-daemon` and unlocked Secret Service (`gnome-keyring-daemon`) that this runner
//! process starts once and stops when it exits. Each helper leads its own process group, so
//! whatever it starts goes with it. Host packages: `xvfb`, `dbus` (with `dbus-x11` for the session
//! daemon) and `gnome-keyring`.
//!
//! The Secret Service keeps its keyring in the account's data folder
//! (`$XDG_DATA_HOME/rightkit-qa/keyring`, else `~/.local/share/rightkit-qa/keyring`), so a secret an
//! app saved in one run is there in the next, beside the data the app keeps under the account. Its
//! unlock password is random, made on first use and kept in a `0600` file in that folder; it goes
//! to the daemon on stdin and is never printed. The private session also gets its own
//! `XDG_RUNTIME_DIR`, which the Secret Service and the credential store need.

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
    runtime_dir: Option<String>,
    private: bool,
}

struct Private {
    display: String,
    bus_address: String,
    runtime_dir: String,
}

static RUNTIME_DIR: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

static SESSION: OnceLock<std::result::Result<Session, String>> = OnceLock::new();
static HELPERS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

extern "C" fn stop_helpers_at_exit() {
    if let Ok(mut pids) = HELPERS.lock() {
        for pid in pids.drain(..).rev() {
            kill_group(pid);
        }
    }
    if let Ok(mut dir) = RUNTIME_DIR.lock() {
        if let Some(dir) = dir.take() {
            let _ = std::fs::remove_dir_all(dir);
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

fn start_helper(
    program: &str,
    args: &[&str],
    env: &[(&str, &str)],
    stdin: Option<&[u8]>,
    what: &str,
) -> Result<Child> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    for (key, value) in env {
        command.env(key, value);
    }
    let mut child = command.spawn().map_err(|e| {
        Error(format!(
            "cannot start {what} ({program}: {e}); a Linux run needs the packages xvfb, dbus-x11 and gnome-keyring, or DISPLAY and DBUS_SESSION_BUS_ADDRESS set"
        ))
    })?;
    if let Ok(mut pids) = HELPERS.lock() {
        pids.push(child.id());
    }
    if let (Some(bytes), Some(mut input)) = (stdin, child.stdin.take()) {
        use std::io::Write;
        input
            .write_all(bytes)
            .map_err(|e| Error(format!("cannot hand {what} its input: {e}")))?;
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
                runtime_dir: None,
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
        let opened = opened?;
        Ok(Session {
            display: opened.display,
            bus_address: opened.bus_address,
            runtime_dir: Some(opened.runtime_dir),
            private: true,
        })
    }

    fn start_private() -> Result<Private> {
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
            None,
            "the virtual display",
        )?;
        let display = format!(":{}", first_line(&mut xvfb, "Xvfb")?);
        let mut bus = start_helper(
            "dbus-daemon",
            &["--session", "--nofork", "--print-address=1"],
            &[("DISPLAY", &display)],
            None,
            "the session bus",
        )?;
        let bus_address = first_line(&mut bus, "dbus-daemon")?;
        let runtime_dir = private_runtime_dir()?;
        start_secret_service(&bus_address, &runtime_dir)?;
        Ok(Private {
            display,
            bus_address,
            runtime_dir: runtime_dir.display().to_string(),
        })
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
        if let Some(dir) = &self.runtime_dir {
            command.env("XDG_RUNTIME_DIR", dir);
        }
        for name in REMOVED_ENV {
            command.env_remove(name);
        }
    }
}

/// A `0700` runtime folder for this run's private session, removed when the runner exits.
fn private_runtime_dir() -> Result<std::path::PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = std::env::temp_dir().join(format!("rightkit-qa-runtime-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| Error(format!("cannot create {}: {e}", dir.display())))?;
    if let Ok(mut slot) = RUNTIME_DIR.lock() {
        *slot = Some(dir.clone());
    }
    Ok(dir)
}

/// The account's keyring folder for owner-door runs.
fn keyring_home() -> Result<std::path::PathBuf> {
    let data = std::env::var("XDG_DATA_HOME")
        .ok()
        .filter(|v| v.starts_with('/'))
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .filter(|v| v.starts_with('/'))
                .map(|h| std::path::Path::new(&h).join(".local/share"))
        })
        .ok_or_else(|| {
            Error(
                "a Linux run needs HOME or XDG_DATA_HOME set to an absolute path for its keyring"
                    .into(),
            )
        })?;
    Ok(data.join("rightkit-qa").join("keyring"))
}

/// The keyring's unlock password: read from its `0600` file, made at random on first use.
fn keyring_password(home: &std::path::Path) -> Result<Vec<u8>> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(home)
        .map_err(|e| Error(format!("cannot create {}: {e}", home.display())))?;
    let path = home.join("unlock");
    match std::fs::read(&path) {
        Ok(bytes) if !bytes.is_empty() => return Ok(bytes),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return err(format!(
                "cannot read the keyring password file {}: {e}",
                path.display()
            ))
        }
    }
    let mut raw = [0u8; 24];
    getrandom::fill(&mut raw)
        .map_err(|e| Error(format!("no randomness for the keyring password: {e}")))?;
    let password: Vec<u8> = raw
        .iter()
        .flat_map(|b| format!("{b:02x}").into_bytes())
        .collect();
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| {
            Error(format!(
                "cannot create the keyring password file {}: {e}",
                path.display()
            ))
        })?;
    file.write_all(&password).map_err(|e| {
        Error(format!(
            "cannot write the keyring password file {}: {e}",
            path.display()
        ))
    })?;
    Ok(password)
}

/// Starts an unlocked Secret Service on the private bus and waits until it owns its name.
fn start_secret_service(bus_address: &str, runtime_dir: &std::path::Path) -> Result<()> {
    let home = keyring_home()?;
    let password = keyring_password(&home)?;
    let home_text = home.display().to_string();
    let runtime_text = runtime_dir.display().to_string();
    let mut child = start_helper(
        "gnome-keyring-daemon",
        &["--foreground", "--unlock", "--components=secrets"],
        &[
            ("DBUS_SESSION_BUS_ADDRESS", bus_address),
            ("XDG_RUNTIME_DIR", &runtime_text),
            ("XDG_DATA_HOME", &home_text),
        ],
        Some(&password),
        "the Secret Service",
    )?;
    let deadline = Instant::now() + HELPER_START;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return err(format!(
                "the Secret Service (gnome-keyring-daemon) exited at start: {status}"
            ));
        }
        if name_has_owner(bus_address, "org.freedesktop.secrets") {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return err(format!(
                "the Secret Service did not start within {}s",
                HELPER_START.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn name_has_owner(bus_address: &str, name: &str) -> bool {
    Command::new("dbus-send")
        .args([
            "--session",
            "--print-reply",
            "--dest=org.freedesktop.DBus",
            "/",
            "org.freedesktop.DBus.NameHasOwner",
        ])
        .arg(format!("string:{name}"))
        .env("DBUS_SESSION_BUS_ADDRESS", bus_address)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).contains("boolean true"))
        .unwrap_or(false)
}
