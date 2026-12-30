//! The sharing service's host side inside a resident process: the handed-over identity, start and
//! restart of the [`Service`], command files, the state file, the loop that drives them, and the
//! choice between paired-device and local-network sharing. The host supplies [`ShareHost`]: its
//! settings, wording, paths, names and logs.

mod commands;
mod lifecycle;
mod ops;
mod run;
mod state;

use crate::commands::{drain_json_dir, send_items, string_list};
use crate::handoff::{self, BundleFailure, EntryNames};
use crate::job_queue::{JobQueue, QueueHooks, Refused};
use crate::mesh::{self, Mesh, MeshHost};
use crate::mesh_host::{HostBase, LanSide};
use crate::{Config, Event, Service, Standing, Transfer, TrustState, ZeroizingIdentity};
use rightkit_wait::Wake;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub use run::SettingsSignal;

/// A sentence the host words.
pub enum Text<'a> {
    /// Also how a start that still lacks the identity is recognised.
    WaitingForIdentity,
    HandOverRefused(&'a dyn std::fmt::Display),
    HandOverUnfit(BundleFailure),
    IdentityLocked,
    SendQueueFull,
    SendWorkerDown,
    ChatFilesPairedOnly,
    NotRunning,
    NothingToSend,
    ChooseState,
}

/// The names the host's settings object uses.
#[derive(Clone, Copy)]
pub struct SettingKeys {
    pub enabled: &'static str,
    pub alias: &'static str,
    pub save_folder: &'static str,
}

/// The signal names between the service's process and its surfaces.
#[derive(Clone, Copy)]
pub struct Notifications {
    /// Posted after the state file is written.
    pub state: &'static str,
    /// A command file is waiting.
    pub command: &'static str,
    /// A chat control request is waiting.
    pub control: &'static str,
}

/// What the supervisor asks of its host. Logging, the security audit, thread starts, the state
/// folder and failed steps go through the router's [`MeshHost`].
pub trait ShareHost: Send + Sync + 'static {
    type Mesh: MeshHost;

    fn mesh(&self) -> &'static Mesh<Self::Mesh>;
    fn text(&self, text: Text<'_>) -> String;
    fn error_words(&self, error: &crate::Error) -> String;
    /// The part of `error_words` that says the port is taken.
    fn port_in_use_marker(&self) -> &'static str;
    /// The certificate and key entry names of the identity hand-over.
    fn identity_entries(&self) -> EntryNames<'static>;
    /// The sharing settings as one object, under [`ShareHost::setting_keys`].
    fn settings(&self) -> Value;
    fn setting_keys(&self) -> SettingKeys;
    /// The service configuration for this alias and save folder.
    fn config(&self, alias: String, save_dir: PathBuf) -> Config;
    fn home(&self) -> PathBuf;
    /// Send an event to the surface; dropped while there is none.
    fn emit(&self, event: &str, payload: Value);
    fn error(&self, event: &str, fields: Value);
    /// A plain timing line.
    fn line(&self, text: &str);
    /// A local-network transfer ended.
    fn finished(&self, transfer: &Transfer);
    /// The loop saw the settings change.
    fn settings_changed(&self);
    fn notifications(&self) -> Notifications;
    fn chat_load(&self);
    fn chat_sync(&self);
    /// Start the chat loops.
    fn chat_start(&self);
    fn chat_state(&self) -> Value;
    /// The control signal fired.
    fn control_requested(&self);
    /// Whether the host's own records let the local-network device with this certificate
    /// fingerprint send now. The service asks at every offer, before every file and while one
    /// arrives, so a device denied or removed is stopped at once. The default has no say.
    fn lan_standing(&self, fingerprint: &str) -> Standing {
        let _ = fingerprint;
        Standing::Clear
    }
}

