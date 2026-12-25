//! The duty service around [`DutyState`]: which paired devices count, the capability words this computer
//! reports, presence reports to the servers, the holds-duty checks, an alert answer forwarded to each server in
//! turn, delivery to a phone or a computer, and the tick thread. The host gives its settings, its device link,
//! its push sender, its Inbox and its words through [`DutyHost`].
//!
//! The retirement note on [`crate::duty`] holds for this service too: do not add new callers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rightkit_agent_task_contract::DevicePlatform;
use rightkit_device_link_core::policy::OwnerPairedExt;
use rightkit_device_link_core::{MemberRole, PairedDevice, RegistryStore};
use rightkit_job_queue::{JobError, JobResult};
use serde_json::{json, Value};

use crate::duty::{self, AlertDone, DutyNote, DutyState, MemberKind, Peer, Role};
use crate::host::HostSink;
use crate::inbox::{
    DeviceKind, DevicePresence, FileInboxStore, InboxItem, PresenceState, RoutingSettings,
};
use crate::{inbox_api, now_unix_secs};

const TICK_SECS: u64 = 5;
const REPORT_EVERY_TICKS: u64 = 3;

/// The settings the service reads, taken each time it needs them.
#[derive(Debug, Clone, Default)]
pub struct DutySettings {
    pub holds_duty: bool,
    pub reports_presence: bool,
    pub recent_input_secs: u64,
    pub escalate_secs: u64,
    pub quiet_hours: Vec<String>,
}

/// What this computer is switched on to do; the platform limits are applied here.
#[derive(Debug, Clone, Copy, Default)]
pub struct CapabilitySwitches {
    pub screen_observe: bool,
    pub screen_act: bool,
    pub browser: bool,
    pub typed_fill: bool,
}

impl CapabilitySwitches {
    /// The switches as a host's settings hold them: typed fill is on when saved logins or saved
    /// payments are.
    #[must_use]
    pub fn from_switches(
        screen_observe: bool,
        screen_act: bool,
        browser: bool,
        logins: bool,
        payments: bool,
    ) -> Self {
        Self {
            screen_observe,
            screen_act,
            browser,
            typed_fill: logins || payments,
        }
    }
}

/// The host's product name and refusal words.
#[derive(Debug, Clone, Copy)]
pub struct DutyWords {
    /// The app's own name, so its windows are not taken for a meeting or a fullscreen app.
    pub app_name: &'static str,
    pub not_duty_host: &'static str,
    pub presence_off: &'static str,
    pub not_running: &'static str,
    pub no_answer: &'static str,
}

pub trait DutyHost: HostSink + Send + Sync {
    fn settings(&self) -> DutySettings;
    fn capability_switches(&self) -> CapabilitySwitches;
    fn words(&self) -> DutyWords;
    fn own_device(&self) -> Option<String>;
    /// The folder that holds `registry.json`.
    fn admin_root(&self) -> Option<PathBuf>;
    fn peer_json(
        &self,
        device_id: &str,
        method: &str,
        body: &Value,
    ) -> Result<Value, (String, String)>;
    fn has_push_token(&self, device_id: &str) -> bool;
    fn send_push(&self, device_id: &str, item_id: &str, urgent: bool) -> Result<(), String>;
    fn inbox_store(&self) -> FileInboxStore;
    /// Runs `inbox.dismiss` or `inbox.snooze` here; `None` when the host has no event bus yet.
    fn inbox_call(&self, method: &str, params: &Value) -> Option<Result<Value, (String, String)>>;
}

fn classify(device: &PairedDevice, root: &Path) -> Option<Role> {
    let mobile = matches!(
        device.device.platform,
        DevicePlatform::Ios | DevicePlatform::Android
    );
    let member = match device.member_role() {
        MemberRole::Server => MemberKind::Server,
        MemberRole::Computer => MemberKind::Computer,
        _ => MemberKind::Other,
    };
    duty::classify(
        device.is_active(),
        device.is_guest(),
        mobile,
        member,
        || device.is_owner_paired(root),
    )
}

