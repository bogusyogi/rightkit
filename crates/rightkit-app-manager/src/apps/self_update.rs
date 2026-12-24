//! The host app's own updater: when the feed is asked, when a release is offered, what survives a
//! restart, the install's phases and the offer to restart once the program changed on disk. The
//! host asks the feed, downloads and verifies the installer, and draws every word of it.

use super::release_feed::{PersistedCheck, Release};
use rightkit_child_process::OwnedCommand;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const STATE_FILE: &str = "update-state.txt";
const ATTEMPT_FILE: &str = "update-attempt.txt";

/// What the offer shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Available,
    Downloading(Option<f32>),
    Preparing,
    Installing,
    Restart,
}

impl Phase {
    /// Whole percent downloaded, when the size is known.
    pub fn download_percent(self) -> Option<u32> {
        match self {
            Phase::Downloading(Some(done)) => Some((done.clamp(0.0, 1.0) * 100.0).round() as u32),
            _ => None,
        }
    }

    /// The share of the whole install behind it, for one progress bar: the download is its first
    /// 85%. `None` while nothing is being installed.
    pub fn progress(self) -> Option<f32> {
        match self {
            Phase::Available | Phase::Restart => None,
            Phase::Downloading(None) => Some(0.0),
            Phase::Downloading(Some(done)) => Some(done.clamp(0.0, 1.0) * 0.85),
            Phase::Preparing => Some(0.9),
            Phase::Installing => Some(1.0),
        }
    }
}

/// Where the updater is, for a host's status page.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Idle,
    Checking,
    UpToDate,
    NoRelease,
    NotConfigured,
    Available,
    Downloading(Option<f32>),
    Installing,
    /// The host's text for the failure.
    Failed(String),
}

/// One step of [`UpdateHost::install`].
#[derive(Clone, Copy, Debug)]
pub enum InstallStep {
    Received {
        done: u64,
        total: Option<u64>,
    },
    /// Downloaded; the checks start.
    Preparing,
    /// Verified; the installer is about to start.
    Installing,
}

pub trait UpdateHost: Sync {
    fn current_version(&self) -> &str;
    fn data_dir(&self) -> Option<PathBuf>;
    /// The newer release, `None` when up to date. Errors are the feed's reason codes;
    /// `not_configured` when the host has no source.
    fn fetch(&self) -> Result<Option<Release>, &'static str>;
    /// Downloads `release` to `part`, publishes it as `file`, verifies it and starts it.
    fn install(
        &self,
        release: &Release,
        part: &Path,
        file: &Path,
        step: &dyn Fn(InstallStep),
    ) -> Result<(), &'static str>;
    fn failure_text(&self, code: &str) -> String;
    /// Tells the host's records that installing `version` did not finish. `false` keeps the
    /// attempt for another try.
    fn report_unfinished(&self, version: &str) -> bool;
    /// The offer changed.
    fn prompt_changed(&self);
    /// The status changed.
    fn status_changed(&self);
    /// Ends the running app, so the installer or the new copy can take over.
    fn close_app(&self);
    fn log(&self, event: &str, fields: &[(&str, &str)]);
}

/// Names and cadence that differ between hosts.
#[derive(Clone, Copy, Debug)]
pub struct UpdateConfig {
    pub worker_thread: &'static str,
    pub check_thread: &'static str,
    pub install_thread: &'static str,
    /// The installer's file name under `<data>/updates`.
    pub asset_name: &'static str,
    pub check_every: Duration,
    pub tick: Duration,
}

/// What a status page reads.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub available: Option<String>,
    /// Unix seconds; 0 before the first check of this run.
    pub last_checked: u64,
    pub status: Status,
    pub auto_check: bool,
}

