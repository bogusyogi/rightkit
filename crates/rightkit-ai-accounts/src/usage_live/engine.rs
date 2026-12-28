use super::model::{
    DAILY_PACE_KEY, Extras, LimitWindow, Provider, Status, Usage, Wording, block_of,
    claude_windows, codex_credits_text, codex_windows, daily_pace, english_length,
    unknown_past_reset, worded,
};
use super::sources::{
    self, CLAUDE_CONFIG_MAX_BYTES, CREDENTIAL_MAX_BYTES, CodexLogin, REQUEST_TIMEOUT,
    RESPONSE_MAX_BYTES, claude_reset_credits, home, https_get,
};
use crate::account_match::{Weekly, plans_differ, weekly_differs};
use crate::desktop_app;
use crate::desktop_usage_cache::is_account_id;
use crate::usage_windows::{ResetCredits, capitalize, codex_resets, parse_cli_usage};
use rightkit_launcher::json::{self, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BACKOFF_FLOOR_SECONDS: u64 = 60;
const BACKOFF_CEILING_SECONDS: u64 = 15 * 60;
const SERVER_BACKOFF_CEILING_SECONDS: u64 = 15 * 60;
const WATCH_SECONDS: u64 = 3;
const SAVED_MAX_BYTES: usize = 256 * 1024;

/// The host's switches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    AsksProviderOnLook,
    TimedPolling,
    CodexExtraLimits,
    ClaudeDailyPaceRing,
    ClaudeShowAllAccounts,
}

/// The names and times the host chooses.
pub struct UsageConfig {
    pub user_agent: &'static str,
    pub thread_name: &'static str,
    pub last_codex_file: &'static str,
    pub backoff_file: &'static str,
    pub scratch_folder: &'static str,
    pub poll_seconds: u64,
    pub busy_poll_seconds: u64,
    pub look_spacing: Duration,
}

/// Claude Desktop's cached usage for one account.
pub struct DesktopReading {
    pub windows: Vec<LimitWindow>,
    pub captured: u64,
    pub aged: bool,
    pub resets: Option<ResetCredits>,
}

/// An account's last reading from the account book.
pub struct SavedReading {
    pub plan: Option<String>,
    pub windows: Vec<LimitWindow>,
    pub captured_at: u64,
}

/// The Claude Code login is on another plan than Claude Desktop.
pub struct Mismatch<'a> {
    pub login: Option<&'a str>,
    pub desktop: Option<&'a str>,
}