fn peers<H: DutyHost + ?Sized>(host: &H) -> Vec<Peer> {
    let Some(root) = host.admin_root() else {
        return Vec::new();
    };
    let Ok(registry) = RegistryStore::new(root.join("registry.json")).load() else {
        return Vec::new();
    };
    registry
        .devices
        .iter()
        .filter_map(|d| {
            classify(d, &root).map(|role| Peer {
                device_id: d.device.device_id.clone(),
                role,
            })
        })
        .collect()
}

fn capabilities(switches: CapabilitySwitches, owner_at_a_screen: bool) -> Vec<String> {
    let mut words: Vec<&str> = Vec::new();
    if switches.screen_observe {
        words.push("screen_observe");
    }
    if switches.screen_act {
        words.push("screen_act");
    }
    if cfg!(any(target_os = "macos", target_os = "linux")) && switches.browser {
        words.push("browser");
    }
    if cfg!(target_os = "macos") && switches.typed_fill {
        words.push("typed_fill");
    }
    if owner_at_a_screen {
        words.push("approvals");
    }
    words.into_iter().map(str::to_string).collect()
}

/// The platform of an active paired device.
pub fn platform_of(admin_root: &Path, device_id: &str) -> Option<DevicePlatform> {
    let registry = RegistryStore::new(admin_root.join("registry.json"))
        .load()
        .ok()?;
    registry
        .devices
        .iter()
        .find(|d| d.device.device_id == device_id && d.is_active())
        .map(|d| d.device.platform)
}

fn presence_of(report: &rightkit_presence::activity::ActivityReport) -> Option<PresenceState> {
    serde_json::from_value(serde_json::to_value(report.presence).ok()?).ok()
}

fn deliver<H: DutyHost + ?Sized>(
    host: &H,
    state: &DutyState,
    role: Role,
    device_id: &str,
    item: &InboxItem,
    own: Option<&str>,
) -> Result<(), String> {
    match role {
        Role::Phone => host.send_push(device_id, &item.id, item.urgent),
        Role::Computer | Role::Server if own == Some(device_id) => {
            state.queue_item(item, now_unix_secs());
            Ok(())
        }
        Role::Computer | Role::Server => {
            let body = duty::alert_show_body(item);
            host.peer_json(device_id, "alert.show", &body)
                .map(|_| ())
                .map_err(|(code, _)| code)
        }
    }
}

/// One host's duty service: the state in memory and the thread's stop flag.
pub struct DutyService {
    state: DutyState,
    stop: AtomicBool,
}

impl Default for DutyService {
    fn default() -> Self {
        Self::new()
    }
}

impl DutyService {
    pub const fn new() -> Self {
        DutyService {
            state: DutyState::new(),
            stop: AtomicBool::new(false),
        }
    }

    pub fn target_fresh(&self, device_id: &str) -> bool {
        self.state.target_fresh(device_id, now_unix_secs())
    }

    pub fn computer_in_use(&self) -> bool {
        self.state.computer_in_use(now_unix_secs())
    }

    fn report_once<H: DutyHost + ?Sized>(&self, host: &H, now: i64) {
        if !host.settings().reports_presence {
            return;
        }
        let Some(own) = host.own_device() else {
            return;
        };
        let report = rightkit_presence::activity::sample(host.words().app_name);
        let Some(presence) = presence_of(&report) else {
            return;
        };
        let caps = capabilities(host.capability_switches(), report.idle_secs.is_some());
        if host.settings().holds_duty {
            self.state.record(
                &own,
                DevicePresence {
                    device_id: own.clone(),
                    kind: DeviceKind::Computer,
                    last_input_at: report.last_input_at,
                    presence,
                },
                now,
                caps,
            );
            return;
        }
        let body = json!({
            "lastInputAt": report.last_input_at,
            "presence": presence,
            "capabilities": caps,
        });
        for server in peers(host).into_iter().filter(|p| p.role == Role::Server) {
            if let Err((code, _)) = host.peer_json(&server.device_id, "presence.report", &body) {
                host.info("duty.report_failed", json!({ "code": code }));
            }
        }
    }

    /// `presence.report` from a paired computer.
    pub fn on_report<H: DutyHost + ?Sized>(
        &self,
        host: &H,
        device_id: &str,
        params: &Value,
    ) -> Result<Value, (String, String)> {
        if !host.settings().holds_duty {
            return Err(("not_duty_host".into(), host.words().not_duty_host.into()));
        }
        self.state
            .on_report(device_id, params, now_unix_secs())
            .map(|()| json!({ "ok": true }))
            .map_err(|message| ("invalid_params".to_string(), message))
    }