impl Snapshot {
    /// The status page's JSON object. `build` is the build stamp; the two messages are the host's
    /// words for a feed with no release and for no source at all.
    pub fn to_json(
        &self,
        current_version: &str,
        build: Option<&str>,
        no_release: &str,
        not_configured: &str,
    ) -> String {
        let mut out = String::from("{\"current\":");
        json_text(&mut out, current_version);
        out.push_str(",\"build\":");
        match build {
            Some(build) => json_text(&mut out, build),
            None => out.push_str("null"),
        }
        out.push_str(",\"available\":");
        match &self.available {
            Some(version) => json_text(&mut out, version),
            None => out.push_str("null"),
        }
        out.push_str(",\"lastChecked\":");
        if self.last_checked > 0 {
            json_text(
                &mut out,
                &rightkit_time::DateTime::from_unix(self.last_checked as i64, 0)
                    .map(|at| at.format_rfc3339())
                    .unwrap_or_default(),
            );
        } else {
            out.push_str("null");
        }
        let name = match &self.status {
            Status::Idle | Status::NotConfigured => "idle",
            Status::Checking => "checking",
            Status::UpToDate | Status::NoRelease => "upToDate",
            Status::Available => "available",
            Status::Downloading(_) => "downloading",
            Status::Installing => "installing",
            Status::Failed(_) => "failed",
        };
        out.push_str(&format!(",\"status\":\"{name}\""));
        match &self.status {
            Status::Downloading(Some(share)) => {
                out.push_str(&format!(
                    ",\"progress\":{}",
                    f64::from(share.clamp(0.0, 1.0))
                ));
            }
            Status::Failed(message) => {
                out.push_str(",\"message\":");
                json_text(&mut out, message);
            }
            Status::NoRelease => {
                out.push_str(",\"message\":");
                json_text(&mut out, no_release);
            }
            Status::NotConfigured => {
                out.push_str(",\"message\":");
                json_text(&mut out, not_configured);
            }
            _ => {}
        }
        out.push_str(&format!(",\"autoCheck\":{}}}", self.auto_check));
        out
    }
}

/// A JSON string; control characters become spaces.
fn json_text(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
}

struct State {
    auto: bool,
    release: Option<Release>,
    prompt: Option<Phase>,
    busy: bool,
    offered: Option<String>,
    last_attempt: u64,
    started: bool,
    stage: Status,
    last_checked: u64,
}

impl State {
    const fn new() -> Self {
        Self {
            auto: true,
            release: None,
            prompt: None,
            busy: false,
            offered: None,
            last_attempt: 0,
            started: false,
            stage: Status::Idle,
            last_checked: 0,
        }
    }

    /// Takes the feed's answer. Returns whether a release is newly offered.
    fn take(
        &mut self,
        found: Result<Option<Release>, &'static str>,
        asked_for: bool,
        failure_text: impl FnOnce(&str) -> String,
    ) -> bool {
        match found {
            Ok(Some(release)) => {
                let version = release.version.clone();
                self.release = Some(release);
                self.stage = Status::Available;
                if self.prompt.is_none() && (asked_for || self.offered.as_deref() != Some(&version))
                {
                    self.prompt = Some(Phase::Available);
                    self.offered = Some(version);
                    return true;
                }
            }
            Ok(None) => {
                self.release = None;
                self.stage = Status::UpToDate;
            }
            Err("not_configured") => {
                self.release = None;
                if self.prompt != Some(Phase::Restart) {
                    self.prompt = None;
                }
                self.stage = Status::NotConfigured;
            }
            Err("no_release" | "no_installer") => {
                self.release = None;
                self.stage = Status::NoRelease;
            }
            Err(reason) => self.stage = Status::Failed(failure_text(reason)),
        }
        false
    }

    fn enter(&mut self, phase: Phase) {
        if self.prompt.is_some() {
            self.prompt = Some(phase);
        }
        self.stage = match phase {
            Phase::Available | Phase::Restart => Status::Available,
            Phase::Downloading(share) => Status::Downloading(share),
            Phase::Preparing => Status::Downloading(Some(1.0)),
            Phase::Installing => Status::Installing,
        };
    }
}

type Stamp = (u64, SystemTime);

