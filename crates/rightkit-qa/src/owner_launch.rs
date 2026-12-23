use crate::config::QaConfig;
use crate::control::token;
use crate::focus_watch::{FocusReport, FocusWatch};
use crate::installed::{installed_root_of, installed_roots_with, Os};
use crate::owner::{app_name_ok, Locator, OwnerApp, WaitSpec};
use crate::process::{is_alive, kill_tree, Tracker};
use crate::util::{canonical_plain, err, sleep_ms, tail, Error, Result};
use rightkit_child_process::OwnedChild;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const ENV_HIDDEN: &str = "RIGHTKIT_QA_HIDDEN";
pub const ENV_MUTE: &str = "RIGHTKIT_QA_MUTE";
pub const ENV_WINDOW_LABEL: &str = "RIGHTKIT_QA_WINDOW_LABEL";

#[cfg(windows)]
const REMOVED_SWITCHES: &[&str] = &[
    "RIGHTKIT_SUITE_ROOT",
    "RIGHTKIT_CONTROL_SERVICE",
    "RIGHTKIT_QA_FOCUS",
    "RIGHTKIT_QA_BACKGROUND",
    "RIGHTKIT_QA_NATIVE",
];

const TOKEN_FILE_NAME: &str = "owner-control.token";
const HELD_DIR: &str = "held";

/// Names the launch sets or removes itself; a caller's environment may not carry them.
const RESERVED_ENV: &[&str] = &[
    token::ENV_AUTH_FILE,
    crate::pass_mint::OWNER_KEY_ENV,
    ENV_HIDDEN,
    ENV_MUTE,
    ENV_WINDOW_LABEL,
    "RIGHTKIT_SUITE_ROOT",
    "RIGHTKIT_CONTROL_SERVICE",
    "RIGHTKIT_QA_FOCUS",
    "RIGHTKIT_QA_BACKGROUND",
    "RIGHTKIT_QA_NATIVE",
];

#[derive(Debug, Clone)]
pub struct OwnerLaunch {
    pub app: String,
    pub binary: PathBuf,
    pub product_dirs: Vec<String>,
    pub run_dir: PathBuf,
    pub hidden: bool,
    pub mute: bool,
    pub focus: bool,
    pub window_label: Option<String>,
    pub helper_processes: Vec<String>,
    pub startup_timeout: Duration,
    pub ready: Locator,
    /// Environment the app is started with besides the run's own variables: the config's
    /// `[ui] env`, the scenario's `inputs`, the step's `env`. A key the runner or the control
    /// service owns, or one that names a credential, is refused at launch.
    pub env: Vec<(String, String)>,
    /// The app's own non-secret keys a macOS launch may carry besides `RIGHTKIT_*`
    /// (`[ui] env_keys`).
    pub env_keys: Vec<String>,
    /// The token file the run is bound to when something else made it (the scenario world's
    /// `control.token`). The file is read, never written or removed. `None`: the launch mints a
    /// token into `run_dir` and removes it when the run ends.
    pub token_file: Option<PathBuf>,
    pub fresh_start: bool,
}

impl OwnerLaunch {
    pub fn new(app: &str, binary: PathBuf, run_dir: PathBuf) -> OwnerLaunch {
        OwnerLaunch {
            app: app.to_string(),
            binary,
            product_dirs: Vec::new(),
            run_dir,
            hidden: true,
            mute: true,
            focus: false,
            window_label: None,
            helper_processes: Vec::new(),
            startup_timeout: Duration::from_secs(60),
            ready: Locator::css("body *"),
            env: Vec::new(),
            env_keys: Vec::new(),
            token_file: None,
            fresh_start: false,
        }
    }

    pub fn from_config(cfg: &QaConfig, run_dir: PathBuf) -> Result<OwnerLaunch> {
        let binary = installed_binary(cfg)?;
        let mut spec = OwnerLaunch::new(&cfg.app, binary, run_dir);
        spec.product_dirs = cfg.installed_product_dirs();
        if !cfg.ui.window_label.trim().is_empty() {
            spec.window_label = Some(cfg.ui.window_label.trim().to_string());
        }
        if let Some(seconds) = cfg.ui.startup_timeout_s {
            spec.startup_timeout = Duration::from_secs(seconds);
        }
        Ok(spec)
    }

    pub fn hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    pub fn mute(mut self, mute: bool) -> Self {
        self.mute = mute;
        self
    }

    pub fn focus(mut self, focus: bool) -> Self {
        self.focus = focus;
        self
    }