    /// `alert.show` from the paired server.
    pub fn on_show<H: DutyHost + ?Sized>(
        &self,
        host: &H,
        params: &Value,
    ) -> Result<Value, (String, String)> {
        if !host.settings().reports_presence {
            return Err(("presence_off".into(), host.words().presence_off.into()));
        }
        self.state
            .on_show(params, now_unix_secs())
            .map(|()| json!({ "queued": true }))
            .map_err(|message| ("invalid_params".to_string(), message))
    }

    /// `alert.clear` from the paired server.
    pub fn on_clear(&self, params: &Value) -> Result<Value, (String, String)> {
        self.state
            .on_clear(params)
            .map(|()| json!({ "cleared": true }))
            .map_err(|message| ("invalid_params".to_string(), message))
    }

    /// `alert.dismiss` or `alert.snooze`, run on the duty host's Inbox.
    pub fn on_alert_action<H: DutyHost + ?Sized>(
        &self,
        host: &H,
        method: &str,
        params: &Value,
    ) -> Result<Value, (String, String)> {
        if !host.settings().holds_duty {
            return Err(("not_duty_host".into(), host.words().not_duty_host.into()));
        }
        let inbox_method = if method == "alert.dismiss" {
            inbox_api::DISMISS
        } else {
            inbox_api::SNOOZE
        };
        host.inbox_call(inbox_method, params)
            .unwrap_or_else(|| Err(("unavailable".into(), host.words().not_running.into())))
    }

    /// The reply of `duty.status`.
    pub fn status<H: DutyHost + ?Sized>(&self, host: &H) -> Value {
        let devices = self.state.status_devices(now_unix_secs());
        let servers: Vec<String> = peers(host)
            .into_iter()
            .filter(|p| p.role == Role::Server)
            .map(|p| p.device_id)
            .collect();
        json!({
            "holdsDuty": host.settings().holds_duty,
            "reporting": host.settings().reports_presence,
            "dutyHosts": servers,
            "devices": devices,
            "pendingAlerts": self.state.pending_alerts(),
            "lastRoutedAt": self.state.last_routed(),
        })
    }

    /// The reply of `duty.alert_next`.
    pub fn next_alert_json(&self) -> Value {
        self.state.next_alert_json()
    }

    /// The paired computers that are not this one, can act on a desktop and last reported so, each with its
    /// name from `names`, under `targets`, beside this computer's id under `self`.
    pub fn act_targets(&self, names: &BTreeMap<String, String>, own: Option<String>) -> Value {
        let rows: Vec<Value> = self
            .state
            .status_devices(now_unix_secs())
            .into_iter()
            .filter(|row| {
                row["deviceId"]
                    .as_str()
                    .is_some_and(|id| names.contains_key(id) && own.as_deref() != Some(id))
                    && rightkit_owner_approvals::phone_challenge::offers_desktop(
                        &row["capabilities"],
                    )
            })
            .map(|mut row| {
                let name = row["deviceId"]
                    .as_str()
                    .and_then(|id| names.get(id))
                    .cloned()
                    .unwrap_or_default();
                row["name"] = json!(name);
                row
            })
            .collect();
        json!({ "self": own, "targets": rows })
    }

    /// `duty.alert_done`.
    pub fn alert_done<H: DutyHost + ?Sized>(&self, host: &H, params: &Value) -> JobResult<Value> {
        let (method, body) = match self.state.alert_done(params).map_err(JobError::bad_input)? {
            AlertDone::Open => return Ok(json!({ "ok": true })),
            AlertDone::Forward { method, body } => (method, body),
        };
        if host.settings().holds_duty {
            return self
                .on_alert_action(host, method, &body)
                .map_err(|(code, message)| JobError::new(&code, message));
        }
        let mut last_code = String::from("duty_host_unknown");
        for server in peers(host).into_iter().filter(|p| p.role == Role::Server) {
            match host.peer_json(&server.device_id, method, &body) {
                Ok(answer) => return Ok(answer),
                Err((code, _)) => {
                    host.info("duty.action_failed", json!({ "code": code }));
                    last_code = code;
                }
            }
        }
        Err(JobError::new(&last_code, host.words().no_answer))
    }

