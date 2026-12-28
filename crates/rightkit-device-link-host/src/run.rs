//! The host: start, stop, its main loop and its methods.

use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use rightkit_agent_task_contract::EffectClass;
use rightkit_agent_task_contract::engine_source::build_host_event_envelope;
use rightkit_agent_task_journal::Journal;
use rightkit_mesh::devicelink::host::{CircleHost, ServiceHostStatus};
use rightkit_mesh::devicelink::phone_outbox::{self, Settled};
use serde_json::{Value, json};

use crate::consts::TICK;
use crate::error::{HostError, str_param};
use crate::live::cut_off_device;
use crate::log;
use crate::pairing::{
    join_request_deny, join_request_pending, join_request_status, push_key_status,
};
use crate::peer_calls::{EngineChat, chat_call, chat_links, claude_usage_computers};
use crate::ports::{DeviceHostInit, Ports};
use crate::relay_access::AccessPace;
use crate::share_link::PhoneInbox;
use crate::shared::{HostState, Shared};
use crate::util::{lock, now_ms};

const UNCONFIRMED_PAIRING_WINDOW_MS: u64 = 10 * 60 * 1000;

/// How long a guest may wait to be approved.
pub(crate) const GUEST_PENDING_MS: u64 = 60 * 60 * 1000;
const GUEST_SWEEP_EVERY: Duration = Duration::from_secs(60);
const GUEST_ENFORCE_EVERY: Duration = Duration::from_secs(10);

/// A wall clock step this long means the computer slept.
const WAKE_GAP: Duration = Duration::from_secs(30);

const OWNER_METHODS: &[&str] = &[
    "device.pair.approve",
    "device.admit.set",
    "device.owner.challenge",
    "device.join.create",
    "device.join.request.pending",
    "device.join.request.deny",
    "device.pair.start",
    "device.grants.set",
    "device.guest.approve",
    "device.phone.access.set",
    "device.phone.answer",
    "device.push.key.set",
    "device.push.key.clear",
    "device.push.key.status",
    "device.phone.typing.next",
    "device.phone.typing.done",
    "browser.remote.pending",
    "browser.remote.challenge",
    "browser.remote.approve",
    "browser.remote.deny",
    "browser.remote.sessions",
    "browser.remote.frame",
    "browser.remote.input",
    "browser.remote.done",
];

/// Their answers carry what the owner compares or answers.
const CODE_METHODS: &[&str] = &["device.pair.pending", "device.phone.asks"];

/// Whether only the owner's own screen may call `method`. The app refuses it to every other
/// caller before [`DeviceLinkHost::call`].
pub fn needs_owner_ui(method: &str) -> bool {
    OWNER_METHODS.contains(&method) || CODE_METHODS.contains(&method)
}

fn controller(shared: Arc<Shared>) {
    let mut swept = false;
    let mut guests_swept: Option<Instant> = None;
    let mut guests_enforced: Option<Instant> = None;
    let mut guests_cut: HashSet<String> = HashSet::new();
    let mut last_wall = SystemTime::now();
    while !shared.stop.load(Ordering::SeqCst) {
        let wall = SystemTime::now();
        let gap = wall.duration_since(last_wall).unwrap_or_default();
        last_wall = wall;
        if gap > WAKE_GAP {
            log::info("mesh.wake", json!({ "gap_s": gap.as_secs() }));
            shared.mail_woke.store(true, Ordering::SeqCst);
            *lock(&shared.mail_due) = Instant::now();
            if let Some(mesh) = shared.p.live.mesh() {
                mesh.block_on(async {
                    if let Err(error) =
                        tokio::time::timeout(Duration::from_secs(5), mesh.mesh().network_change())
                            .await
                    {
                        log::step_failed("mesh.network_change_timeout", error);
                    }
                });
            }
        }
        if guests_swept.is_none_or(|at| at.elapsed() >= GUEST_SWEEP_EVERY)
            && let Ok(core) = shared.core()
        {
            guests_swept = Some(Instant::now());
            if let Ok(gone) = core.link.sweep_guests(now_ms(), GUEST_PENDING_MS) {
                for device_id in gone {
                    let record = core
                        .link
                        .registry()
                        .ok()
                        .and_then(|r| r.get(&device_id).cloned());
                    let key = record.as_ref().map(|d| d.public_key.clone());
                    cut_off_device(&shared.p, &device_id, key.as_deref().unwrap_or(""));
                    lock(&shared.mesh_up).remove(&device_id);
                    shared.circle_revoke_all(&core, &device_id);
                    if let Some(record) = &record {
                        shared.relay_admit_close(&core, &record.pairing_id);
                    }
                    shared.emit("device.guest.lapsed", json!({ "deviceId": device_id }));
                }
            }
        }
        if guests_enforced.is_none_or(|at| at.elapsed() >= GUEST_ENFORCE_EVERY)
            && let Ok(core) = shared.core()
        {
            guests_enforced = Some(Instant::now());
            shared.guest_enforce(&core, &mut guests_cut);
        }
        if !swept && let Ok(core) = shared.core() {
            swept = true;
            match core
                .link
                .sweep_unconfirmed(now_ms(), UNCONFIRMED_PAIRING_WINDOW_MS)
            {
                Ok(0) => {}
                Ok(count) => log::warn("device.link.orphans_revoked", json!({ "count": count })),
                Err(error) => log::warn(
                    "device.link.sweep_failed",
                    json!({ "error": error.to_string() }),
                ),
            }
        }
        log::thread_ended(
            "relay_recover",
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                shared.relay_recover();
                shared.relay_repair_retry();
            })),
        );
        log::thread_ended(
            "reconcile",
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| shared.reconcile())),
        );
        log::thread_ended(
            "sweep_uploads",
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                shared.p.phone.sweep_uploads()
            })),
        );
        shared.circle_pump_if_due();
        shared.mail_if_due();
        log::thread_ended(
            "relay_admit_refresh",
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                shared.relay_admit_refresh();
                shared.relay_access_if_due();
            })),
        );
        let mut woken = lock(&shared.wake.0);
        if !*woken && !shared.stop.load(Ordering::SeqCst) {
            woken = shared
                .wake
                .1
                .wait_timeout(woken, TICK)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        *woken = false;
    }
    shared.teardown();
}