    pub fn helpers<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.helper_processes = names.into_iter().map(Into::into).collect();
        self
    }

    pub fn ready(mut self, locator: Locator) -> Self {
        self.ready = locator;
        self
    }

    pub fn env(mut self, env: Vec<(String, String)>, declared_keys: Vec<String>) -> Self {
        self.env = env;
        self.env_keys = declared_keys;
        self
    }

    pub fn token_file(mut self, path: PathBuf) -> Self {
        self.token_file = Some(path);
        self
    }

    pub fn fresh_start(mut self, fresh: bool) -> Self {
        self.fresh_start = fresh;
        self
    }

    /// The private home a Linux run gives the app (`HOME` and the XDG base directories). It is
    /// beside the run directory, in the QA home's scratch folder, so every launch and relaunch of
    /// one QA home (one test process) finds the profile the last launch left, as the real
    /// profile is kept on Windows and macOS. A fresh start empties it; a new QA home starts
    /// empty.
    pub fn linux_home(&self) -> PathBuf {
        match self.run_dir.parent() {
            Some(parent) => parent.join("rkqa-linux-home"),
            None => self.run_dir.join("home"),
        }
    }

    fn process_names(&self) -> Vec<String> {
        let mut names = self.helper_processes.clone();
        if let Some(own) = self.binary.file_name().and_then(|n| n.to_str()) {
            names.push(own.to_string());
        }
        names
    }
}

#[cfg(windows)]
fn local_app_data() -> Result<PathBuf> {
    match std::env::var("LOCALAPPDATA") {
        Ok(v) if Path::new(&v).is_absolute() => Ok(PathBuf::from(v)),
        _ => err("LOCALAPPDATA is not an absolute path; the installed app cannot be located"),
    }
}

/// The app binary of a Linux run: `RIGHTKIT_QA_APP_BINARY`, then the app's own variable
/// (`[ui] binary_env`), then an absolute `[ui] binaries.linux`. Linux has no installed-apps
/// location to search, so the run names the built package output itself.
fn linux_binary(cfg: &QaConfig) -> Result<PathBuf> {
    let from_env = |key: &str| std::env::var(key).ok().filter(|v| !v.trim().is_empty());
    let named = from_env(crate::binary::APP_BINARY_ENV)
        .or_else(|| cfg.ui.binary_env.as_deref().and_then(from_env))
        .map(PathBuf::from);
    let configured = match named {
        Some(path) => Some(path),
        None => cfg.ui_binary()?.filter(|path| path.is_absolute()),
    };
    let binary = configured.ok_or_else(|| {
        Error(format!(
            "no app binary for Linux: set {} to the built app, or give [ui] binaries.linux an absolute path",
            crate::binary::APP_BINARY_ENV
        ))
    })?;
    if !binary.is_file() {
        return err(format!("the app binary {} is not a file", binary.display()));
    }
    Ok(binary)
}

/// The tester build's executable, named by the test operator (`named` is the value of the app's `env_key`). Refused
/// when it is unset or is the installed app: the installed app ignores a disposable data folder and would open the
/// owner's real data. The opposite of [`require_installed`].
pub fn tester_binary(cfg: &QaConfig, env_key: &str, named: Option<OsString>) -> Result<PathBuf> {
    let Some(named) = named else {
        return err(format!(
            "BLOCKED: set {env_key} to the tester build's executable; \
             the installed app ignores the disposable folder, so it is never driven here"
        ));
    };
    let binary = PathBuf::from(named);
    let installed =
        installed_binary(cfg).map_err(|e| Error(format!("resolve the installed app: {e}")))?;
    refuse_installed(&binary, &installed)?;
    Ok(binary)
}

/// Refuses `binary` when it resolves to `installed`. A path that cannot be resolved is refused too.
pub fn refuse_installed(binary: &Path, installed: &Path) -> Result<()> {
    let resolve = |path: &Path| {
        canonical_plain(path).map_err(|e| Error(format!("resolve {}: {e}", path.display())))
    };
    if resolve(binary)? == resolve(installed)? {
        return err(
            "BLOCKED: the named binary is the installed app; the disposable folder would be ignored",
        );
    }
    Ok(())
}

pub fn installed_binary(cfg: &QaConfig) -> Result<PathBuf> {
    if cfg!(target_os = "linux") {
        return linux_binary(cfg);
    }
    let configured = cfg.ui_binary()?.ok_or_else(|| {
        Error("the QA config names no [ui] binaries entry for this platform".into())
    })?;
    let exe = configured
        .file_name()
        .ok_or_else(|| {
            Error(format!(
                "[ui] binaries {} has no file name",
                configured.display()
            ))
        })?
        .to_owned();
    find_installed(&exe, &cfg.installed_product_dirs())
}