    fn route_once<H: DutyHost + ?Sized>(&self, host: &H) {
        let settings = host.settings();
        if !settings.holds_duty {
            return;
        }
        let now = now_unix_secs();
        let own = host.own_device();
        let all = peers(host);
        let mut devices = self.state.fresh(now);
        devices.extend(
            all.iter()
                .filter(|p| p.role == Role::Phone && host.has_push_token(&p.device_id))
                .map(|p| DevicePresence {
                    device_id: p.device_id.clone(),
                    kind: DeviceKind::Phone,
                    last_input_at: None,
                    presence: PresenceState::Available,
                }),
        );
        let routing = RoutingSettings {
            recent_input_secs: i64::try_from(settings.recent_input_secs).unwrap_or(120),
            escalate_to_phone_secs: i64::try_from(settings.escalate_secs).unwrap_or(180),
            urgent_bypasses_quiet_hours: false,
        };
        let quiet = duty::quiet_windows(&settings.quiet_hours);
        self.state.route_once(
            host.inbox_store(),
            now,
            &devices,
            &routing,
            &quiet,
            own.as_deref(),
            &|device_id| {
                if all
                    .iter()
                    .any(|p| p.device_id == device_id && p.role == Role::Phone)
                {
                    Role::Phone
                } else {
                    Role::Computer
                }
            },
            &mut |role, device_id, item| {
                deliver(host, &self.state, role, device_id, item, own.as_deref())
            },
            &mut |item_id, device_id| {
                let body = json!({ "itemId": item_id });
                host.peer_json(device_id, "alert.clear", &body)
                    .map(|_| ())
                    .map_err(|(code, _)| code)
            },
            &mut |note| match note {
                DutyNote::RouteFailed(message) => {
                    host.warn("duty.route_failed", json!({ "message": message }));
                }
                DutyNote::RecordFailed(message) => {
                    host.warn("duty.record_failed", json!({ "message": message }));
                }
                DutyNote::Delivered { item, phone } => {
                    let fields =
                        json!({ "item": item, "to": if phone { "phone" } else { "computer" } });
                    host.emit("duty.delivered", fields.clone());
                    host.info("duty.delivered", fields);
                }
                DutyNote::DeliveryFailed(code) => {
                    host.info("duty.delivery_failed", json!({ "code": code }));
                }
                DutyNote::Cleared { item } => {
                    host.emit("duty.cleared", json!({ "item": item }));
                }
                DutyNote::ClearSkipped(code) => {
                    host.info("duty.clear_skipped", json!({ "code": code }));
                }
            },
        );
    }

    /// Starts the tick thread: a pass every 5 s, a presence report every third pass. A pass that panics is
    /// logged and the thread goes on.
    pub fn start(&'static self, host: &'static dyn DutyHost) {
        self.stop.store(false, Ordering::Relaxed);
        let spawned = std::thread::Builder::new()
            .name("duty".into())
            .spawn(move || {
                let mut tick: u64 = 0;
                while !self.stop.load(Ordering::Relaxed) {
                    let began = Instant::now();
                    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        if tick.is_multiple_of(REPORT_EVERY_TICKS) {
                            self.report_once(host, now_unix_secs());
                        }
                        self.route_once(host);
                    }));
                    if ran.is_err() {
                        host.error("duty.tick_panicked", json!({}));
                    }
                    tick = tick.wrapping_add(1);
                    while began.elapsed() < Duration::from_secs(TICK_SECS)
                        && !self.stop.load(Ordering::Relaxed)
                    {
                        rightkit_wait::named("duty start pause").settle(Duration::from_millis(500));
                    }
                }
            });
        if let Err(error) = spawned {
            host.warn(
                "duty.thread_not_started",
                json!({ "message": error.to_string() }),
            );
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod switch_tests {
    use super::*;

    #[test]
    fn typed_fill_follows_either_saved_thing() {
        let off = CapabilitySwitches::from_switches(true, false, true, false, false);
        assert!(off.screen_observe && !off.screen_act && off.browser && !off.typed_fill);
        assert!(CapabilitySwitches::from_switches(false, false, false, true, false).typed_fill);
        assert!(CapabilitySwitches::from_switches(false, false, false, false, true).typed_fill);
    }
}