pub trait UsageHost: Wording {
    fn on(&self, toggle: Toggle) -> bool;
    fn state_dir(&self) -> Option<PathBuf>;
    fn log(&self, event: &str, fields: &[(&str, &str)]);
    /// The readings changed: repaint.
    fn changed(&self);
    fn activity_changed(&self);
    fn mismatch_notice(&self, mismatch: Mismatch<'_>) -> String;
    /// Claude Desktop's config file was read, `bytes` long.
    fn desktop_bytes_read(&self, bytes: u64);
    fn other_account_ids(&self, live: Option<&str>) -> Vec<String>;
    fn account_name_and_tag(&self, id: &str) -> Option<(String, String)>;
    fn account_label(&self, id: &str) -> String;
    fn record_reading(
        &self,
        id: &str,
        email: Option<&str>,
        plan: Option<&str>,
        windows: &[LimitWindow],
        captured_at: u64,
    );
    fn last_reading(&self, id: &str, now: u64) -> Option<SavedReading>;
    fn clear_reading(&self, id: &str);
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClaudeIds {
    pub active: Option<String>,
    pub code: Option<String>,
    pub email: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentSession {
    pub name: String,
    pub working: bool,
    pub waiting: bool,
    pub process: Option<(u32, u64)>,
}

/// The one thing a session row says about its session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    Waiting,
    Working,
    Idle,
}

impl AgentSession {
    /// A session that waits for its owner says so even while it works.
    pub fn state(&self) -> SessionState {
        if self.waiting {
            SessionState::Waiting
        } else if self.working {
            SessionState::Working
        } else {
            SessionState::Idle
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub account: Option<String>,
    pub email: Option<String>,
    pub dir: PathBuf,
}

pub struct AccountRing {
    pub gauge_id: String,
    pub name: String,
    pub tag: String,
    pub usage: Usage,
}

#[derive(Default)]
struct Tracker {
    consecutive_rate_limits: u32,
    backoff_until: u64,
    account: Option<String>,
    account_since: u64,
    account_seen: bool,
    account_changed: bool,
    note: &'static str,
}

enum Pause {
    Stopped,
    Due(u64),
    Refresh,
    Claude,
}

enum Outcome {
    Fresh {
        windows: Vec<LimitWindow>,
        plan: Option<String>,
        updated: u64,
        account: Option<String>,
        endpoint: bool,
        extras: Extras,
    },
    Failed(Status),
    NoReading {
        account: String,
    },
    Aged {
        windows: Vec<LimitWindow>,
        updated: u64,
        account: String,
        resets: Option<ResetCredits>,
    },
    Held {
        status: Status,
        windows: Vec<LimitWindow>,
        updated: u64,
        resets: Option<ResetCredits>,
    },
}

#[derive(Default)]
struct CliAccount {
    id: Option<String>,
    email: Option<String>,
    named: Option<String>,
    named_plan: Option<String>,
    mismatch: Option<String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn weeklies(windows: &[LimitWindow]) -> impl Iterator<Item = Weekly<'_>> {
    windows.iter().map(|w| Weekly {
        key: &w.key,
        unknown: w.unknown,
        resets_at: w.resets_at,
    })
}

fn profile_slug_ok(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 32
        && !slug.starts_with(['.', '-'])
        && slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn json_str(out: &mut String, text: &str) {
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

pub fn backoff_seconds(consecutive: u32) -> u64 {
    let doublings = consecutive.saturating_sub(1).min(4);
    (BACKOFF_FLOOR_SECONDS << doublings).min(BACKOFF_CEILING_SECONDS)
}

/// Whether the timer asks for a poll: never while timed polling is off.
fn timed_poll_due(now: u64, started: u64, span: u64, timed: bool) -> bool {
    timed && now >= started.saturating_add(span)
}

pub struct UsageEngine {
    host: &'static dyn UsageHost,
    config: UsageConfig,
    usage: Mutex<[Usage; 2]>,
    stop: (Mutex<bool>, Condvar),
    refresh_all: AtomicBool,
    claude_source: Mutex<(&'static str, &'static str)>,
    claude_notice: Mutex<Option<String>>,
    server_retry: AtomicU64,
    agent_working: [AtomicBool; 2],
    agent_sessions: Mutex<[Vec<AgentSession>; 2]>,
    claude_ids: Mutex<ClaudeIds>,
    codex_email: Mutex<Option<String>>,
    last_look: Mutex<Option<Instant>>,
    profiles: Mutex<Option<Vec<Profile>>>,
    profile_usage: Mutex<Vec<(String, Usage)>>,
    profiles_changed: AtomicBool,
    account_sig: Mutex<String>,
    refreshing: [AtomicBool; 2],
    refreshes: [AtomicU32; 2],
    forgotten: [AtomicU64; 2],
}

impl UsageEngine {
    pub const fn new(host: &'static dyn UsageHost, config: UsageConfig) -> Self {
        Self {
            host,
            config,
            usage: Mutex::new([Usage::waiting(), Usage::waiting()]),
            stop: (Mutex::new(false), Condvar::new()),
            refresh_all: AtomicBool::new(false),
            claude_source: Mutex::new(("none", "")),
            claude_notice: Mutex::new(None),
            server_retry: AtomicU64::new(0),
            agent_working: [AtomicBool::new(false), AtomicBool::new(false)],
            agent_sessions: Mutex::new([Vec::new(), Vec::new()]),
            claude_ids: Mutex::new(ClaudeIds {
                active: None,
                code: None,
                email: None,
            }),
            codex_email: Mutex::new(None),
            last_look: Mutex::new(None),
            profiles: Mutex::new(None),
            profile_usage: Mutex::new(Vec::new()),
            profiles_changed: AtomicBool::new(false),
            account_sig: Mutex::new(String::new()),
            refreshing: [AtomicBool::new(false), AtomicBool::new(false)],
            refreshes: [AtomicU32::new(0), AtomicU32::new(0)],
            forgotten: [AtomicU64::new(0), AtomicU64::new(0)],
        }
    }

    pub fn claude_notice(&self) -> Option<String> {
        lock(&self.claude_notice).clone()
    }

    fn set_claude_notice(&self, notice: Option<String>) {
        *lock(&self.claude_notice) = notice;
    }

    pub fn set_agent_working(&self, index: usize, working: bool) {
        let was = self.agent_working[index].swap(working, Ordering::Relaxed);
        if was != working {
            self.host.activity_changed();
        }
    }

    pub fn agent_working(&self, index: usize) -> bool {
        self.agent_working[index].load(Ordering::Relaxed)
    }

    pub fn set_agent_sessions(&self, index: usize, sessions: Vec<AgentSession>) {
        lock(&self.agent_sessions)[index] = sessions;
    }

    pub fn agent_sessions(&self, index: usize) -> Vec<AgentSession> {
        lock(&self.agent_sessions)[index].clone()
    }

    fn any_agent_working(&self) -> bool {
        self.agent_working
            .iter()
            .any(|flag| flag.load(Ordering::Relaxed))
    }

    pub fn codex_email(&self) -> Option<String> {
        lock(&self.codex_email).clone()
    }

    pub fn claude_ids(&self) -> ClaudeIds {
        lock(&self.claude_ids).clone()
    }

    pub fn refresh_now(&self) {
        self.refresh_all.store(true, Ordering::Relaxed);
        drop(lock(&self.stop.0));
        self.stop.1.notify_all();
    }

    pub fn looked(&self) {
        if !self.host.on(Toggle::AsksProviderOnLook) {
            return;
        }
        let mut last = lock(&self.last_look);
        if last.is_some_and(|at| at.elapsed() < self.config.look_spacing) {
            return;
        }
        *last = Some(Instant::now());
        drop(last);
        self.refresh_now();
    }

    /// Drops a provider's readings. An answer still on its way from before is not kept.
    pub fn forget(&self, provider: Provider) {
        self.forgotten[provider.index()].fetch_add(1, Ordering::SeqCst);
        lock(&self.usage)[provider.index()] = Usage::waiting();
        match provider {
            Provider::Claude => {
                if let Some(id) = self.claude_ids().active {
                    self.host.clear_reading(&id);
                }
            }
            Provider::Codex => {
                *lock(&self.codex_email) = None;
                if let Some(path) = self.data_path(self.config.last_codex_file)
                    && let Err(error) = std::fs::remove_file(&path)
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    self.host.log(
                        "codex_last_usage",
                        &[("result", "not_removed"), ("reason", &error.to_string())],
                    );
                }
            }
        }
        self.host.changed();
    }

    pub fn profiles(&self) -> Vec<Profile> {
        lock(&self.profiles)
            .get_or_insert_with(|| self.discover_profiles())
            .clone()
    }

    pub fn profile_at(&self, index: usize) -> Option<(Profile, Usage)> {
        let profile = self.profiles().into_iter().nth(index)?;
        let usage = lock(&self.profile_usage)
            .iter()
            .find(|(id, _)| *id == profile.id)
            .map_or_else(Usage::waiting, |(_, usage)| usage.clone());
        Some((profile, usage))
    }

    pub fn live_account_tag(&self) -> Option<String> {
        let live = self.claude_ids().active?;
        if !self.host.on(Toggle::ClaudeShowAllAccounts)
            || self.host.other_account_ids(Some(&live)).is_empty()
        {
            return None;
        }
        self.host.account_name_and_tag(&live).map(|(_, tag)| tag)
    }

    pub fn account_rings(&self) -> Vec<AccountRing> {
        let Some(live) = self.claude_ids().active else {
            return Vec::new();
        };
        if !self.host.on(Toggle::ClaudeShowAllAccounts) {
            return Vec::new();
        }
        let now = now_secs();
        let profiles = self.profiles();
        self.host
            .other_account_ids(Some(&live))
            .into_iter()
            .filter(|id| !profiles.iter().any(|p| p.account.as_ref() == Some(id)))
            .filter_map(|id| {
                let (name, tag) = self.host.account_name_and_tag(&id)?;
                let usage = match self.host.last_reading(&id, now) {
                    Some(saved) => Usage {
                        status: Status::Waiting,
                        plan: saved.plan,
                        windows: saved.windows,
                        updated: Some(saved.captured_at),
                        account: Some(name.clone()),
                        ..Usage::waiting()
                    },
                    None => Usage {
                        status: Status::NoReading,
                        account: Some(name.clone()),
                        ..Usage::waiting()
                    },
                };
                Some(AccountRing {
                    gauge_id: format!("claude-account-{id}"),
                    name,
                    tag,
                    usage,
                })
            })
            .collect()
    }

    pub fn account_ring_at(&self, index: usize) -> Option<AccountRing> {
        self.account_rings().into_iter().nth(index)
    }

    fn note_accounts(&self) {
        let live = self.claude_ids().active;
        let mut sig = live.clone().unwrap_or_default();
        for id in self.host.other_account_ids(live.as_deref()) {
            sig.push('|');
            sig.push_str(&id);
        }
        let mut last = lock(&self.account_sig);
        if *last != sig {
            *last = sig;
            self.profiles_changed.store(true, Ordering::Relaxed);
        }
    }

    pub fn take_profiles_changed(&self) -> bool {
        self.profiles_changed.swap(false, Ordering::Relaxed)
    }

    fn profile_identity(&self, dir: &Path) -> (Option<String>, Option<String>) {
        match self.oauth_account(&dir.join(".claude.json")) {
            Some(root) => sources::oauth_identity(&root),
            None => (None, None),
        }
    }

    fn desktop_account(&self) -> Option<String> {
        desktop_app::signed_in_account(&|bytes| self.host.desktop_bytes_read(bytes))
    }

    fn desktop_reading(
        &self,
        account: &str,
        now: u64,
        not_before: u64,
    ) -> Result<DesktopReading, &'static str> {
        desktop_app::cached_usage(
            self.host,
            &desktop_app::organizations(account),
            now,
            not_before,
        )
    }

    fn oauth_account(&self, path: &Path) -> Option<Value> {
        let bytes = desktop_app::read_bounded(path, CLAUDE_CONFIG_MAX_BYTES)?;
        let account = desktop_app::object_member(&bytes, "oauthAccount")?;
        json::parse(account, CREDENTIAL_MAX_BYTES)
    }

    fn discover_profiles(&self) -> Vec<Profile> {
        let default_dir = sources::claude_config_dir();
        let mut candidates: Vec<(String, String, PathBuf)> = Vec::new();
        if let Some(entries) = home().and_then(|home| std::fs::read_dir(home).ok()) {
            for entry in entries.flatten() {
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                let Some(slug) = name.strip_prefix(".claude-").filter(|s| profile_slug_ok(s))
                else {
                    continue;
                };
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    candidates.push((format!("claude-{slug}"), slug.to_string(), entry.path()));
                }
            }
        }
        let managed = self
            .host
            .state_dir()
            .map(|state| state.join("claude-cli").join("accounts"));
        if let Some(entries) = managed.and_then(|dir| std::fs::read_dir(dir).ok()) {
            for entry in entries.flatten() {
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if profile_slug_ok(&name) && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    candidates.push((format!("claude-cli-{name}"), name, entry.path()));
                }
            }
        }
        candidates.sort_by(|a, b| a.0.cmp(&b.0));
        let mut taken: Vec<String> = self.claude_cli_account().id.into_iter().collect();
        let mut found: Vec<Profile> = Vec::new();
        for (id, slug, dir) in candidates {
            if default_dir.as_deref() == Some(dir.as_path()) || !sources::profile_has_login(&dir) {
                continue;
            }
            let (account, email) = self.profile_identity(&dir);
            if let Some(account) = &account {
                if taken.contains(account) {
                    continue;
                }
                taken.push(account.clone());
            }
            let name = account
                .as_deref()
                .and_then(|account| self.host.account_name_and_tag(account))
                .map_or_else(|| format!("Claude ({slug})"), |(name, _)| name);
            found.push(Profile {
                id,
                name,
                account,
                email,
                dir,
            });
        }
        found
    }

    fn poll_profiles(&self, now: u64, trackers: &mut HashMap<String, Tracker>) -> bool {
        let found = self.discover_profiles();
        let mut changed = false;
        {
            let mut slot = lock(&self.profiles);
            if slot.as_ref() != Some(&found) {
                *slot = Some(found.clone());
                self.profiles_changed.store(true, Ordering::Relaxed);
                changed = true;
            }
        }
        trackers.retain(|id, _| found.iter().any(|profile| profile.id == *id));
        lock(&self.profile_usage).retain(|(id, _)| found.iter().any(|profile| profile.id == *id));
        for profile in &found {
            let tracker = trackers.entry(profile.id.clone()).or_default();
            if now < tracker.backoff_until {
                continue;
            }
            self.server_retry.store(0, Ordering::Relaxed);
            let mut outcome =
                self.endpoint_outcome(sources::claude_login_in(&profile.dir, now), now);
            if matches!(outcome, Outcome::Failed(Status::Expired))
                && let Some(reading) = self.claude_usage_cli(now, Some(&profile.dir))
            {
                outcome = reading;
            }
            if let Outcome::Fresh {
                windows,
                plan,
                updated,
                ..
            } = &outcome
                && let Some(id) = profile.account.as_deref()
            {
                self.host.record_reading(
                    id,
                    profile.email.as_deref(),
                    plan.as_deref(),
                    windows,
                    *updated,
                );
            }
            let mut all = lock(&self.profile_usage);
            let previous = all
                .iter()
                .find(|(id, _)| *id == profile.id)
                .map_or_else(Usage::waiting, |(_, usage)| usage.clone());
            let mut next =
                self.fold_outcome(Provider::Claude, previous.clone(), tracker, outcome, now);
            next.account = profile.email.clone();
            if next != previous {
                self.host.log(
                    "usage_reading",
                    &[
                        ("provider", profile.id.as_str()),
                        ("status", self.host.status_text(next.status)),
                        ("windows", next.windows.len().to_string().as_str()),
                    ],
                );
                match all.iter_mut().find(|(id, _)| *id == profile.id) {
                    Some(slot) => slot.1 = next,
                    None => all.push((profile.id.clone(), next)),
                }
                changed = true;
            }
        }
        changed
    }

    pub fn sign_in(&self, provider: Provider) -> bool {
        let (stem, argument) = match provider {
            Provider::Claude => ("claude", "/login"),
            Provider::Codex => ("codex", "login"),
        };
        let Some(binary) = sources::tool_binary(stem) else {
            self.host.log(
                "sign_in",
                &[("provider", provider.name()), ("result", "not_installed")],
            );
            return false;
        };
        let mut command = rightkit_child_process::command_std("cmd.exe");
        command
            .args(["/c", "start", "", "/D"])
            .arg(home().unwrap_or_else(|| PathBuf::from("C:\\")))
            .arg(&binary)
            .arg(argument)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let started = command.spawn().is_ok();
        self.host.log(
            "sign_in",
            &[
                ("provider", provider.name()),
                ("result", if started { "started" } else { "failed" }),
            ],
        );
        started
    }

    pub fn snapshot(&self) -> [Usage; 2] {
        let mut readings = lock(&self.usage).clone();
        if !self.host.on(Toggle::CodexExtraLimits) {
            readings[Provider::Codex.index()]
                .windows
                .retain(|window| window.group.is_none());
        }
        if self.host.on(Toggle::ClaudeDailyPaceRing) {
            let claude = &mut readings[Provider::Claude.index()];
            let daily = match claude.windows.iter().find(|w| w.key == "weekly_all") {
                Some(weekly) if !claude.windows.iter().any(|w| w.key == DAILY_PACE_KEY) => {
                    daily_pace(self.host, weekly, now_secs())
                }
                _ => None,
            };
            if let Some(daily) = daily {
                claude.windows.insert(0, daily);
            }
        }
        readings
    }

    pub fn start(&'static self) {
        let spawned = std::thread::Builder::new()
            .name(self.config.thread_name.into())
            .spawn(move || self.worker());
        if let Err(error) = spawned {
            self.host.log(
                "usage_thread_failed",
                &[("reason", error.to_string().as_str())],
            );
        }
    }

    pub fn stop(&self) {
        *lock(&self.stop.0) = true;
        self.stop.1.notify_all();
    }

    fn wait(&self, seconds: u64) -> bool {
        let guard = lock(&self.stop.0);
        let (guard, _) = self
            .stop
            .1
            .wait_timeout_while(guard, Duration::from_secs(seconds), |stopped| {
                !*stopped && !self.refresh_all.load(Ordering::Relaxed)
            })
            .unwrap_or_else(PoisonError::into_inner);
        !*guard
    }

    fn pause(&self, mut seen: Option<String>) -> Pause {
        let started = now_secs();
        loop {
            if !self.wait(WATCH_SECONDS) {
                return Pause::Stopped;
            }
            if self.refresh_all.swap(false, Ordering::Relaxed) {
                return Pause::Refresh;
            }
            let account = self.desktop_account();
            if account != seen {
                return Pause::Claude;
            }
            seen = account;
            let span = if self.any_agent_working() {
                self.config.busy_poll_seconds
            } else {
                self.config.poll_seconds
            };
            if timed_poll_due(
                now_secs(),
                started,
                span,
                self.host.on(Toggle::TimedPolling),
            ) {
                return Pause::Due(span);
            }
        }
    }

    pub fn refresh_state(&self, index: usize) -> (bool, u32) {
        (
            self.refreshing[index].load(Ordering::Relaxed),
            self.refreshes[index].load(Ordering::Relaxed),
        )
    }

    fn set_refreshing(&self, index: usize, on: bool) {
        if on {
            self.refreshes[index].fetch_add(1, Ordering::Relaxed);
        }
        if self.refreshing[index].swap(on, Ordering::Relaxed) != on {
            self.host.changed();
        }
    }

    fn worker(&self) {
        let mut trackers = [Tracker::default(), Tracker::default()];
        let mut profile_trackers: HashMap<String, Tracker> = HashMap::new();
        let mut saved_backoff = self.restore(&mut trackers);
        let mut only_claude = false;
        let mut due = 0;
        loop {
            let now = now_secs();
            let polled_account = self.desktop_account();
            let mut changed = false;
            for provider in Provider::ALL {
                if only_claude && provider != Provider::Claude {
                    continue;
                }
                let tracker = &mut trackers[provider.index()];
                if now < tracker.backoff_until && provider != Provider::Claude {
                    continue;
                }
                self.server_retry.store(0, Ordering::Relaxed);
                let asked = self.forgotten[provider.index()].load(Ordering::SeqCst);
                self.set_refreshing(provider.index(), now >= tracker.backoff_until);
                let outcome = match provider {
                    Provider::Claude => self.poll_claude(now, tracker),
                    Provider::Codex => Some(self.poll_codex(now)),
                };
                self.set_refreshing(provider.index(), false);
                let Some(outcome) = outcome else {
                    let wait = tracker.backoff_until.saturating_sub(now);
                    self.log_refresh(
                        provider,
                        self.source_for(provider, "backoff"),
                        "waiting",
                        wait,
                        (wait, due),
                    );
                    continue;
                };
                let next = self.apply_outcome(provider, tracker, outcome, now);
                self.log_refresh(
                    provider,
                    self.source_for(provider, "endpoint"),
                    self.host.status_text(next.status),
                    next.updated.map_or(0, |at| now.saturating_sub(at)),
                    (tracker.backoff_until.saturating_sub(now), due),
                );
                if saved_backoff[provider.index()] != tracker.backoff_until {
                    saved_backoff[provider.index()] = tracker.backoff_until;
                    self.save_backoff(saved_backoff);
                }
                let mut all = lock(&self.usage);
                if self.forgotten[provider.index()].load(Ordering::SeqCst) != asked {
                    continue;
                }
                if provider == Provider::Codex && next.status == Status::Ok {
                    self.save_last_codex(&next);
                }
                if all[provider.index()] != next {
                    self.host.log(
                        "usage_reading",
                        &[
                            ("provider", provider.name()),
                            ("status", self.host.status_text(next.status)),
                            ("windows", next.windows.len().to_string().as_str()),
                        ],
                    );
                    all[provider.index()] = next;
                    changed = true;
                }
            }
            if !only_claude {
                changed |= self.poll_profiles(now, &mut profile_trackers);
            }
            if changed {
                self.host.changed();
            }
            due = 0;
            match self.pause(polled_account) {
                Pause::Stopped => return,
                Pause::Due(span) => {
                    only_claude = false;
                    due = span;
                }
                Pause::Refresh => only_claude = false,
                Pause::Claude => only_claude = true,
            }
        }
    }

    fn set_claude_source(&self, source: &'static str) {
        *lock(&self.claude_source) = (source, "");
    }

    fn source_for(
        &self,
        provider: Provider,
        fallback: &'static str,
    ) -> (&'static str, &'static str) {
        if provider == Provider::Claude {
            *lock(&self.claude_source)
        } else {
            (fallback, "")
        }
    }

    fn log_refresh(
        &self,
        provider: Provider,
        (source, detail): (&str, &str),
        result: &str,
        seconds: u64,
        (wait, due): (u64, u64),
    ) {
        self.host.log(
            "usage_refresh",
            &[
                ("provider", provider.name()),
                ("source", source),
                ("detail", detail),
                ("result", result),
                ("seconds", seconds.to_string().as_str()),
                ("wait", wait.to_string().as_str()),
                ("due", due.to_string().as_str()),
            ],
        );
    }

    fn data_path(&self, name: &str) -> Option<PathBuf> {
        Some(self.host.state_dir()?.join(name))
    }

    fn write_file(&self, path: &Path, text: &str) {
        if let Some(dir) = path.parent()
            && let Err(error) = std::fs::create_dir_all(dir)
        {
            self.host.log(
                "usage_cache",
                &[("result", "no_dir"), ("reason", &error.to_string())],
            );
        }
        if let Err(error) = rightkit_fs::atomic_write(path, text.as_bytes()) {
            self.host.log(
                "usage_cache",
                &[("result", "not_written"), ("reason", &error.to_string())],
            );
        }
    }

    fn save_backoff(&self, until: [u64; 2]) {
        if let Some(path) = self.data_path(self.config.backoff_file) {
            self.write_file(&path, &format!("claude={}\ncodex={}\n", until[0], until[1]));
        }
    }

    fn load_backoff(&self, now: u64) -> [u64; 2] {
        let mut until = [0u64; 2];
        let Some(text) = self
            .data_path(self.config.backoff_file)
            .and_then(|p| std::fs::read_to_string(p).ok())
        else {
            return until;
        };
        for line in text.lines().take(4) {
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            let Ok(value) = value.trim().parse::<u64>() else {
                continue;
            };
            let value = if value > now + SERVER_BACKOFF_CEILING_SECONDS {
                0
            } else {
                value
            };
            match name.trim() {
                "claude" => until[0] = value,
                "codex" => until[1] = value,
                _ => {}
            }
        }
        until
    }

    fn save_last_codex(&self, reading: &Usage) {
        let (Some(path), Some(updated)) =
            (self.data_path(self.config.last_codex_file), reading.updated)
        else {
            return;
        };
        let mut out = format!("{{\"schema\":1,\"updated\":{updated},\"plan\":");
        match &reading.plan {
            Some(plan) => json_str(&mut out, plan),
            None => out.push_str("null"),
        }
        out.push_str(",\"windows\":[");
        for (index, w) in reading.windows.iter().filter(|w| !w.unknown).enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str("{\"key\":");
            json_str(&mut out, &w.key);
            out.push_str(",\"group\":");
            match &w.group {
                Some(group) => json_str(&mut out, group),
                None => out.push_str("null"),
            }
            out.push_str(",\"label\":");
            json_str(&mut out, &w.label);
            out.push_str(&format!(",\"fraction\":{}", f64::from(w.fraction)));
            if let Some(length) = w.length {
                out.push_str(&format!(",\"lengthSeconds\":{length}"));
            }
            if let Some(at) = w.resets_at {
                out.push_str(&format!(",\"resetsAt\":{at}"));
            }
            out.push('}');
        }
        out.push_str("]}\n");
        self.write_file(&path, &out);
    }

    fn load_last_codex(&self, now: u64) -> Option<Usage> {
        let path = self.data_path(self.config.last_codex_file)?;
        let bytes = desktop_app::read_bounded(&path, SAVED_MAX_BYTES as u64)?;
        let root = json::parse(&bytes, SAVED_MAX_BYTES)?;
        let updated = root.get("updated").and_then(Value::as_f64)? as u64;
        let windows: Vec<LimitWindow> = root
            .get("windows")?
            .as_array()?
            .iter()
            .filter_map(|w| {
                let resets_at = w
                    .get("resetsAt")
                    .and_then(Value::as_f64)
                    .map(|at| at as u64);
                if resets_at.is_some_and(|at| at <= now) {
                    return None;
                }
                let label = w.get("label")?.as_str()?.to_string();
                let length = match w.get("lengthSeconds").and_then(Value::as_f64) {
                    Some(seconds) => Some(seconds as u64),
                    None => english_length(&label),
                };
                Some(LimitWindow {
                    unknown: false,
                    length,
                    key: w.get("key")?.as_str()?.to_string(),
                    group: w.get("group").and_then(Value::as_str).map(str::to_string),
                    label,
                    fraction: (w.get("fraction")?.as_f64()? as f32).clamp(0.0, 1.0),
                    resets_at,
                })
            })
            .collect();
        if windows.is_empty() {
            return None;
        }
        Some(Usage {
            status: Status::Waiting,
            plan: root.get("plan").and_then(Value::as_str).map(str::to_string),
            windows,
            updated: Some(updated),
            ..Usage::waiting()
        })
    }

    fn saved_readings(&self, now: u64) -> (Option<(String, Usage)>, Option<Usage>) {
        let cli = self.claude_cli_account();
        let desktop_account = self.desktop_account();
        let tracked = desktop_account.or_else(|| cli.id.clone());
        let claude = tracked
            .as_deref()
            .and_then(|id| self.host.last_reading(id, now).map(|saved| (id, saved)));
        let claude = claude.map(|(id, saved)| {
            let reading = Usage {
                status: Status::Waiting,
                plan: saved.plan,
                windows: saved.windows,
                updated: Some(saved.captured_at),
                account: (cli.id.as_deref() != Some(id)).then(|| self.host.account_label(id)),
                ..Usage::waiting()
            };
            (id.to_owned(), reading)
        });
        (claude, self.load_last_codex(now))
    }

    /// Shows the saved readings without starting the poll loop.
    pub fn restore_saved_readings(&self) {
        let (claude, codex) = self.saved_readings(now_secs());
        *lock(&self.usage) = [
            claude.map_or_else(Usage::waiting, |(_, reading)| reading),
            codex.unwrap_or_else(Usage::waiting),
        ];
    }

    fn restore(&self, trackers: &mut [Tracker; 2]) -> [u64; 2] {
        let now = now_secs();
        let until = self.load_backoff(now);
        for (tracker, saved) in trackers.iter_mut().zip(until) {
            if saved > now {
                tracker.backoff_until = saved;
                tracker.consecutive_rate_limits = 1;
            }
        }
        let (claude, codex) = self.saved_readings(now);
        let mut all = lock(&self.usage);
        if let Some((id, reading)) = claude {
            all[0] = reading;
            trackers[0].account = Some(id);
            trackers[0].account_seen = true;
        }
        if let Some(reading) = codex {
            all[1] = reading;
        }
        drop(all);
        self.host.changed();
        until
    }

    fn apply_outcome(
        &self,
        provider: Provider,
        tracker: &mut Tracker,
        outcome: Outcome,
        now: u64,
    ) -> Usage {
        let changed = std::mem::take(&mut tracker.account_changed);
        let previous = if changed {
            Usage::waiting()
        } else {
            lock(&self.usage)[provider.index()].clone()
        };
        let read = !matches!(outcome, Outcome::Failed(_) | Outcome::NoReading { .. });
        let mut next = self.fold_outcome(provider, previous, tracker, outcome, now);
        if read {
            next.source = self.source_for(provider, "").0;
        }
        next
    }

    fn fold_outcome(
        &self,
        provider: Provider,
        previous: Usage,
        tracker: &mut Tracker,
        outcome: Outcome,
        now: u64,
    ) -> Usage {
        match outcome {
            Outcome::Fresh {
                windows,
                plan,
                updated,
                account,
                endpoint,
                extras,
            } => {
                if endpoint {
                    tracker.consecutive_rate_limits = 0;
                    tracker.backoff_until = 0;
                }
                let block = block_of(self.host, &windows);
                Usage {
                    status: Status::Ok,
                    plan: if endpoint {
                        plan
                    } else {
                        plan.or(previous.plan)
                    },
                    windows,
                    updated: Some(updated),
                    block,
                    account,
                    extras,
                    source: previous.source,
                }
            }
            Outcome::Aged {
                windows,
                updated,
                account,
                resets,
            } => Usage {
                status: Status::NoReading,
                plan: previous.plan,
                windows,
                updated: Some(updated),
                block: None,
                account: Some(account),
                extras: Extras {
                    resets,
                    ..Extras::default()
                },
                source: previous.source,
            },
            Outcome::Held {
                status,
                windows,
                updated,
                resets,
            } => Usage {
                status,
                plan: previous.plan,
                windows,
                updated: Some(updated),
                block: None,
                account: previous.account,
                extras: Extras {
                    resets: resets.or(previous.extras.resets),
                    ..previous.extras
                },
                source: previous.source,
            },
            Outcome::NoReading { account } => Usage {
                status: Status::NoReading,
                plan: None,
                windows: Vec::new(),
                updated: None,
                block: None,
                account: Some(account),
                extras: Extras::default(),
                source: "",
            },
            Outcome::Failed(status) => {
                if status == Status::RateLimited && now >= tracker.backoff_until {
                    self.start_backoff(tracker, now);
                }
                Usage {
                    status,
                    plan: previous.plan,
                    windows: if provider == Provider::Claude {
                        unknown_past_reset(previous.windows, now)
                    } else {
                        previous
                            .windows
                            .into_iter()
                            .filter(|w| w.resets_at.is_none_or(|reset| reset > now))
                            .collect()
                    },
                    updated: previous.updated,
                    block: None,
                    account: previous.account,
                    extras: previous.extras,
                    source: previous.source,
                }
            }
        }
    }

    fn start_backoff(&self, tracker: &mut Tracker, now: u64) {
        tracker.consecutive_rate_limits = tracker.consecutive_rate_limits.saturating_add(1);
        let server = self.server_retry.swap(0, Ordering::Relaxed);
        let delay = backoff_seconds(tracker.consecutive_rate_limits)
            .max(server.min(SERVER_BACKOFF_CEILING_SECONDS));
        tracker.backoff_until = now + delay;
    }

    fn claude_cli_account(&self) -> CliAccount {
        let dir = rightkit_env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(home);
        let found = dir.and_then(|dir| self.oauth_account(&dir.join(".claude.json")));
        let Some(root) = found else {
            return CliAccount::default();
        };
        let id = root
            .get("accountUuid")
            .and_then(Value::as_str)
            .map(|id| id.trim().to_ascii_lowercase())
            .filter(|id| is_account_id(id));
        let named_plan = sources::config_plan(&root);
        let organization = root.get("organizationType").and_then(Value::as_str);
        if let (Some(organization), Some(plan)) = (organization, sources::claude_login_plan())
            && plans_differ(organization, &plan)
        {
            return CliAccount {
                named: id,
                named_plan,
                mismatch: Some(capitalize(&plan)),
                ..CliAccount::default()
            };
        }
        let email = root
            .get("emailAddress")
            .and_then(Value::as_str)
            .map(|email| email.trim().to_string())
            .filter(|email| !email.is_empty());
        CliAccount {
            named: id.clone(),
            named_plan,
            id,
            email,
            mismatch: None,
        }
    }

    fn poll_claude(&self, now: u64, tracker: &mut Tracker) -> Option<Outcome> {
        let cli = self.claude_cli_account();
        let mut outcome = self.poll_claude_for(now, tracker, &cli)?;
        if let Outcome::Fresh {
            plan,
            endpoint: false,
            ..
        } = &mut outcome
            && plan.is_none()
            && tracker.account.is_some()
            && tracker.account == cli.named
        {
            *plan = cli.named_plan.clone();
        }
        if let Outcome::Fresh {
            windows,
            plan,
            updated,
            ..
        } = &outcome
            && let Some(id) = tracker.account.as_deref()
        {
            let email = if cli.id.as_deref() == Some(id) {
                cli.email.as_deref()
            } else {
                None
            };
            self.host
                .record_reading(id, email, plan.as_deref(), windows, *updated);
        }
        self.note_accounts();
        Some(outcome)
    }

    fn poll_claude_for(
        &self,
        now: u64,
        tracker: &mut Tracker,
        cli: &CliAccount,
    ) -> Option<Outcome> {
        self.set_claude_source("none");
        self.set_claude_notice(None);
        let desktop_account = self.desktop_account();
        let tracked = desktop_account
            .clone()
            .or_else(|| cli.id.clone())
            .or_else(|| cli.mismatch.as_ref().and(cli.named.clone()));
        *lock(&self.claude_ids) = ClaudeIds {
            active: tracked.clone(),
            code: cli.id.clone(),
            email: cli.email.clone(),
        };
        if !tracker.account_seen || tracker.account != tracked {
            tracker.account_since = if tracker.account_seen { now } else { 0 };
            tracker.account_seen = true;
            tracker.account = tracked;
            tracker.account_changed = true;
        }
        if let Some(id) = desktop_account.as_deref()
            && cli.id.as_deref() != Some(id)
        {
            self.set_claude_source("desktop_cache");
            if let Some(login) = cli.mismatch.as_deref() {
                self.set_mismatch(Some(login), cli.named_plan.as_deref());
            }
            return Some(self.desktop_only(id, now, tracker));
        }
        if let Some(login) = cli.mismatch.as_deref()
            && let Some(id) = cli.named.as_deref()
        {
            self.set_claude_source("desktop_cache");
            self.set_mismatch(Some(login), cli.named_plan.as_deref());
            return Some(self.desktop_only(id, now, tracker));
        }
        if now < tracker.backoff_until {
            if let Some(id) = desktop_account.as_deref()
                && let Some(cached) = self.desktop_cache_outcome(id, now, tracker)
            {
                self.set_claude_source("desktop_cache");
                return Some(cached);
            }
            self.set_claude_source("backoff");
            return tracker
                .account_changed
                .then_some(Outcome::Failed(Status::RateLimited));
        }
        if let Some(id) = desktop_account.as_deref()
            && let Some(cached) = self.desktop_cache_outcome(id, now, tracker)
        {
            self.set_claude_source("desktop_cache");
            return Some(cached);
        }
        self.set_claude_source("endpoint");
        let mut outcome = self.endpoint_outcome(sources::claude_login(now), now);
        if matches!(outcome, Outcome::Failed(Status::RateLimited)) {
            self.start_backoff(tracker, now);
        }
        if let Some(id) = desktop_account.as_deref()
            && let Outcome::Failed(status) = outcome
            && matches!(
                status,
                Status::Expired
                    | Status::SignIn
                    | Status::Unavailable
                    | Status::Offline
                    | Status::RateLimited
            )
            && let Some(held) = self.desktop_cache_held(id, now, tracker, status)
        {
            self.set_claude_source("desktop_cache");
            outcome = held;
        }
        if matches!(
            outcome,
            Outcome::Failed(
                Status::Expired
                    | Status::SignIn
                    | Status::Unavailable
                    | Status::Offline
                    | Status::AccessDenied
                    | Status::RateLimited
            )
        ) && let Some(reading) = self.claude_usage_cli(now, None)
        {
            self.set_claude_source("claude_cli");
            outcome = reading;
        }
        if let Outcome::Fresh { windows, plan, .. } = &outcome
            && let Some(id) = desktop_account.as_deref().or(cli.named.as_deref())
            && let Ok(reading) = self.desktop_reading(id, now, tracker.account_since)
            && weekly_differs(weeklies(windows), weeklies(&reading.windows), now) == Some(true)
        {
            let login = plan
                .clone()
                .or_else(|| sources::claude_login_plan().map(|plan| capitalize(&plan)));
            self.set_mismatch(login.as_deref(), cli.named_plan.as_deref());
            self.set_claude_source("desktop_cache");
            return Some(self.desktop_only(id, now, tracker));
        }
        Some(outcome)
    }

    fn set_mismatch(&self, login: Option<&str>, desktop: Option<&str>) {
        self.set_claude_notice(Some(self.host.mismatch_notice(Mismatch { login, desktop })));
    }

    fn desktop_cache_held(
        &self,
        id: &str,
        now: u64,
        tracker: &Tracker,
        status: Status,
    ) -> Option<Outcome> {
        let reading = self.desktop_reading(id, now, tracker.account_since).ok()?;
        let windows = unknown_past_reset(reading.windows, now);
        if windows.iter().all(|w| w.unknown) {
            return None;
        }
        Some(Outcome::Held {
            status,
            windows,
            updated: reading.captured.min(now),
            resets: reading.resets,
        })
    }

    fn desktop_cache_outcome(&self, id: &str, now: u64, tracker: &Tracker) -> Option<Outcome> {
        let reading = self
            .desktop_reading(id, now, tracker.account_since)
            .ok()
            .filter(|reading| !reading.aged)?;
        Some(Outcome::Fresh {
            windows: reading.windows,
            plan: None,
            updated: reading.captured.min(now),
            account: None,
            endpoint: false,
            extras: Extras {
                resets: reading.resets,
                ..Extras::default()
            },
        })
    }

    fn desktop_only(&self, id: &str, now: u64, tracker: &mut Tracker) -> Outcome {
        let account = self.host.account_label(id);
        match self.desktop_reading(id, now, tracker.account_since) {
            Ok(reading) if reading.aged => {
                tracker.note = "";
                Outcome::Aged {
                    windows: reading.windows,
                    updated: reading.captured.min(now),
                    account,
                    resets: reading.resets,
                }
            }
            Ok(reading) => {
                tracker.note = "";
                Outcome::Fresh {
                    windows: reading.windows,
                    plan: None,
                    updated: reading.captured.min(now),
                    account: Some(account),
                    endpoint: false,
                    extras: Extras {
                        resets: reading.resets,
                        ..Extras::default()
                    },
                }
            }
            Err(why) => {
                self.set_claude_source("desktop_cache");
                lock(&self.claude_source).1 = why;
                if tracker.note != why {
                    tracker.note = why;
                    self.host.log("claude_desktop_cache", &[("result", why)]);
                }
                Outcome::NoReading { account }
            }
        }
    }

    fn endpoint_outcome(&self, login: Result<sources::ClaudeLogin, Status>, now: u64) -> Outcome {
        let login = match login {
            Ok(login) => login,
            Err(status) => return Outcome::Failed(status),
        };
        let bearer = format!("Bearer {}", login.token);
        let response = https_get(
            self.config.user_agent,
            "api.anthropic.com",
            "/api/oauth/usage?cedar_ember=1",
            &[
                ("Authorization", bearer.as_str()),
                ("anthropic-beta", "oauth-2025-04-20"),
                ("Accept", "application/json"),
            ],
            REQUEST_TIMEOUT,
        );
        let mut resets = None;
        match self.classify(response, |root| {
            resets = claude_reset_credits(root, now);
            claude_windows(self.host, root)
        }) {
            Ok(windows) => Outcome::Fresh {
                windows,
                plan: login.plan,
                updated: now,
                account: None,
                endpoint: true,
                extras: Extras {
                    resets,
                    ..Extras::default()
                },
            },
            Err(status) => Outcome::Failed(status),
        }
    }

    fn classify(
        &self,
        response: Result<rightkit_http::client::Response, rightkit_http::HttpError>,
        windows: impl FnOnce(&Value) -> Vec<LimitWindow>,
    ) -> Result<Vec<LimitWindow>, Status> {
        let mut retry_after = 0;
        let result = sources::classify(response, &mut retry_after, windows);
        if result == Err(Status::RateLimited) {
            self.server_retry.store(retry_after, Ordering::Relaxed);
        }
        result
    }

    fn claude_usage_cli(&self, now: u64, profile: Option<&Path>) -> Option<Outcome> {
        let scratch = self.data_path(self.config.scratch_folder)?;
        let text = sources::claude_usage_text(&scratch, profile, &|event, fields| {
            self.host.log(event, fields)
        })?;
        let windows = worded(
            self.host,
            parse_cli_usage(&text, now, &sources::local_to_unix),
        );
        if !windows.iter().any(|w| w.key == "session") {
            self.host
                .log("claude_usage_cli", &[("result", "unreadable")]);
            return None;
        }
        Some(Outcome::Fresh {
            windows,
            plan: sources::cli_plan(&text),
            updated: now,
            account: None,
            endpoint: false,
            extras: Extras::default(),
        })
    }

    fn poll_codex(&self, now: u64) -> Outcome {
        let login =
            match sources::codex_tokens().and_then(|tokens| sources::codex_login(tokens, now)) {
                Ok(login) => login,
                Err(status) => {
                    *lock(&self.codex_email) = None;
                    return Outcome::Failed(status);
                }
            };
        *lock(&self.codex_email) = login.email.clone();
        let bearer = format!("Bearer {}", login.token);
        let response = https_get(
            self.config.user_agent,
            "chatgpt.com",
            "/backend-api/wham/usage",
            &[
                ("Authorization", bearer.as_str()),
                ("ChatGPT-Account-Id", login.account.as_str()),
                ("Accept", "application/json"),
            ],
            REQUEST_TIMEOUT,
        );
        let mut plan = None;
        let mut extras = Extras {
            credits: None,
            plan_until: login.plan_until,
            resets: None,
        };
        let result = self.classify(response, |root| {
            plan = root
                .get("plan_type")
                .and_then(Value::as_str)
                .map(capitalize);
            extras.credits = codex_credits_text(self.host, root);
            codex_windows(self.host, root, now)
        });
        match result {
            Ok(windows) => {
                extras.resets = self.codex_reset_credits(&login, &bearer, now);
                Outcome::Fresh {
                    windows,
                    plan: plan.or(login.plan),
                    updated: now,
                    account: None,
                    endpoint: true,
                    extras,
                }
            }
            Err(status) => Outcome::Failed(status),
        }
    }

    fn codex_reset_credits(
        &self,
        login: &CodexLogin,
        bearer: &str,
        now: u64,
    ) -> Option<ResetCredits> {
        let response = https_get(
            self.config.user_agent,
            "chatgpt.com",
            "/backend-api/wham/rate-limit-reset-credits",
            &[
                ("Authorization", bearer),
                ("ChatGPT-Account-Id", login.account.as_str()),
                ("Accept", "application/json"),
                ("OpenAI-Beta", "codex-1"),
            ],
            REQUEST_TIMEOUT,
        )
        .ok()?;
        if !(200..300).contains(&response.status) {
            return None;
        }
        let root = json::parse(&response.body, RESPONSE_MAX_BYTES)?;
        Some(codex_resets(&root, now))
    }
}

#[cfg(test)]
mod session_tests {
    use super::{AgentSession, SessionState};

    #[test]
    fn waiting_for_the_owner_outranks_working() {
        let mut session = AgentSession {
            name: "a".to_string(),
            working: false,
            waiting: false,
            process: None,
        };
        assert_eq!(session.state(), SessionState::Idle);
        session.working = true;
        assert_eq!(session.state(), SessionState::Working);
        session.waiting = true;
        assert_eq!(session.state(), SessionState::Waiting);
        session.working = false;
        assert_eq!(session.state(), SessionState::Waiting);
    }
}

#[cfg(test)]
mod schedule_tests {
    use super::timed_poll_due;

    #[test]
    fn a_timed_poll_waits_its_span_and_never_comes_when_switched_off() {
        assert!(!timed_poll_due(159, 100, 60, true));
        assert!(timed_poll_due(160, 100, 60, true));
        assert!(!timed_poll_due(u64::MAX, 100, 60, false));
    }
}
