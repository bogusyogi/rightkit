//! Watches the CLI session folder, Claude Desktop's session records and its config file, and says
//! when to remember the running chats, mirror them or handle an account switch. The host runs the
//! commands and reads Desktop.

use crate::claude_chats::AccountWatch;
use crate::claude_chats::run_account_switch;
use crate::claude_chats::touches_account;
use rightkit_file_watch::FolderChanges;
use rightkit_file_watch::debounce;
use rightkit_file_watch::watch_folder;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::Duration;

/// What the watcher asks of its host.
pub trait ClaudeWatchHost: Sync {
    /// The chat-remember setting.
    fn remember_on(&self) -> bool;
    /// The chat-mirror setting; it governs the per-change runs only.
    fn mirror_on(&self) -> bool;
    fn remember(&self);
    fn mirror(&self);
    fn reopen(&self);
    fn desktop_data_dir(&self) -> Option<PathBuf>;
    fn signed_in_account(&self) -> Option<String>;
    fn log(&self, fields: &[(&str, &str)]);
}

/// The names of the watcher's threads.
#[derive(Clone, Copy, Debug)]
pub struct WatchThreads {
    pub remember: &'static str,
    pub mirror: &'static str,
    pub chats: &'static str,
    pub records: &'static str,
    pub account: &'static str,
    pub account_changed: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct WatchConfig {
    pub threads: WatchThreads,
    /// A change runs its command once changes have been quiet this long.
    pub quiet: Duration,
    /// The longest continuous changes hold a command back.
    pub max_hold: Duration,
    /// How often a folder that cannot be watched is tried again.
    pub missing_retry: Duration,
    /// How long Desktop is given after an account switch.
    pub settle: Duration,
}

/// Starts the watches for the life of the process.
pub fn start<H: ClaudeWatchHost + 'static>(host: &'static H, config: WatchConfig) {
    let threads = config.threads;
    let remember = debounced(host, &config, threads.remember, move || {
        if host.remember_on() {
            host.remember();
        }
    });
    let mirror = debounced(host, &config, threads.mirror, move || {
        if host.mirror_on() {
            host.mirror();
        }
    });
    poke(host, &remember);
    poke(host, &mirror);

    let home = rightkit_env::var_os("USERPROFILE").map(PathBuf::from);
    if let Some(sessions) = rightkit_ai_accounts::cli_accounts::cli_sessions_dir(home.as_deref()) {
        let names = FolderChanges {
            subtree: false,
            names: true,
            writes: false,
        };
        watch(host, &config, threads.chats, sessions, names, move |_| {
            poke(host, &remember);
        });
    }
    let Some(data) = host.desktop_data_dir() else {
        return;
    };
    let records = FolderChanges {
        subtree: true,
        names: true,
        writes: true,
    };
    watch(
        host,
        &config,
        threads.records,
        data.join("claude-code-sessions"),
        records,
        move |names| {
            if !host.mirror_on() {
                return;
            }
            if names.is_empty() || touches_account(names, host.signed_in_account().as_deref()) {
                poke(host, &mirror);
            }
        },
    );
    let last_account = AccountWatch::new(host.signed_in_account());
    let top_level = FolderChanges {
        subtree: false,
        names: true,
        writes: true,
    };
    let (settle, switch_thread) = (config.settle, threads.account_changed);
    watch(
        host,
        &config,
        threads.account,
        data,
        top_level,
        move |names| {
            if !names.is_empty() && !names.iter().any(|n| n.eq_ignore_ascii_case("config.json")) {
                return;
            }
            if last_account.observe(host.signed_in_account()) {
                host.log(&[("account", "changed")]);
                account_changed(host, switch_thread, settle);
            }
        },
    );
}

pub fn poke<H: ClaudeWatchHost>(host: &H, sender: &Sender<()>) {
    if sender.send(()).is_err() {
        host.log(&[("signal", "runner_gone")]);
    }
}

pub fn account_changed<H: ClaudeWatchHost + 'static>(
    host: &'static H,
    thread: &str,
    settle: Duration,
) {
    let spawned = std::thread::Builder::new()
        .name(thread.into())
        .spawn(move || {
            run_account_switch(
                settle,
                || host.remember_on(),
                || host.mirror(),
                || host.reopen(),
            );
        });
    if let Err(error) = spawned {
        host.log(&[("thread", "account_changed"), ("error", &error.to_string())]);
    }
}

pub fn debounced<H: ClaudeWatchHost>(
    host: &H,
    config: &WatchConfig,
    name: &str,
    run: impl Fn() + Send + 'static,
) -> Sender<()> {
    let (tx, spawned) = debounce(name, config.quiet, config.max_hold, run);
    report(host, name, spawned);
    tx
}

pub fn watch<H: ClaudeWatchHost>(
    host: &H,
    config: &WatchConfig,
    name: &str,
    dir: PathBuf,
    changes: FolderChanges,
    on_change: impl Fn(&[String]) + Send + 'static,
) {
    let (_watch, spawned) = watch_folder(name, dir, changes, config.missing_retry, on_change);
    report(host, name, spawned);
}

pub fn report<H: ClaudeWatchHost>(host: &H, name: &str, spawned: std::io::Result<()>) {
    if let Err(error) = spawned {
        host.log(&[("thread", name), ("error", &error.to_string())]);
    }
}