fn record_browser_event(p: &Ports, journal: &Journal, kind: &str, payload: Value) {
    let envelope = build_host_event_envelope(
        kind,
        &payload,
        p.app.local_device_id(),
        p.names.browser_subject,
        "browser-logins/v1",
        "browser",
    );
    let Ok(mut body) = serde_json::to_value(&envelope) else {
        return;
    };
    body["params"] = payload;
    if let Err(error) = journal.submit(&body) {
        log::warn(
            "browser.journal_failed",
            json!({ "kind": kind, "code": error.code }),
        );
    }
}

/// The device link host of one computer.
pub struct DeviceLinkHost {
    shared: Arc<Shared>,
    controller: Mutex<Option<JoinHandle<()>>>,
}

impl DeviceLinkHost {
    /// Signs one POST to the owner's signaling Worker as this computer: its public key and the
    /// signature, both hex. None while this computer has no identity.
    #[must_use]
    pub fn sign_signal_post(
        &self,
        address: &str,
        path: &str,
        at_ms: u64,
        body: &[u8],
    ) -> Option<(String, String)> {
        let core = self.shared.core().ok()?;
        let signature = rightkit_mesh::devicelink::relay_admit::sign_signal_post(
            &core.identity,
            address,
            path,
            at_ms,
            body,
        );
        Some((core.identity.public_key_hex(), signature))
    }

