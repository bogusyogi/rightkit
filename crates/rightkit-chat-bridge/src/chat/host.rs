//! The hub's host loops inside a resident service: start and stop from the chat policy, the
//! session-folder watch, the two-second tick, the control-request reader with stall replacement
//! and panic containment, and the status object. The host supplies [`HostHooks`].

use super::Store;
use super::deliver_claude;
use super::hub;
use super::roster;
use super::store::SWITCHES;
use super::store::Switch;
use rightkit_wait::Replaceable;
use rightkit_wait::Wake;
use rightkit_wait::Watch;
use serde_json::Value;
use serde_json::json;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

/// What the loops ask of their host.
pub trait HostHooks: Send + Sync + 'static {
    fn computer_name(&self) -> String;
    /// Why this process may not run the hub now (another one holds the engine claim).
    fn blocked(&self) -> Option<String>;
    /// An error line for the host's log.
    fn error(&self, event: &str, fields: Value);
    /// A plain timing line.
    fn line(&self, text: &str);
    /// The status object changed.
    fn changed(&self);
    /// The folders of the chats open on this computer.
    fn note_folders(&self, folders: &[String]);
    /// Run `job` on a named thread; false when none could be started.
    fn spawn(&self, name: &str, job: Box<dyn FnOnce() + Send>) -> bool;
    /// The host's control-request signal is being watched, so the reader may wait longer.
    fn listening(&self) -> bool;
}

const CONTROL_WATCH: Watch = Watch {
    stall: Duration::from_secs(30),
    most: 2,
    pause: rightkit_wait::named("share start_control pause"),
    full: rightkit_wait::named("share start_control full"),
    full_pause: Duration::from_secs(5),
};

const CONTROL_STAGES: [&str; 4] = [
    "open the store",
    "read the requests",
    "write the reader beat",
    "hand requests to their handlers",
];

/// The loops. One per process: its methods take `&'static self` because they start threads.
pub struct Host<H: HostHooks> {
    hooks: H,
    enabled: AtomicBool,
    active: AtomicBool,
    chat_wake: Wake,
    control_wake: Wake,
    control: Replaceable,
    syncing: Mutex<()>,
}

impl<H: HostHooks> Host<H> {
    pub const fn new(hooks: H) -> Self {
        Host {
            hooks,
            enabled: AtomicBool::new(true),
            active: AtomicBool::new(false),
            chat_wake: Wake::new(),
            control_wake: Wake::new(),
            control: Replaceable::new(),
            syncing: Mutex::new(()),
        }
    }

    /// The control-request signal fired.
    pub fn control_requested(&self) {
        self.control_wake.notify();
    }

    /// Read the policy and start the hub if it is on, before the host serves anything.
    pub fn start(&'static self) {
        let begun = Instant::now();
        self.load();
        self.sync();
        self.hooks.line(&format!(
            "chat start: before the app is built, {} ms",
            begun.elapsed().as_millis()
        ));
    }

    fn core_policy(&self) -> Option<bool> {
        Store::open_default().ok().map(|s| s.chat_enabled())
    }

    fn write_policy<E: std::fmt::Display>(
        &self,
        name: &str,
        write: impl FnOnce(&Store) -> Result<(), E>,
    ) -> Result<(), String> {
        let result = Store::open_default()
            .map_err(|e| e.to_string())
            .and_then(|store| write(&store).map_err(|e| e.to_string()));
        if let Err(error) = &result {
            self.hooks.error(
                "chat.policy.write_failed",
                json!({ "setting": name, "error": error }),
            );
        }
        result
    }

    fn set_core_policy(&self, on: bool) -> Result<(), String> {
        self.write_policy("set_chat_enabled", |store| store.set_chat_enabled(on))
    }

    pub fn load(&self) {
        self.enabled
            .store(self.core_policy().unwrap_or(true), Ordering::Relaxed);
    }

    pub fn set_enabled(&self, on: bool) -> Result<(), String> {
        let result = self.set_core_policy(on);
        if result.is_ok() {
            self.enabled.store(on, Ordering::Relaxed);
        }
        self.hooks.changed();
        result
    }

    pub fn set_claude_hook_delivery_mode(&self, mode: &str) -> Result<(), String> {
        let store = Store::open_default().map_err(|e| e.to_string())?;
        store
            .set_claude_hook_delivery_mode(mode)
            .map_err(|e| e.to_string())?;
        self.hooks.changed();
        Ok(())
    }