/// The supervisor. One per process: its methods take `&'static self` because they start threads.
pub struct Supervisor<H: ShareHost> {
    host: H,
    wake: Wake,
    commands_fired: AtomicBool,
    settings_fired: AtomicBool,
    listening: AtomicBool,
    watcher: Mutex<Option<rightkit_signal::Watcher>>,
    service: Mutex<Option<Arc<Service>>>,
    running: Mutex<Option<Config>>,
    error: Mutex<Option<String>>,
    identity: Mutex<Option<Arc<ZeroizingIdentity>>>,
    identity_fired: AtomicBool,
    notice_slot: Mutex<Option<(u64, String)>>,
    notice_seq: AtomicU64,
    dirty: AtomicBool,
    requests: Mutex<VecDeque<(String, String)>>,
    /// Why each send that never got a transfer failed, by its request.
    failures: Mutex<VecDeque<(String, String)>>,
    repoints: Mutex<VecDeque<(String, String)>>,
    queue: OnceLock<JobQueue<commands::RoutePeer>>,
    written: Mutex<Option<(Vec<u8>, Instant)>>,
}

impl<H: ShareHost> Supervisor<H> {
    pub const fn new(host: H) -> Self {
        Supervisor {
            host,
            wake: Wake::new(),
            commands_fired: AtomicBool::new(false),
            settings_fired: AtomicBool::new(false),
            listening: AtomicBool::new(false),
            watcher: Mutex::new(None),
            service: Mutex::new(None),
            running: Mutex::new(None),
            error: Mutex::new(None),
            identity: Mutex::new(None),
            identity_fired: AtomicBool::new(false),
            notice_slot: Mutex::new(None),
            notice_seq: AtomicU64::new(0),
            dirty: AtomicBool::new(true),
            requests: Mutex::new(VecDeque::new()),
            failures: Mutex::new(VecDeque::new()),
            repoints: Mutex::new(VecDeque::new()),
            queue: OnceLock::new(),
            written: Mutex::new(None),
        }
    }

    fn mesh(&self) -> &'static Mesh<H::Mesh> {
        self.host.mesh()
    }

    /// The state changed: write it soon.
    pub fn changed(&self) {
        self.dirty.store(true, Ordering::Relaxed);
        self.wake.notify();
    }

    /// End the loop's wait now.
    pub fn wake(&self) {
        self.wake.notify();
    }

    /// A command-file or host signal is being listened for.
    pub fn listening(&self) -> bool {
        self.listening.load(Ordering::SeqCst)
    }

    fn state_dir(&self) -> PathBuf {
        self.mesh().host.state_dir()
    }

    fn emit<T: serde::Serialize>(&self, event: &str, payload: T) {
        match serde_json::to_value(payload) {
            Ok(value) => self.host.emit(event, value),
            Err(error) => self
                .mesh()
                .host
                .failed("share.event_failed", error.to_string()),
        }
    }

    /// A send that never got a transfer: its own request is told why, and the surfaces are told.
    fn send_failed(&self, request: &str, message: String) {
        if !request.is_empty()
            && let Ok(mut failures) = self.failures.lock()
        {
            failures.push_back((request.to_string(), message.clone()));
            while failures.len() > 32 {
                failures.pop_front();
            }
        }
        self.notice(message);
    }

    fn record_send_request(&self, request: &str, transfer: &str) {
        if request.is_empty() {
            return;
        }
        let mut transfer = transfer.to_string();
        let repoints = self
            .repoints
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for (old, new) in repoints.iter() {
            if *old == transfer {
                transfer = new.clone();
            }
        }
        if let Ok(mut map) = self.requests.lock() {
            map.push_back((request.to_string(), transfer));
            while map.len() > 32 {
                map.pop_front();
            }
        }
        drop(repoints);
        self.changed();
    }

    fn transfer_json(&self, transfer: &Transfer) -> Value {
        let mut value = serde_json::to_value(transfer).unwrap_or(Value::Null);
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "error".into(),
                transfer
                    .error
                    .as_ref()
                    .map(|error| Value::from(self.host.error_words(error)))
                    .unwrap_or(Value::Null),
            );
            object.insert("retryable".into(), Value::Bool(false));
        }
        value
    }

    pub fn current_service(&self) -> Option<Arc<Service>> {
        self.service.lock().ok().and_then(|s| s.clone())
    }

    fn on_event(&self, event: Event) {
        self.changed();
        match &event {
            Event::Progress(transfer) => self.mesh().lan_transfer_event(transfer, false),
            Event::Finished(transfer) => self.mesh().lan_transfer_event(transfer, true),
            _ => {}
        }
        if let Event::Finished(transfer) = &event {
            self.host.finished(transfer);
        }
        if let Event::Finished(transfer) = &event {
            self.mesh().lan_finished(transfer);
        }
        let events = self.mesh().rules.events;
        match event {
            Event::Devices => {
                let devices = self
                    .current_service()
                    .map(|s| s.devices())
                    .unwrap_or_default();
                self.emit(events.devices, devices);
            }
            Event::Incoming(incoming) => {
                self.emit(events.incoming, incoming);
            }
            Event::IncomingResolved(id) => {
                self.emit(events.incoming_resolved, id);
            }
            Event::Progress(transfer) | Event::Finished(transfer) => {
                self.emit(events.progress, self.transfer_json(&transfer));
            }
            Event::Changed => {}
        }
    }
}