    /// Start hosting. While another app hosts the circle no thread starts and
    /// [`call`](Self::call) refuses every method.
    pub fn start(init: DeviceHostInit) -> Arc<DeviceLinkHost> {
        let DeviceHostInit {
            names,
            root,
            lock: circle_lock,
            elsewhere,
            phone,
            journal,
            app,
            work,
            owner,
            share,
            mail,
            open_keys,
            live,
            log: host_log,
        } = init;
        log::install(host_log);
        phone_outbox::set_observer(Some(Arc::new(move |id: &str, how: Settled| {
            share.phone_item_settled(id, how);
        })));
        let p = Arc::new(Ports {
            names,
            root,
            phone,
            journal,
            app,
            work,
            owner,
            share,
            mail,
            open_keys,
            live,
        });
        rightkit_chat_bridge::chat::mesh::set_provider(Arc::new(EngineChat { p: p.clone() }));
        p.phone.set_inbox(Arc::new(PhoneInbox {
            app: p.app.clone(),
            share,
        }));
        let shared = Arc::new_cyclic(|this| Shared {
            this: this.clone(),
            p: p.clone(),
            core: Mutex::new(None),
            core_failed_at: Mutex::new(None),
            host: Mutex::new(HostState::default()),
            join: Mutex::new(None),
            token_join: Mutex::new(None),
            relay_repair: Mutex::new(None),
            relay_enrolling: AtomicBool::new(false),
            mesh_failed_at: Mutex::new(None),
            up: Mutex::new(BTreeSet::new()),
            mesh_up: Mutex::new(BTreeSet::new()),
            mesh: Mutex::new(None),
            mesh_start: Mutex::new(()),
            mesh_pair: Arc::new(Mutex::new(None)),
            wake: (Mutex::new(false), Condvar::new()),
            stop: AtomicBool::new(false),
            outbox_io: Mutex::new(()),
            check_key_announced: Mutex::new(None),
            pump_due: Mutex::new(Instant::now()),
            pump_running: AtomicBool::new(false),
            access_io: Mutex::new(()),
            access_pace: Mutex::new(AccessPace::default()),
            access_running: AtomicBool::new(false),
            access_absent: Mutex::new(None),
            mail_due: Mutex::new(Instant::now()),
            mail_running: AtomicBool::new(false),
            mail_woke: AtomicBool::new(false),
            mailed: Mutex::new(BTreeSet::new()),
            parting: AtomicUsize::new(0),
            circle_lock: Mutex::new(circle_lock),
            hosted_elsewhere: elsewhere,
        });
        p.live.set_ports(p.clone());
        if let Some(elsewhere) = &shared.hosted_elsewhere {
            log::info(
                "device.circle_hosted_elsewhere",
                json!({ "host": elsewhere.host.as_str() }),
            );
            return Arc::new(DeviceLinkHost {
                shared,
                controller: Mutex::new(None),
            });
        }
        // Emptied only by the host of the circle: another host's waiting items are in this folder.
        phone_outbox::set_root(p.root.join("phone-outbox"));
        if let Some(journal) = p.journal.clone() {
            let ports = p.clone();
            rightkit_web_session::global().set_recorder(Arc::new(move |kind, payload| {
                record_browser_event(&ports, &journal, kind, payload);
            }));
        }
        let thread = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name(p.names.thread("devicelink"))
                .spawn(move || {
                    shared.p.app.thread_started();
                    controller(shared)
                })
        };
        if let Err(error) = &thread {
            log::error(
                "device.link.thread_failed",
                json!({ "error": error.to_string() }),
            );
        }
        {
            let alerts = p.owner.clone();
            let phones = shared.clone();
            let stopped = shared.clone();
            let pass = std::thread::Builder::new()
                .name(p.names.thread("push"))
                .spawn(move || {
                    alerts.push_run(&|| phones.owner_phone_ids(), &|| {
                        stopped.stop.load(Ordering::SeqCst)
                    })
                });
            if let Err(error) = pass {
                log::error("push.thread_failed", json!({ "error": error.to_string() }));
            }
        }
        Arc::new(DeviceLinkHost {
            shared,
            controller: Mutex::new(thread.ok()),
        })
    }

    /// Stop the main loop, wait for it, then give up the circle lock.
    pub fn shutdown(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.wake();
        {
            let mut controller = lock(&self.controller);
            if let Some(thread) = controller.take() {
                log::thread_ended("controller_join", thread.join());
            }
        }
        lock(&self.shared.circle_lock).take();
    }

    /// Serve one of [`METHODS`](crate::METHODS).
    pub fn call(&self, method: &str, params: &Value) -> Result<Value, HostError> {
        let shared = &self.shared;
        if let Some(elsewhere) = &shared.hosted_elsewhere {
            return Err(HostError::new(
                "circle_hosted_elsewhere",
                format!(
                    "the device circle is hosted by {} on this computer",
                    elsewhere.host.as_str()
                ),
            ));
        }
        match method {
            "device.identity" => shared.identity(),
            "device.pair.start" => shared.pair_start(params),
            "device.pair.join" => shared.pair_join(params),
            "device.pair.code" => shared.pair_code(params),
            "device.pair.pending" => shared.pair_pending(),
            "device.pair.approve" => shared.pair_approve(params),
            "device.owner.challenge" => shared.owner_challenge(params),
            "device.admit.set" => shared.admit_set(params),
            "device.join.create" => shared.join_create(params),
            "device.join.cancel" => shared.join_cancel(),
            "device.join.request" => shared.join_request_call(params),
            "device.join.request.status" => join_request_status(params),
            "device.join.request.pending" => Ok(join_request_pending()),
            "device.join.request.deny" => join_request_deny(params),
            "device.join" => shared.join_redeem(params),
            "device.pair.reject" => shared.pair_decide(str_param(params, "pairingId")?, false),
            "device.list" => shared.list(),
            "device.claude_usage" => claude_usage_computers(&shared.p),
            "device.guest.list" => shared.guest_list(),
            "device.guest.approve" => shared.guest_approve(str_param(params, "deviceId")?),
            "device.guest.stop_all" => shared.guest_stop_all(),
            "device.revoke" => shared.revoke(str_param(params, "deviceId")?),
            "device.circle.wipes" => Ok(shared.circle_wipes()),
            "device.household.set" => shared.household_set(params),
            "device.capability.lease" => shared.capability_lease(params),
            "device.tool.place" => shared.tool_place(params),
            "device.role.set" => shared.role_set(params),
            "device.chat.confirm" => shared.chat_confirm(params),
            "device.chat.confirm.status" => shared.chat_confirm_status(params),
            "device.approvals.request" => shared.approvals_request(params),
            "device.approvals.status" => shared.approvals_status(params),
            "device.google.carry" => shared.google_carry(params),
            "device.push.key.set" => shared.push_key_set(params),
            "device.push.key.clear" => shared.push_key_clear(params),
            "device.push.key.status" => push_key_status(&shared.p),
            "device.grants.set" => shared.grants_set(params),
            "device.phone.access" => shared.phone_access(),
            "device.phone.access.set" => shared.phone_access_set(params),
            "device.phone.asks" => Ok(json!({ "asks": shared.p.phone.asks().pending() })),
            "device.phone.answer" => shared.phone_answer(params),
            "device.phone.typing.next" => Ok(shared.p.phone.typing().next()),
            "device.phone.typing.done" => shared.phone_typing_done(params),
            "device.chat.links" => chat_links(&shared.p),
            "device.chat.call" => chat_call(&shared.p, params),
            "device.mesh.connect" => shared.ssh_connect(params),
            "device.peer_run.grants" => Ok(shared.p.work.run_grants()),
            "device.peer_run.revoke" => {
                Ok(shared.p.work.run_revoke(str_param(params, "deviceId")?))
            }
            "browser.status" => Ok(rightkit_web_session::global().status()),
            browser if browser.starts_with("browser.remote.") => {
                shared.browser_remote(browser, params)
            }
            browser if browser.starts_with("browser.") => shared.browser_local(browser, params),
            other => Err(HostError::new(
                "unknown_method",
                format!("unknown method: {other}"),
            )),
        }
    }

    pub fn admin_run(&self, params: &Value) -> Result<Value, HostError> {
        self.shared.admin_run(params)
    }

    pub fn owner_run_context(&self) -> (String, bool) {
        self.shared.owner_run_context()
    }

    pub fn owner_run_remote(&self, params: &Value) -> Result<Value, HostError> {
        self.shared.owner_run_remote(params)
    }

    pub fn admin_pending(&self, params: &Value) -> Result<Value, HostError> {
        match params.get("op").and_then(Value::as_str) {
            None | Some("list") => Ok(self.shared.p.phone.admin_waiting()),
            Some("cancel") => {
                let id = str_param(params, "id")?;
                Ok(json!({ "id": id, "cancelled": self.shared.p.phone.admin_cancel_waiting(id) }))
            }
            _ => Err(HostError::params("`op` is list or cancel")),
        }
    }

    pub fn send_request(
        &self,
        device_id: &str,
        effect: EffectClass,
        payload: &Value,
    ) -> Result<Value, HostError> {
        self.shared.send_request(device_id, effect, payload)
    }
}

impl CircleHost for DeviceLinkHost {
    fn status(&self) -> ServiceHostStatus {
        self.shared.host_status()
    }

    /// As [`shutdown`](DeviceLinkHost::shutdown), but the wait for the main loop ends after
    /// `drain` and the lock is then given up.
    fn stop(&self, drain: Duration) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.wake();
        {
            let mut controller = lock(&self.controller);
            if let Some(thread) = controller.take() {
                let (done, finished) = std::sync::mpsc::channel();
                let joiner = std::thread::Builder::new()
                    .name(self.shared.p.names.thread("devicelink-drain"))
                    .spawn(move || {
                        log::thread_ended("controller_join", thread.join());
                        if done.send(()).is_err() {
                            log::info("device.circle_drain_late", json!({}));
                        }
                    });
                if joiner.is_ok() && finished.recv_timeout(drain).is_err() {
                    log::warn(
                        "device.circle_drain_timeout",
                        json!({ "drainMs": u64::try_from(drain.as_millis()).unwrap_or(u64::MAX) }),
                    );
                }
            }
        }
        lock(&self.shared.circle_lock).take();
    }
}