fn image_stamp() -> Option<Stamp> {
    let data = std::env::current_exe().ok()?.metadata().ok()?;
    Some((data.len(), data.modified().ok()?))
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

pub struct SelfUpdater {
    host: &'static dyn UpdateHost,
    config: UpdateConfig,
    state: Mutex<State>,
    stop: (Mutex<bool>, Condvar),
    started_image: OnceLock<Stamp>,
    dismissed_image: Mutex<Option<Stamp>>,
}

impl SelfUpdater {
    pub const fn new(host: &'static dyn UpdateHost, config: UpdateConfig) -> Self {
        Self {
            host,
            config,
            state: Mutex::new(State::new()),
            stop: (Mutex::new(false), Condvar::new()),
            started_image: OnceLock::new(),
            dismissed_image: Mutex::new(None),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn available(&self) -> bool {
        self.state().release.is_some()
    }

    pub fn set_auto(&self, auto: bool) {
        self.state().auto = auto;
    }

    pub fn snapshot(&self) -> Snapshot {
        let state = self.state();
        Snapshot {
            available: state
                .release
                .as_ref()
                .map(|release| release.version.clone()),
            last_checked: state.last_checked,
            status: state.stage.clone(),
            auto_check: state.auto,
        }
    }

    /// The offer to draw: its phase and, except for a restart, the release.
    pub fn prompt(&self) -> Option<(Phase, Option<Release>)> {
        let state = self.state();
        let phase = state.prompt?;
        if phase == Phase::Restart {
            return Some((phase, None));
        }
        let release = state.release.clone()?;
        Some((phase, Some(release)))
    }

    /// The person took the offer.
    pub fn accept(&'static self) {
        let restarting = self.state().prompt == Some(Phase::Restart);
        if restarting {
            self.restart();
        } else {
            self.install();
        }
    }

    /// The person put the offer away. A restart offer stays away until the program changes again.
    pub fn dismiss(&self) {
        if self.state().prompt == Some(Phase::Restart) {
            *self
                .dismissed_image
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = image_stamp();
        }
        self.state().prompt = None;
        self.host.prompt_changed();
    }

    fn changed(&self) {
        self.host.prompt_changed();
        self.host.status_changed();
    }

    fn offer_restart(&self) {
        let (Some(started), Some(on_disk)) = (self.started_image.get(), image_stamp()) else {
            return;
        };
        let dismissed = *self
            .dismissed_image
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *started == on_disk || dismissed == Some(on_disk) {
            return;
        }
        {
            let mut state = self.state();
            if state.busy || !matches!(state.prompt, None | Some(Phase::Available)) {
                return;
            }
            state.prompt = Some(Phase::Restart);
        }
        self.host.log("update_on_disk", &[("result", "offered")]);
        self.host.prompt_changed();
    }

    fn restart(&self) {
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                self.host
                    .log("update_restart", &[("reason", &error.to_string())]);
                return;
            }
        };
        let command = OwnedCommand::new(exe);
        if let Err(error) = command.spawn_uncontained_detached() {
            self.host
                .log("update_restart", &[("reason", &error.to_string())]);
            return;
        }
        self.host.close_app();
    }

    fn state_file(&self) -> Option<PathBuf> {
        Some(self.host.data_dir()?.join(STATE_FILE))
    }

    fn attempt_file(&self) -> Option<PathBuf> {
        Some(self.host.data_dir()?.join(ATTEMPT_FILE))
    }

    fn load_persisted(&self, state: &mut State) {
        let Some(text) = self
            .state_file()
            .and_then(|path| std::fs::read_to_string(path).ok())
        else {
            return;
        };
        let saved = PersistedCheck::parse(&text);
        state.last_attempt = saved.last_attempt;
        state.offered = saved.offered.or(state.offered.take());
    }

    fn persist(&self, state: &State) {
        let (Some(dir), Some(file)) = (self.host.data_dir(), self.state_file()) else {
            return;
        };
        if let Err(error) = std::fs::create_dir_all(dir) {
            self.host.log(
                "update_persist",
                &[("result", "no_dir"), ("reason", &error.to_string())],
            );
        }
        let text = PersistedCheck {
            last_attempt: state.last_attempt,
            offered: state.offered.clone(),
        }
        .format();
        if let Err(error) = rightkit_fs::atomic_write(&file, text.as_bytes()) {
            self.host.log(
                "update_persist",
                &[("result", "not_written"), ("reason", &error.to_string())],
            );
        }
    }

    /// Reads what survived the last run and starts the scheduled checks. Once per process.
    pub fn start(&'static self, auto: bool) {
        {
            let mut state = self.state();
            if state.started {
                return;
            }
            state.started = true;
            state.auto = auto;
            self.load_persisted(&mut state);
        }
        if let Some(stamp) = image_stamp() {
            self.started_image.get_or_init(|| stamp);
        }
        *self.stop.0.lock().unwrap_or_else(PoisonError::into_inner) = false;
        if let Err(error) = std::thread::Builder::new()
            .name(self.config.worker_thread.into())
            .spawn(move || self.work())
        {
            self.host.log(
                "update_start",
                &[("result", "no_thread"), ("reason", &error.to_string())],
            );
        }
    }

    pub fn stop(&self) {
        *self.stop.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.stop.1.notify_all();
    }

    pub fn check_now(&'static self) {
        if let Err(error) = std::thread::Builder::new()
            .name(self.config.check_thread.into())
            .spawn(move || self.check(true))
        {
            self.host.log(
                "update_check",
                &[("result", "no_thread"), ("reason", &error.to_string())],
            );
        }
    }

    fn mark_attempt(&self, version: &str) {
        let Some(file) = self.attempt_file() else {
            return;
        };
        if let Err(error) = rightkit_fs::atomic_write(&file, version.as_bytes()) {
            self.host.log(
                "update_attempt",
                &[("result", "not_written"), ("reason", &error.to_string())],
            );
        }
    }

    fn report_unfinished(&self) {
        let Some(file) = self.attempt_file() else {
            return;
        };
        let Ok(version) = std::fs::read_to_string(&file) else {
            return;
        };
        if version != self.host.current_version() && !self.host.report_unfinished(&version) {
            return;
        }
        if let Err(error) = std::fs::remove_file(&file) {
            self.host.log(
                "update_attempt",
                &[("result", "not_cleared"), ("reason", &error.to_string())],
            );
        }
    }

    fn work(&self) {
        loop {
            if !self.state().busy {
                self.report_unfinished();
            }
            let due = {
                let state = self.state();
                state.auto
                    && now_secs().saturating_sub(state.last_attempt)
                        >= self.config.check_every.as_secs()
            };
            if due {
                self.check(false);
            }
            self.offer_restart();
            let guard = self.stop.0.lock().unwrap_or_else(PoisonError::into_inner);
            let (stopped, _) = self
                .stop
                .1
                .wait_timeout_while(guard, self.config.tick, |stopped| !*stopped)
                .unwrap_or_else(PoisonError::into_inner);
            if *stopped {
                return;
            }
        }
    }

    fn check(&self, asked_for: bool) {
        {
            let mut state = self.state();
            if state.busy {
                return;
            }
            state.busy = true;
            state.last_attempt = now_secs();
            state.stage = Status::Checking;
            self.persist(&state);
        }
        self.changed();
        let found = self.host.fetch();
        match &found {
            Ok(Some(_)) => {}
            Ok(None) => self.host.log("update_check", &[("result", "up_to_date")]),
            Err("not_configured") => self
                .host
                .log("update_check", &[("result", "not_configured")]),
            Err(reason @ ("no_release" | "no_installer")) => self.host.log(
                "update_check",
                &[("result", "no_release"), ("reason", *reason)],
            ),
            Err(reason) => self
                .host
                .log("update_check", &[("result", "failed"), ("reason", *reason)]),
        }
        let offer = {
            let mut state = self.state();
            state.busy = false;
            state.last_checked = now_secs();
            let offer = state.take(found, asked_for, |code| self.host.failure_text(code));
            if offer {
                self.persist(&state);
            }
            offer
        };
        if offer {
            self.host.prompt_changed();
        }
        self.changed();
    }

    fn set_phase(&self, phase: Phase) {
        self.state().enter(phase);
        self.changed();
    }

    /// Installs the release already found, offering it first when nothing is offered.
    pub fn install_now(&'static self) {
        {
            let mut state = self.state();
            if state.busy || state.release.is_none() {
                return;
            }
            if state.prompt.is_none() {
                state.prompt = Some(Phase::Available);
            }
        }
        self.install();
    }

    fn install(&'static self) {
        let release = {
            let mut state = self.state();
            if state.busy || state.prompt != Some(Phase::Available) {
                return;
            }
            let Some(release) = state.release.clone() else {
                return;
            };
            state.busy = true;
            state.prompt = Some(Phase::Downloading(None));
            state.stage = Status::Downloading(None);
            release
        };
        self.changed();
        let spawned = std::thread::Builder::new()
            .name(self.config.install_thread.into())
            .spawn(move || {
                if let Err(reason) = self.run_install(&release) {
                    self.mark_attempt(&release.version);
                    self.report_unfinished();
                    self.host.log(
                        "update_install",
                        &[("result", "failed"), ("reason", reason)],
                    );
                    let message = self.host.failure_text(reason);
                    let mut state = self.state();
                    state.busy = false;
                    state.prompt = None;
                    state.stage = Status::Failed(message);
                    drop(state);
                    self.changed();
                }
            });
        if let Err(error) = spawned {
            self.host.log(
                "update_install",
                &[("result", "no_thread"), ("reason", &error.to_string())],
            );
        }
    }

    fn run_install(&self, release: &Release) -> Result<(), &'static str> {
        let dir = self.host.data_dir().ok_or("no_data_dir")?.join("updates");
        self.clear_dir(&dir);
        std::fs::create_dir_all(&dir).map_err(|_| "no_updates_dir")?;
        let part = dir.join(format!("{}.part", self.config.asset_name));
        let file = dir.join(self.config.asset_name);
        let last_percent = Cell::new(u32::MAX);
        let result = self
            .host
            .install(release, &part, &file, &|step| match step {
                InstallStep::Received { done, total } => {
                    let share = total
                        .filter(|total| *total > 0)
                        .map(|total| done as f32 / total as f32);
                    let percent = share.map_or(u32::MAX - 1, |share| (share * 100.0) as u32);
                    if percent != last_percent.get() {
                        last_percent.set(percent);
                        self.set_phase(Phase::Downloading(share));
                    }
                }
                InstallStep::Preparing => self.set_phase(Phase::Preparing),
                InstallStep::Installing => {
                    self.set_phase(Phase::Installing);
                    self.mark_attempt(&release.version);
                }
            });
        if result.is_err() {
            self.clear_dir(&dir);
            return result;
        }
        self.host
            .log("update_install", &[("result", "installer_started")]);
        std::thread::sleep(Duration::from_secs(1));
        self.host.close_app();
        Ok(())
    }

    fn clear_dir(&self, dir: &Path) {
        match rightkit_fs::remove_tree(dir, &rightkit_fs::RemoveOptions::new()) {
            Ok(report) if report.retained == 0 => {}
            Ok(report) => self.host.log(
                "update_install",
                &[
                    ("result", "cleanup_retained"),
                    ("retained", &report.retained.to_string()),
                ],
            ),
            Err(error) => self.host.log(
                "update_install",
                &[("result", "cleanup_failed"), ("reason", &error.to_string())],
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(version: &str) -> Release {
        Release {
            version: version.into(),
            notes: String::new(),
            size: 0,
            sha256: String::new(),
            path: "/a".into(),
        }
    }

    #[test]
    fn a_scheduled_check_offers_each_version_once_and_a_requested_one_again() {
        let mut state = State::new();
        assert!(state.take(Ok(Some(release("1.0.1"))), false, str::to_string));
        state.prompt = None;
        assert!(!state.take(Ok(Some(release("1.0.1"))), false, str::to_string));
        assert!(state.take(Ok(Some(release("1.0.1"))), true, str::to_string));
    }

    #[test]
    fn losing_the_source_drops_the_offer_but_not_a_restart() {
        let mut state = State::new();
        state.prompt = Some(Phase::Available);
        state.take(Err("not_configured"), false, str::to_string);
        assert_eq!(state.prompt, None);
        state.prompt = Some(Phase::Restart);
        state.take(Err("not_configured"), false, str::to_string);
        assert_eq!(state.prompt, Some(Phase::Restart));
    }

    #[test]
    fn a_phase_moves_the_offer_only_while_one_is_up() {
        let mut state = State::new();
        state.enter(Phase::Preparing);
        assert_eq!(state.prompt, None);
        assert_eq!(state.stage, Status::Downloading(Some(1.0)));
        state.prompt = Some(Phase::Available);
        state.enter(Phase::Installing);
        assert_eq!(state.prompt, Some(Phase::Installing));
    }
}