#[cfg(windows)]
fn find_installed(exe: &std::ffi::OsStr, dirs: &[String]) -> Result<PathBuf> {
    let base = local_app_data()?;
    if dirs.is_empty() {
        return err("the QA config names no installed product folder ([ui] installed_dirs or a productName)");
    }
    let found = dirs
        .iter()
        .map(|dir| base.join(dir).join(exe))
        .find(|p| p.is_file());
    found.ok_or_else(|| {
        Error(format!(
            "no installed copy of {} under {}: install the package output first",
            exe.to_string_lossy(),
            dirs.iter()
                .map(|d| base.join(d).display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })
}

#[cfg(target_os = "macos")]
fn find_installed(exe: &std::ffi::OsStr, dirs: &[String]) -> Result<PathBuf> {
    if dirs.is_empty() {
        return err(
            "the QA config names no installed product name ([ui] installed_dirs or a productName)",
        );
    }
    let applications = Path::new("/Applications");
    for dir in dirs {
        if !crate::installed::product_dir_name_ok(dir) {
            return err(format!(
                "installed product name {dir:?} is not one folder name"
            ));
        }
        let bundle = applications.join(format!("{}.app", dir.trim()));
        if !bundle.is_dir() {
            continue;
        }
        let resolved = crate::control::resolve_bundle_executable(&bundle).map(PathBuf::from);
        let fallback = bundle.join("Contents").join("MacOS").join(exe);
        if let Some(found) = resolved.or_else(|| Some(fallback).filter(|p| p.is_file())) {
            return Ok(found);
        }
    }
    err(format!(
        "no installed copy of {} under {}: install the package output first",
        exe.to_string_lossy(),
        dirs.iter()
            .map(|d| applications
                .join(format!("{}.app", d.trim()))
                .display()
                .to_string())
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn find_installed(_exe: &std::ffi::OsStr, _dirs: &[String]) -> Result<PathBuf> {
    err("the owner door has an installed-app launch on Windows and macOS only")
}

pub fn require_installed(binary: &Path, product_dirs: &[String]) -> Result<()> {
    let os = Os::current();
    let home = std::env::var("HOME")
        .ok()
        .or_else(|| std::env::var("USERPROFILE").ok())
        .unwrap_or_default();
    let roots = installed_roots_with(os, &|k| std::env::var(k).ok(), &home, product_dirs);
    let resolved = canonical_plain(binary)
        .map_err(|e| Error(format!("cannot resolve {}: {e}", binary.display())))?;
    match installed_root_of(os, &resolved.display().to_string(), &roots) {
        Some(_) => Ok(()),
        None => err(format!(
            "{} is not under an installed-apps location; the owner door is driven on the installed package output, never a build output",
            resolved.display()
        )),
    }
}

#[cfg(target_os = "linux")]
fn require_pass(app: &str) -> Result<()> {
    crate::pass_mint::ensure_linux_pass(app)
}

#[cfg(not(target_os = "linux"))]
fn require_pass(_app: &str) -> Result<()> {
    require_pass_files()
}

#[cfg(not(target_os = "linux"))]
fn require_pass_files() -> Result<()> {
    let dir = rightkit_control::pass::pass_path()
        .ok_or_else(|| Error("this platform has no owner pass location".into()))?;
    for name in ["pass.json", "pass.sig"] {
        if !dir.join(name).is_file() {
            return err(format!(
                "no owner pass on this machine ({} is missing): run `right-ctl-pass mint --app <name> --days <n>`",
                dir.join(name).display()
            ));
        }
    }
    Ok(())
}

/// The folder that holds this machine's owner pass, for a journey that takes the pass away.
pub use rightkit_control::pass::pass_path;

/// The owner pass taken off this machine, for a journey that proves a launch without one is
/// refused. Dropping it writes the pass back.
pub struct PassHold {
    files: Vec<(PathBuf, Vec<u8>)>,
}

impl PassHold {
    /// Copies the pass into `backup`, then removes it.
    pub fn take(backup: &Path) -> std::result::Result<PassHold, String> {
        let dir = pass_path().ok_or("this platform has no owner pass location")?;
        PassHold::take_from(&dir, backup)
    }

    fn take_from(dir: &Path, backup: &Path) -> std::result::Result<PassHold, String> {
        let mut files = Vec::new();
        for name in ["pass.json", "pass.sig"] {
            let path = dir.join(name);
            let bytes = std::fs::read(&path).map_err(|e| {
                format!(
                    "this machine holds no owner pass at {}: {e}",
                    path.display()
                )
            })?;
            std::fs::write(backup.join(name), &bytes)
                .map_err(|e| format!("back up the owner pass: {e}"))?;
            files.push((path, bytes));
        }
        let hold = PassHold { files };
        for (path, _) in &hold.files {
            std::fs::remove_file(path).map_err(|e| format!("take the owner pass away: {e}"))?;
        }
        Ok(hold)
    }
}

impl Drop for PassHold {
    fn drop(&mut self) {
        for (path, bytes) in &self.files {
            if let Err(error) = std::fs::write(path, bytes) {
                eprintln!("owner pass restore {}: {error}", path.display());
            }
        }
    }
}

fn check_env(spec: &OwnerLaunch) -> Result<()> {
    for (key, value) in &spec.env {
        if RESERVED_ENV.contains(&key.as_str()) {
            return err(format!(
                "environment key {key} is set by the owner-door launch itself and cannot be passed"
            ));
        }
        crate::control::env_key_allowed(key, &spec.env_keys, cfg!(target_os = "macos"))?;
        if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
            return err(format!(
                "environment entry {key:?} cannot be passed to a process"
            ));
        }
    }
    Ok(())
}

/// The set-up profile of `app` on Linux: a home the owner prepared once (for example one that has
/// passed the app's first-run screens), kept in the account's data folder at
/// `rightkit-qa/profiles/<app>`. A launch that is not a fresh start and whose QA home has no app
/// home yet starts from a copy of it; a fresh start never uses it, so a first-run journey still
/// starts empty. Without the folder a launch starts from an empty home, as before.
pub fn linux_profile_dir(app: &str) -> Option<PathBuf> {
    let data = std::env::var("XDG_DATA_HOME")
        .ok()
        .filter(|v| v.starts_with('/'))
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .filter(|v| v.starts_with('/'))
                .map(|home| Path::new(&home).join(".local/share"))
        })?;
    Some(data.join("rightkit-qa").join("profiles").join(app))
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        return err(format!(
            "{} is a link; fresh_start will not move it",
            from.display()
        ));
    }
    if meta.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to)?;
        Ok(())
    }
}