    /// Turn the chat switch `key` on or off. Chat itself has [`Host::set_enabled`].
    pub fn set_switch(&self, key: &str, on: bool) -> Result<(), String> {
        let switch = Switch::of(key).ok_or_else(|| format!("{key} is not a chat switch"))?;
        let result = self.write_policy(switch.setter, |store| (switch.write)(store, on));
        self.hooks.changed();
        result
    }

    pub fn sync(&'static self) {
        let _guard = match self.syncing.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return,
        };
        if let Some(on) = self.core_policy()
            && on != self.enabled.swap(on, Ordering::Relaxed)
        {
            self.hooks.changed();
        }
        let want = self.enabled.load(Ordering::Relaxed) && self.hooks.blocked().is_none();
        let have = self.active.load(Ordering::Relaxed);
        if want && !have {
            let begun = Instant::now();
            let name = self.hooks.computer_name();
            let named = begun.elapsed().as_millis();
            hub::start(&name);
            self.hooks.line(&format!(
                "chat start: computer name {named} ms, hub registered {} ms",
                begun.elapsed().as_millis()
            ));
            hub::open_replies();
            self.active.store(true, Ordering::Relaxed);
            self.chat_wake.notify();
            self.hooks.changed();
        } else if !want && have {
            hub::stop_with_replies();
            self.active.store(false, Ordering::Relaxed);
            self.hooks.changed();
        }
    }

    fn watch_desktop_chats() {
        use rightkit_file_watch::{TypedOptions, TypedWatcher, WatchEvent};
        use std::sync::mpsc::RecvTimeoutError;
        loop {
            let sessions: Vec<TypedWatcher> = deliver_claude::sessions_dirs()
                .into_iter()
                .filter(|(dir, _)| dir.is_dir())
                .filter_map(|(dir, _)| TypedWatcher::watch_with(dir, TypedOptions::new()).ok())
                .collect();
            hub::set_sessions_watched(!sessions.is_empty());
            let watchers: Vec<TypedWatcher> = deliver_claude::desktop_chat_roots()
                .into_iter()
                .map(|(root, _, _)| root.join("claude-code-sessions"))
                .filter(|dir| dir.is_dir())
                .filter_map(|dir| TypedWatcher::watch_with(dir, TypedOptions::new()).ok())
                .collect();
            if watchers.is_empty() && sessions.is_empty() {
                roster::set_desktop_watched(false);
                rightkit_wait::named("share watch_desktop_chats pause")
                    .settle(Duration::from_secs(60));
                continue;
            }
            roster::mark_desktop_dirty();
            roster::set_desktop_watched(!watchers.is_empty());
            hub::sessions_changed();
            let until = Instant::now() + Duration::from_secs(600);
            std::thread::scope(|scope| {
                for watcher in sessions {
                    scope.spawn(move || {
                        loop {
                            match watcher
                                .recv_timeout(until.saturating_duration_since(Instant::now()))
                            {
                                Ok(_) => hub::sessions_changed(),
                                Err(RecvTimeoutError::Timeout) => break,
                                Err(RecvTimeoutError::Disconnected) => {
                                    hub::set_sessions_watched(false);
                                    break;
                                }
                            }
                            if Instant::now() >= until {
                                break;
                            }
                        }
                    });
                }
                for watcher in watchers {
                    scope.spawn(move || {
                        loop {
                            match watcher
                                .recv_timeout(until.saturating_duration_since(Instant::now()))
                            {
                                Ok(WatchEvent::Modify(path)) => {
                                    roster::mark_desktop_path(&path, true)
                                }
                                Ok(WatchEvent::Create(path) | WatchEvent::Delete(path)) => {
                                    roster::mark_desktop_path(&path, false)
                                }
                                Ok(WatchEvent::Rename { from, to }) => {
                                    roster::mark_desktop_path(&from, false);
                                    roster::mark_desktop_path(&to, false);
                                }
                                Ok(_) => roster::mark_desktop_dirty(),
                                Err(RecvTimeoutError::Timeout) => break,
                                Err(RecvTimeoutError::Disconnected) => {
                                    roster::set_desktop_watched(false);
                                    break;
                                }
                            }
                            hub::sessions_changed();
                            if Instant::now() >= until {
                                break;
                            }
                        }
                    });
                }
            });
        }
    }

    pub fn start_tick(&'static self) {
        self.hooks
            .spawn("hub-chat-folder-watch", Box::new(Self::watch_desktop_chats));
        self.hooks.spawn(
            "hub-chat-tick",
            Box::new(move || {
                let mut seen: Option<u64> = None;
                loop {
                    if !self.active.load(Ordering::Relaxed) {
                        seen = None;
                        self.chat_wake.wait(Duration::from_secs(600));
                        continue;
                    }
                    rightkit_wait::named("share start_tick pause").settle(Duration::from_secs(2));
                    hub::tick(&self.hooks.computer_name());
                    let folders = hub::local_chat_folders();
                    self.hooks.note_folders(&folders);
                    let now = hub::status_fingerprint();
                    if seen != Some(now) {
                        seen = Some(now);
                        self.hooks.changed();
                    }
                }
            }),
        );
    }

    fn spawn_control_reader(&'static self, generation: u64) -> bool {
        self.hooks.spawn(
            "hub-chat-control",
            Box::new(move || self.run_control_reader(generation)),
        )
    }

    pub fn start_control(&'static self) {
        self.spawn_control_reader(self.control.first());
        self.hooks.spawn(
            "hub-chat-control-watch",
            Box::new(move || loop {
            let stuck = self.control.stuck(&CONTROL_WATCH);
            let stage = CONTROL_STAGES
                .get(stuck.stage)
                .copied()
                .unwrap_or("an unknown step");
            let error = format!(
                "request reader made no progress for {} s ({stage}); restarted",
                stuck.idle.as_secs()
            );
            self.hooks.error(
                "service.failed",
                json!({"thread": "hub-chat-control", "error": error, "generation": stuck.generation}),
            );
            self.spawn_control_reader(stuck.generation);
        }),
        );
    }

    fn run_control_reader(&'static self, generation: u64) {
        let _alive = self.control.enter();
        let reader = ControlReader {
            host: self,
            generation,
        };
        let mut store: Option<Store> = None;
        loop {
            if !self.control.current(generation) {
                return;
            }
            self.control.note(0);
            let pass = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                hub::control_pass(&reader, &mut store)
            }));
            let failure = match pass {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error.to_string()),
                Err(_) => Some("panic in pass".to_string()),
            };
            if let Some(error) = failure {
                self.hooks.error(
                    "service.failed",
                    json!({"thread": "hub-chat-control", "error": error}),
                );
                store = None;
                rightkit_wait::named("share run_control_reader pause")
                    .settle(Duration::from_secs(1));
            }
            let every = if self.hooks.listening() { 5 } else { 1 };
            self.control_wake.wait(Duration::from_secs(every));
        }
    }

    pub fn state(&self) -> Value {
        let mut value = serde_json::to_value(hub::status()).unwrap_or(Value::Null);
        if !value.is_object() {
            value = json!({});
        }
        let mut empty = serde_json::Map::new();
        let object = value.as_object_mut().unwrap_or(&mut empty);
        object.insert(
            "enabled".into(),
            json!(self.enabled.load(Ordering::Relaxed)),
        );
        object.insert("active".into(), json!(self.active.load(Ordering::Relaxed)));
        object.insert("device".into(), json!(self.hooks.computer_name()));
        let store = Store::open_default().ok();
        let (hook, hook_mode) = store
            .as_ref()
            .map(|store| {
                (
                    store.claude_hook_delivery(),
                    store.claude_hook_delivery_mode(),
                )
            })
            .unwrap_or((false, "off"));
        object.insert("claudeHookDelivery".into(), json!(hook));
        object.insert("claudeHookDeliveryMode".into(), json!(hook_mode));
        for switch in &SWITCHES {
            if let Some((name, unopened)) = switch.status {
                let on = store.as_ref().map_or(unopened, switch.read);
                object.insert(name.into(), json!(on));
            }
        }
        object.insert(
            "codexHookTrouble".into(),
            json!(super::codex_health::hook_trouble()),
        );
        if let Some(error) = self.hooks.blocked() {
            object.insert("lastError".into(), json!(error));
        }
        value
    }
}

struct ControlReader<H: HostHooks> {
    host: &'static Host<H>,
    generation: u64,
}

impl<H: HostHooks> Clone for ControlReader<H> {
    fn clone(&self) -> Self {
        ControlReader {
            host: self.host,
            generation: self.generation,
        }
    }
}

impl<H: HostHooks> hub::ControlHost for ControlReader<H> {
    const HANDLER_FAILED: &'static str =
        "The hub failed while handling this request; nothing is known to have been sent.";

    fn active(&self) -> bool {
        self.host.active.load(Ordering::Relaxed)
    }

    fn current(&self) -> bool {
        self.host.control.current(self.generation)
    }

    fn stage(&self, step: usize) {
        self.host.control.note(step);
    }

    fn handler_panicked(&self) {
        self.host.hooks.error(
            "service.failed",
            json!({"thread": "hub-chat-request", "error": "panic in handler"}),
        );
    }

    fn replied(&self) {
        self.host.hooks.changed();
    }
}