impl<H: ShareHost> LanSide for Supervisor<H> {
    fn lan_set_trust(&self, fingerprint: &str, state: TrustState) -> bool {
        self.current_service()
            .is_some_and(|s| s.set_trust(fingerprint, state).is_ok())
    }

    fn lan_forget_trust(&self, fingerprint: &str) -> bool {
        self.current_service()
            .is_some_and(|service| service.forget(fingerprint).is_ok())
    }

    fn lan_trust_record(&self, fingerprint: &str) -> Option<TrustState> {
        self.current_service().and_then(|s| {
            s.devices_trust()
                .into_iter()
                .find(|e| e.fingerprint.eq_ignore_ascii_case(fingerprint))
                .map(|e| e.state)
        })
    }

    fn lan_transfer(&self, id: &str) -> Option<Transfer> {
        self.current_service()
            .and_then(|s| s.snapshot().transfers.into_iter().find(|t| t.id == id))
    }

    fn lan_failure_phase(&self, id: &str) -> Option<Option<crate::FailurePhase>> {
        self.current_service().map(|s| s.failure_phase(id))
    }

    fn lan_probe(&self, fingerprint: &str) -> bool {
        let Some(service) = self.current_service() else {
            return false;
        };
        service
            .devices()
            .into_iter()
            .find(|d| d.fingerprint.eq_ignore_ascii_case(fingerprint))
            .is_some_and(|device| device.answers())
    }

    fn lan_send(
        &self,
        fingerprint: &str,
        paths: Vec<String>,
        text: Option<String>,
        clipboard: bool,
    ) -> Result<String, crate::Error> {
        let service = self
            .current_service()
            .ok_or(crate::Error::DeviceNotNearby)?;
        let items = send_items(paths, text).ok_or(crate::Error::NothingToSend)?;
        service.send(fingerprint, items, clipboard)
    }

    fn lan_dismiss(&self, id: &str) {
        if let Some(service) = self.current_service() {
            service.dismiss(id);
        }
    }

    fn lan_fingerprint(&self) -> Option<String> {
        self.identity
            .lock()
            .ok()?
            .as_ref()
            .map(|identity| identity.fingerprint().to_string())
    }

    fn repoint_send_request(&self, old: &str, new: &str) {
        let mut repoints = self
            .repoints
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        repoints.push_back((old.to_string(), new.to_string()));
        while repoints.len() > 32 {
            repoints.pop_front();
        }
        if let Ok(mut map) = self.requests.lock() {
            for entry in map.iter_mut().filter(|(_, t)| t == old) {
                entry.1 = new.to_string();
            }
        }
        drop(repoints);
        self.changed();
    }

    fn notice(&self, text: String) {
        let seq = self.notice_seq.fetch_add(1, Ordering::Relaxed) + 1;
        if let Ok(mut slot) = self.notice_slot.lock() {
            *slot = Some((seq, text));
        }
        self.changed();
    }

    fn mesh_changed(&self, event: &str, payload: Value) {
        self.changed();
        self.host.emit(event, payload);
    }
}

#[cfg(test)]
mod send_result_tests;