fn remove_tree(path: &Path) -> Result<()> {
    if std::fs::symlink_metadata(path)?.is_dir() {
        std::fs::remove_dir_all(path)?;
    } else {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

fn move_aside(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    if let Err(e) = copy_tree(from, to) {
        let _ = remove_tree(to);
        return Err(e);
    }
    remove_tree(from)
}

fn clear_root(live: &Path, dest: &Path, exclude: &[String]) -> Result<()> {
    move_aside(live, dest)?;
    for rel in exclude {
        let kept = dest.join(rel);
        if std::fs::symlink_metadata(&kept).is_ok() {
            move_aside(&kept, &live.join(rel))?;
        }
    }
    Ok(())
}

fn hold_data_roots() -> Result<()> {
    let marker_path = crate::snapshot::armed_marker_path()
        .or_else(|| {
            std::env::var(crate::snapshot::MARKER_ENV)
                .ok()
                .map(PathBuf::from)
        })
        .ok_or_else(|| {
            Error("fresh_start needs an armed snapshot to hold the real data; none is armed".into())
        })?;
    let marker: serde_json::Value = serde_json::from_slice(&std::fs::read(&marker_path)?)?;
    if marker["state"].as_str() != Some("armed") {
        return err("fresh_start needs an armed snapshot; the restore marker is not armed");
    }
    let holding = marker["snapshotDir"]
        .as_str()
        .map(|dir| Path::new(dir).join(HELD_DIR))
        .ok_or_else(|| Error("the restore marker names no snapshot folder".into()))?;
    let roots = marker["roots"]
        .as_array()
        .filter(|roots| !roots.is_empty())
        .ok_or_else(|| {
            Error("fresh_start has no data roots to hold: the snapshot lists none".into())
        })?;
    for root in roots {
        let index = root["index"]
            .as_u64()
            .ok_or_else(|| Error("a snapshot root has no index".into()))?;
        let live = root["livePath"]
            .as_str()
            .map(PathBuf::from)
            .ok_or_else(|| Error("a snapshot root has no live path".into()))?;
        let exclude: Vec<String> = root["exclude"]
            .as_array()
            .map(|paths| {
                paths
                    .iter()
                    .filter_map(|p| p.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        if std::fs::symlink_metadata(&live).is_err() {
            continue;
        }
        let held = holding.join(index.to_string());
        if held.exists() {
            let discard = holding.join(format!("{index}-discard"));
            if discard.exists() {
                remove_tree(&discard)?;
            }
            clear_root(&live, &discard, &exclude)?;
            remove_tree(&discard)?;
        } else {
            clear_root(&live, &held, &exclude)?;
        }
    }
    Ok(())
}

fn refuse_running(spec: &OwnerLaunch) -> Result<()> {
    let running = crate::snapshot::running_processes(&spec.process_names())?;
    if running.is_empty() {
        return Ok(());
    }
    err(format!(
        "{} is already running ({}); quit it first. One run at a time per app. Nothing was started.",
        spec.app,
        running.join(", ")
    ))
}

#[derive(Debug, Clone)]
pub struct QuitReport {
    pub pid: u32,
    pub process_gone: bool,
    pub endpoint_closed: bool,
    pub helpers_running: Vec<String>,
    pub focus: Option<FocusReport>,
}

struct Started {
    owner: OwnerApp,
    child: Option<OwnedChild>,
    pid: u32,
}

pub struct RunningApp {
    spec: OwnerLaunch,
    owner: OwnerApp,
    child: Option<OwnedChild>,
    pid: u32,
    token: String,
    token_file: PathBuf,
    owns_token: bool,
    log_path: PathBuf,
    tracker: Tracker,
    focus: Option<FocusWatch>,
    focus_final: Option<FocusReport>,
    stopped: bool,
}

impl std::ops::Deref for RunningApp {
    type Target = OwnerApp;

    fn deref(&self) -> &OwnerApp {
        &self.owner
    }
}

#[cfg(windows)]
fn spawn(
    spec: &OwnerLaunch,
    token_file: &Path,
    log_path: &Path,
    _deadline: Instant,
    _focus: Option<&FocusWatch>,
) -> Result<(u32, Option<OwnedChild>)> {
    use rightkit_child_process::OwnedCommand;
    use std::process::{Command, Stdio};
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    let log_err = log.try_clone()?;
    let mut cmd = Command::new(crate::util::plain_path(&spec.binary));
    cmd.current_dir(&spec.run_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err));
    for name in REMOVED_SWITCHES {
        cmd.env_remove(name);
    }
    for (key, value) in &spec.env {
        cmd.env(key, value);
    }
    cmd.env(token::ENV_AUTH_FILE, token_file);
    for name in [ENV_HIDDEN, ENV_MUTE, ENV_WINDOW_LABEL] {
        cmd.env_remove(name);
    }
    let mut owned = OwnedCommand::from_command(cmd);
    if spec.hidden {
        owned.windows_hide();
    }
    let child = owned
        .spawn()
        .map_err(|e| Error(format!("failed to start {}: {e}", spec.binary.display())))?;
    Ok((child.id(), Some(child)))
}

#[cfg(target_os = "macos")]
fn bundle_of(binary: &Path) -> Result<PathBuf> {
    let macos = binary.parent();
    let contents = macos.and_then(Path::parent);
    let bundle = contents.and_then(Path::parent);
    match (macos, contents, bundle) {
        (Some(m), Some(c), Some(b))
            if m.file_name().is_some_and(|n| n == "MacOS")
                && c.file_name().is_some_and(|n| n == "Contents")
                && b.extension().is_some_and(|e| e == "app") =>
        {
            Ok(b.to_path_buf())
        }
        _ => err(format!(
            "{} is not the executable of an app bundle (<name>.app/Contents/MacOS/<exe>)",
            binary.display()
        )),
    }
}

#[cfg(target_os = "macos")]
fn pids_with_command_prefix(prefix: &str) -> std::result::Result<Vec<u32>, String> {
    use std::process::Command;
    let out = crate::process::output_bounded(
        Command::new("ps").args(["-ax", "-o", "pid=,command="]),
        Duration::from_secs(30),
    )
    .map_err(|e| format!("ps PID inventory failed: {e}"))?
    .ok_or_else(|| "ps PID inventory did not finish within 30s".to_string())?;
    if !out.status.success() {
        return Err(format!("ps PID inventory exited with {}", out.status));
    }
    let mut pids = vec![];
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let line = line.trim_start();
        let Some((pid, cmd)) = line.split_once(' ') else {
            continue;
        };
        if cmd.trim_start().starts_with(prefix) {
            pids.push(
                pid.trim()
                    .parse::<u32>()
                    .map_err(|e| format!("invalid PID inventory row: {e}"))?,
            );
        }
    }
    Ok(pids)
}

#[cfg(target_os = "macos")]
fn spawn(
    spec: &OwnerLaunch,
    token_file: &Path,
    log_path: &Path,
    deadline: Instant,
    focus: Option<&FocusWatch>,
) -> Result<(u32, Option<OwnedChild>)> {
    use std::process::Command;
    let bundle = std::fs::canonicalize(bundle_of(&std::fs::canonicalize(&spec.binary)?)?)?;
    if let Some(configured) = crate::snapshot::armed_webview_identifier() {
        let launched = crate::desktop_mac::read_bundle_id(&bundle);
        if configured != launched {
            return err(format!(
                "[snapshot] app_identifier {configured:?} is not the CFBundleIdentifier {launched:?} of {}; the webview snapshot would hold another app's data",
                bundle.display()
            ));
        }
    }
    let needle = format!("{}/Contents/MacOS/", bundle.display());
    if let (Some(watch), Some(executable)) =
        (focus, crate::control::resolve_bundle_executable(&bundle))
    {
        watch.track_prefix(executable);
    }
    let token_text = token_file
        .to_str()
        .ok_or_else(|| Error("the token file path is not valid UTF-8".into()))?;
    let mut env: Vec<(&str, String)> = spec
        .env
        .iter()
        .map(|(k, v)| (k.as_str(), v.clone()))
        .collect();
    env.push((token::ENV_AUTH_FILE, token_text.to_string()));
    let mut cmd = Command::new("open");
    cmd.current_dir(&spec.run_dir);
    if spec.hidden {
        cmd.args(["-g", "-j", "-n"]);
    } else {
        cmd.arg("-n");
    }
    for (name, value) in &env {
        crate::control::env_key_allowed(name, &spec.env_keys, true)?;
        cmd.arg("--env").arg(format!("{name}={value}"));
    }
    cmd.arg("--stdout")
        .arg(log_path)
        .arg("--stderr")
        .arg(log_path)
        .arg(&bundle);
    let status = crate::process::status_bounded(&mut cmd, Duration::from_secs(60))?
        .ok_or_else(|| Error("`open` did not return within 60s".into()))?;
    if !status.success() {
        return err(format!("open exited {status}"));
    }
    loop {
        if let Some(pid) = pids_with_command_prefix(&needle)
            .ok()
            .and_then(|pids| pids.into_iter().next())
        {
            return Ok((pid, None));
        }
        if Instant::now() >= deadline {
            return err("launched app pid not found");
        }
        sleep_ms(100);
    }
}

/// Starts the app on the run's display and session bus with a private home, in its own process
/// group, without the owner key: only the pass the runner minted reaches it.
#[cfg(target_os = "linux")]
fn spawn(
    spec: &OwnerLaunch,
    token_file: &Path,
    log_path: &Path,
    _deadline: Instant,
    _focus: Option<&FocusWatch>,
) -> Result<(u32, Option<OwnedChild>)> {
    use rightkit_child_process::OwnedCommand;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let session = crate::linux_session::Session::get()?;
    let home = spec.linux_home();
    std::fs::create_dir_all(&home)?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    let log_err = log.try_clone()?;
    let mut cmd = Command::new(&spec.binary);
    cmd.current_dir(&spec.run_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .process_group(0)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("XDG_STATE_HOME", home.join(".local/state"));
    session.apply(&mut cmd);
    for (key, value) in &spec.env {
        cmd.env(key, value);
    }
    cmd.env(token::ENV_AUTH_FILE, token_file);
    for name in [
        ENV_HIDDEN,
        ENV_MUTE,
        ENV_WINDOW_LABEL,
        crate::pass_mint::OWNER_KEY_ENV,
    ] {
        cmd.env_remove(name);
    }
    let child = OwnedCommand::from_command(cmd)
        .spawn()
        .map_err(|e| Error(format!("failed to start {}: {e}", spec.binary.display())))?;
    Ok((child.id(), Some(child)))
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn spawn(
    _spec: &OwnerLaunch,
    _token_file: &Path,
    _log_path: &Path,
    _deadline: Instant,
    _focus: Option<&FocusWatch>,
) -> Result<(u32, Option<OwnedChild>)> {
    let _ = (ENV_HIDDEN, ENV_MUTE, ENV_WINDOW_LABEL);
    err("the owner door has an installed-app launch on Windows, macOS and Linux only")
}

fn await_door(
    spec: &OwnerLaunch,
    token: &str,
    pid: u32,
    deadline: Instant,
    log_path: &Path,
) -> Result<OwnerApp> {
    let mut last;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match OwnerApp::try_connect(&spec.app, token, left.min(Duration::from_secs(5))) {
            Ok(owner) => return Ok(owner),
            Err(e) => last = e,
        }
        if !is_alive(pid) {
            return err(format!(
                "{} exited before its owner door came up (pid {pid}); log tail: {}",
                spec.app,
                log_tail(log_path)
            ));
        }
        if Instant::now() >= deadline {
            return err(format!(
                "no owner door `control-{}-owner` within {}ms (last: {last}). The door opens only with a valid owner pass for this machine, account and app; log tail: {}",
                spec.app,
                spec.startup_timeout.as_millis(),
                log_tail(log_path)
            ));
        }
        sleep_ms(100);
    }
}

fn log_tail(path: &Path) -> String {
    std::fs::read(path)
        .map(|b| tail(&String::from_utf8_lossy(&b), 1500))
        .unwrap_or_default()
}

/// How long a Linux app may take to quit on SIGTERM before it is killed. GTK does not turn SIGTERM
/// into an exit request, so an app that handles the signal runs its own quit (detaching from its
/// engine, saving window state) only if it is given the time; a Tauri app's quit budget is 15 s.
#[cfg(target_os = "linux")]
const LINUX_QUIT_GRACE: Duration = Duration::from_secs(20);

fn stop_process(child: &mut Option<OwnedChild>, pid: u32) {
    if let Some(mut c) = child.take() {
        // TERM the app alone first and let it quit: its own children (WebKit's network process,
        // which writes localStorage late) are shut down by the app. The tree is ended after.
        #[cfg(target_os = "linux")]
        {
            // SAFETY: sends SIGTERM to the app's own pid; no memory effects.
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGTERM);
            }
            let _ = c.wait_timeout(LINUX_QUIT_GRACE);
        }
        #[cfg(target_os = "linux")]
        let outcome = c.terminate_tree_bounded_with_options(
            LINUX_QUIT_GRACE + crate::process::TERMINATE_REAP_TIMEOUT,
            rightkit_child_process::TerminationOptions::default().with_grace(LINUX_QUIT_GRACE),
        );
        #[cfg(target_os = "linux")]
        if let Err(error) = outcome {
            eprintln!("[rightkit-qa] stopping pid {pid} on SIGTERM failed: {error}");
        }
        #[cfg(not(target_os = "linux"))]
        if let (_, Some(note)) = crate::process::terminate_bounded(&mut c) {
            eprintln!("{note}");
        }
    }
    kill_tree(pid);
    #[cfg(target_os = "linux")]
    crate::linux_session::kill_group(pid);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && is_alive(pid) {
        sleep_ms(50);
    }
}

impl RunningApp {
    pub fn launch(spec: OwnerLaunch, tracker: &Tracker) -> Result<RunningApp> {
        if !app_name_ok(&spec.app) {
            return err(format!(
                "app name `{}` must be lowercase letters, digits and dashes",
                spec.app
            ));
        }
        let linux = cfg!(target_os = "linux");
        if linux {
            if !spec.binary.is_file() {
                return err(format!(
                    "the app binary {} is not a file",
                    spec.binary.display()
                ));
            }
        } else {
            crate::snapshot::require_armed()?;
            require_installed(&spec.binary, &spec.product_dirs)?;
        }
        require_pass(&spec.app)?;
        if !spec.run_dir.is_absolute() {
            return err(format!(
                "the run directory must be absolute: {}",
                spec.run_dir.display()
            ));
        }
        std::fs::create_dir_all(&spec.run_dir)?;
        check_env(&spec)?;
        if linux {
            if spec.fresh_start {
                if spec.linux_home().exists() {
                    std::fs::remove_dir_all(spec.linux_home())?;
                }
            } else if !spec.linux_home().exists() {
                if let Some(profile) = linux_profile_dir(&spec.app).filter(|p| p.is_dir()) {
                    copy_tree(&profile, &spec.linux_home())?;
                }
            }
        } else {
            refuse_running(&spec)?;
            if spec.fresh_start {
                hold_data_roots()?;
            }
        }
        let given = match &spec.token_file {
            Some(path) => Some(token::read_file(path)?),
            None => None,
        };
        let token_file = spec.run_dir.join(TOKEN_FILE_NAME);
        let token = token::write_launch_file(
            &token_file,
            given.as_deref(),
            spec.hidden,
            spec.mute,
            spec.window_label.as_deref(),
        )?;
        let owns_token = true;
        let log_path = spec.run_dir.join(format!("app-{}.log", spec.app));
        let focus = (spec.hidden && !linux).then(|| FocusWatch::start(true));
        let started = match RunningApp::start(
            &spec,
            tracker,
            &token,
            &token_file,
            &log_path,
            focus.as_ref(),
        ) {
            Ok(started) => started,
            Err(e) => {
                if owns_token {
                    let _ = std::fs::remove_file(&token_file);
                }
                return Err(e);
            }
        };
        let mut app = RunningApp {
            spec,
            owner: started.owner,
            child: started.child,
            pid: started.pid,
            token,
            token_file,
            owns_token,
            log_path,
            tracker: tracker.clone(),
            focus,
            focus_final: None,
            stopped: false,
        };
        if let Err(e) = app.finish_launch() {
            let _ = app.quit();
            return Err(e);
        }
        Ok(app)
    }

    fn start(
        spec: &OwnerLaunch,
        tracker: &Tracker,
        token: &str,
        token_file: &Path,
        log_path: &Path,
        focus: Option<&FocusWatch>,
    ) -> Result<Started> {
        let deadline = Instant::now() + spec.startup_timeout;
        let (pid, mut child) = spawn(spec, token_file, log_path, deadline, focus)?;
        if let Some(watch) = focus {
            watch.track_primary(pid);
        }
        tracker.register(pid, &spec.app);
        let owner = match await_door(spec, token, pid, deadline, log_path) {
            Ok(owner) => owner,
            Err(e) => {
                stop_process(&mut child, pid);
                tracker.forget(pid);
                return Err(e);
            }
        };
        owner.set_pid(pid);
        Ok(Started { owner, child, pid })
    }

    fn finish_launch(&mut self) -> Result<()> {
        let ready = WaitSpec::present(self.spec.ready.clone()).timeout(self.spec.startup_timeout);
        // The door can answer before the app has created its window; until it has, wait again.
        let deadline = Instant::now() + self.spec.startup_timeout;
        let mut waited = self.owner.wait_for(&ready, None);
        while matches!(&waited, Err(e) if e.0.contains("window_not_found"))
            && Instant::now() < deadline
        {
            sleep_ms(50);
            waited = self.owner.wait_for(&ready, None);
        }
        waited.map_err(|e| {
            Error(format!(
                "{} window never became ready: {e}; log tail: {}",
                self.spec.app,
                log_tail(&self.log_path)
            ))
        })?;
        if self.spec.focus {
            self.owner.focus(None).map_err(|e| {
                Error(format!(
                    "focus requested but the window could not be focused: {e}"
                ))
            })?;
        }
        Ok(())
    }

    pub fn owner(&self) -> &OwnerApp {
        &self.owner
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn token_file(&self) -> &Path {
        &self.token_file
    }

    pub fn log_path(&self) -> &Path {
        &self.log_path
    }

    pub fn spec(&self) -> &OwnerLaunch {
        &self.spec
    }

    pub fn focus_report(&self) -> Option<FocusReport> {
        match &self.focus {
            Some(watch) => Some(watch.report()),
            None => self.focus_final.clone(),
        }
    }

    pub fn restart(&mut self) -> Result<()> {
        if self.stopped {
            return err("the app was quit; a quit run cannot restart");
        }
        let endpoint = self.owner.endpoint();
        stop_process(&mut self.child, self.pid);
        if is_alive(self.pid) {
            return err(format!(
                "{} (pid {}) is still running; it cannot be relaunched",
                self.spec.app, self.pid
            ));
        }
        self.tracker.forget(self.pid);
        if !endpoint.is_empty() && rightkit_daemon::probe_endpoint(&endpoint) {
            return err(format!(
                "the owner endpoint of {} is still open after the process ended",
                self.spec.app
            ));
        }
        if !cfg!(target_os = "linux") {
            crate::snapshot::require_armed()?;
        }
        let on_disk = token::read_file(&self.token_file)?;
        if on_disk != self.token {
            return err(format!(
                "the run's token file {} no longer holds this run's token",
                self.token_file.display()
            ));
        }
        require_pass(&self.spec.app)?;
        let started = RunningApp::start(
            &self.spec,
            &self.tracker,
            &self.token,
            &self.token_file,
            &self.log_path,
            self.focus.as_ref(),
        )?;
        self.owner = started.owner;
        self.child = started.child;
        self.pid = started.pid;
        self.finish_launch()
    }

    pub fn quit(&mut self) -> Result<QuitReport> {
        if self.stopped {
            return err("the app was already quit");
        }
        self.stopped = true;
        let endpoint = self.owner.endpoint();
        stop_process(&mut self.child, self.pid);
        let focus = self.focus.take().map(|mut watch| watch.finish());
        self.focus_final = focus.clone();
        let process_gone = !is_alive(self.pid);
        if process_gone {
            self.tracker.forget(self.pid);
        }
        let endpoint_closed = endpoint.is_empty() || !rightkit_daemon::probe_endpoint(&endpoint);
        if self.owns_token {
            let _ = std::fs::remove_file(&self.token_file);
        }
        let helpers_running = if self.spec.helper_processes.is_empty() {
            Vec::new()
        } else {
            crate::snapshot::running_processes(&self.spec.helper_processes)?
        };
        Ok(QuitReport {
            pid: self.pid,
            process_gone,
            endpoint_closed,
            helpers_running,
            focus,
        })
    }
}

fn image_stem(image: &str) -> String {
    let base = image.rsplit(['/', '\\']).next().unwrap_or(image).trim();
    let lower = base.to_ascii_lowercase();
    match lower.strip_suffix(".exe") {
        Some(stem) => stem.to_string(),
        None => lower,
    }
}

fn kill_pid(pid: u32) -> Result<()> {
    use std::process::Command;
    #[cfg(windows)]
    let mut helper = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("taskkill.exe");
        c.args(["/PID", &pid.to_string(), "/F"])
            .creation_flags(0x0800_0000);
        c
    };
    #[cfg(not(windows))]
    let mut helper = {
        let mut c = Command::new("kill");
        c.args(["-KILL", &pid.to_string()]);
        c
    };
    if let Some(note) = crate::process::kill_with_fallback(
        &mut helper,
        pid,
        crate::process::KILL_HELPER_TIMEOUT,
        |_| false,
    ) {
        return err(note);
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while is_alive(pid) {
        if Instant::now() >= deadline {
            return err(format!(
                "child pid {pid} is still running 5 s after the kill"
            ));
        }
        sleep_ms(25);
    }
    Ok(())
}

impl RunningApp {
    pub fn kill_child(&self, name: &str) -> Result<u32> {
        if self.stopped {
            return err("the app was quit; there is no child to kill");
        }
        let want = image_stem(name);
        if name.trim().is_empty() || name.contains(['/', '\\']) || want.is_empty() {
            return err(format!(
                "child name {name:?} must be an executable name, not a path"
            ));
        }
        if !is_alive(self.pid) {
            return err(format!(
                "the app (pid {}) is not running; it has no child to kill",
                self.pid
            ));
        }
        let matches: Vec<(u32, String)> = crate::process::descendant_images(self.pid)
            .into_iter()
            .filter(|(_, image)| image_stem(image) == want)
            .collect();
        match matches.as_slice() {
            [] => err(format!(
                "{} (pid {}) has no running child named {name}",
                self.spec.app, self.pid
            )),
            [(pid, _)] => {
                kill_pid(*pid)?;
                Ok(*pid)
            }
            many => err(format!(
                "{} (pid {}) has {} children named {name} (pids {}); refusing to pick one",
                self.spec.app,
                self.pid,
                many.len(),
                many.iter()
                    .map(|(p, _)| p.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }
}

impl Drop for RunningApp {
    fn drop(&mut self) {
        if !self.stopped {
            if let Err(e) = self.quit() {
                eprintln!("owner app stop failed: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installed_app_and_an_unresolved_path_are_refused() {
        let dir = std::env::temp_dir().join(format!("rightkit-tester-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let installed = dir.join("installed");
        let tester = dir.join("tester");
        std::fs::write(&installed, "a").unwrap();
        std::fs::write(&tester, "b").unwrap();
        refuse_installed(&tester, &installed).unwrap();
        let same = refuse_installed(&dir.join(".").join("installed"), &installed).unwrap_err();
        assert!(same.0.starts_with("BLOCKED"), "{same}");
        assert!(refuse_installed(&dir.join("absent"), &installed).is_err());
        assert!(refuse_installed(&tester, &dir.join("absent")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod pass_hold_tests {
    use super::*;

    #[test]
    fn the_pass_is_away_while_held_and_back_after() {
        let root = std::env::temp_dir().join(format!("rightkit-qa-pass-{}", crate::util::new_id()));
        let (dir, backup) = (root.join("pass"), root.join("backup"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&backup).unwrap();
        std::fs::write(dir.join("pass.json"), "j").unwrap();
        assert!(PassHold::take_from(&dir, &backup).is_err());
        assert!(dir.join("pass.json").is_file());
        std::fs::write(dir.join("pass.sig"), "s").unwrap();
        let hold = PassHold::take_from(&dir, &backup).unwrap();
        assert!(!dir.join("pass.json").exists() && !dir.join("pass.sig").exists());
        drop(hold);
        assert_eq!(std::fs::read(dir.join("pass.sig")).unwrap(), b"s");
        assert_eq!(std::fs::read(backup.join("pass.json")).unwrap(), b"j");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
