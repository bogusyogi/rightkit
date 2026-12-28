//! What the owner asks of this computer: its identity and devices, roles, confirmations, phone
//! access and privileged commands.

use std::sync::Arc;
use std::time::Duration;

use rightkit_chat_bridge::chat;
use rightkit_fs::digest::hex;
use rightkit_mesh::devicelink::chat_confirm::Submission as ConfirmSubmission;
use rightkit_mesh::devicelink::guest_duty::{
    device_label as device_name, platform_word as platform_text,
};
use rightkit_mesh::devicelink::host::ServiceHostStatus;
use rightkit_mesh::devicelink::phone_admin::AdminRequest;
use rightkit_mesh::devicelink::phone_service::{Change, Mode};
use rightkit_mesh::devicelink::wire::unhex;
use rightkit_mesh::devicelink::{MemberRole, PairedDevice, key_fingerprint, policy};
use rightkit_remote_gateway::unlock;
use serde_json::{Value, json};

use crate::circle_records::wipe_state;
use crate::consts::PATH_FRESH_MS;
use crate::error::{HostError, str_param};
use crate::live::close_live;
use crate::pairing::ending_on_removal;
use crate::ports::Say;
use crate::settings::phone_settings;
use crate::shared::{Core, Shared};
use crate::util::{lock, now_ms};

fn phone_change(params: &Value, key: &str) -> Result<Change, HostError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(Change::Keep),
        Some(Value::String(word)) if word == "default" => Ok(Change::Default),
        Some(Value::String(word)) => Mode::parse(word)
            .map(Change::Set)
            .ok_or_else(|| HostError::params(format!("`{key}` is allow, ask, deny or default"))),
        Some(_) => Err(HostError::params(format!("bad param `{key}`"))),
    }
}

impl Shared {
    /// The phones that take the owner's alerts; `None` when phones are not served or the list
    /// cannot be read.
    pub(crate) fn owner_phone_ids(self: &Arc<Self>) -> Option<Vec<String>> {
        if !phone_settings(&self.p).enabled {
            return None;
        }
        let core = self.core().ok()?;
        let registry = core.link.registry().ok()?;
        Some(
            registry
                .devices
                .iter()
                .filter(|d| policy::owner_phone(d, &self.p.root))
                .map(|d| d.device.device_id.clone())
                .collect(),
        )
    }

    pub(crate) fn find_record(
        &self,
        core: &Core,
        device_id: &str,
    ) -> Result<PairedDevice, HostError> {
        core.link
            .device(device_id)?
            .ok_or_else(|| HostError::new("unknown_device", "no such paired device"))
    }

    pub(crate) fn identity(self: &Arc<Self>) -> Result<Value, HostError> {
        let core = self.core()?;
        let device = core.identity.device();
        Ok(json!({
            "deviceId": device.device_id,
            "name": device_name(device),
            "platform": platform_text(&device.platform),
            "keyFingerprint": key_fingerprint(&core.identity.public_key()),
            "endpointId": hex(&core.identity.public_key()),
            "relayRepair": self.relay_repair_status(),
            "host": self.host_status().host.as_str(),
            "persistent": self.host_status().persistent,
        }))
    }

    pub(crate) fn host_status(&self) -> ServiceHostStatus {
        if let Some(elsewhere) = &self.hosted_elsewhere {
            return elsewhere.clone();
        }
        match lock(&self.circle_lock).as_ref() {
            Some(held) => held.status().clone(),
            None => self.p.app.host_status(),
        }
    }

    pub(crate) fn list(self: &Arc<Self>) -> Result<Value, HostError> {
        let core = self.core()?;
        let devices = core.link.registry()?.devices;
        let up = self.up_set();
        let running = self.p.live.mesh();
        let rows: Vec<Value> = devices
            .iter()
            .filter(|record| !record.is_guest())
            .map(|record| {
                let path = running
                    .as_ref()
                    .zip(unhex::<32>(&record.public_key).ok())
                    .and_then(|(mesh, key)| mesh.peer_path(&key))
                    .filter(|p| p.live || now_ms().saturating_sub(p.seen_ms) < PATH_FRESH_MS);
                json!({
                    "path": path.as_ref().map_or("none", |p| p.label.as_str()),
                    "pathLive": path.as_ref().is_some_and(|p| p.live),
                    "pathRemote": path.as_ref().map(|p| p.remote.clone()),
                    "pathRttMs": path.as_ref().map(|p| p.rtt_ms),
                    "deviceId": record.device.device_id,
                    "name": device_name(&record.device),
                    "platform": platform_text(&record.device.platform),
                    "keyFingerprint": unhex::<32>(&record.public_key).ok()
                        .map(|key| key_fingerprint(&key))
                        .unwrap_or_default(),
                    "state": if record.is_active() { "active" } else { "revoked" },
                    "wipe": wipe_state(&self.p.root, &record.device.device_id),
                    "grants": record
                        .grants
                        .iter()
                        .map(|g| serde_json::to_value(g).unwrap_or(Value::Null))
                        .collect::<Vec<_>>(),
                    "grantsExpireAtMs": record.grants_expire_at_ms,
                    "revision": record.revision,
                    "linkUp": up.contains(&record.device.device_id)
                        || path.as_ref().is_some_and(|p| p.live),
                    "admit": record.admit,
                    "role": record.member_role().as_str(),
                })
            })
            .collect();
        Ok(json!({ "devices": rows, "relayRepair": self.relay_repair_status() }))
    }

    pub(crate) fn role_set(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        let device_id = str_param(params, "deviceId")?;
        let role = match str_param(params, "role")? {
            "server" => MemberRole::Server,
            "computer" => MemberRole::Computer,
            _ => return Err(HostError::params("`role` is server or computer")),
        };
        let core = self.core()?;
        let record = self.find_record(&core, device_id)?;
        // Raising a device to computer lifts its phone confirmations: the owner is asked first.
        if record.member_role() != MemberRole::Computer && role == MemberRole::Computer {
            unlock::authorise_device_op(
                "join",
                params.get("pin").and_then(Value::as_str),
                params.get("challenge").and_then(Value::as_str),
                params.get("sig"),
            )
            .map_err(|refusal| HostError::new(refusal.code, refusal.message))?;
        }
        let record = core.link.set_role(device_id, role)?;
        Ok(json!({
            "deviceId": record.device.device_id,
            "role": record.member_role().as_str(),
        }))
    }

    pub(crate) fn chat_confirm(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        let message_id = str_param(params, "messageId")?;
        let store = chat::Store::open_default()
            .map_err(|e| HostError::new("unavailable", e.to_string()))?;
        let route = store
            .reply_route(message_id)
            .ok_or_else(|| HostError::new("unknown_message", "no authenticated reply route"))?;
        let sender = route
            .mesh_device_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| HostError::new("unknown_sender", "sender identity unavailable"))?;
        if route.payload_hash.is_empty() {
            return Err(HostError::new(
                "legacy_message",
                self.p.say(Say::LegacyMessage),
            ));
        }
        let reason = str_param(params, "summary")?;
        if reason.trim().is_empty() || reason.chars().count() > 500 {
            return Err(HostError::params("summary must be 1-500 characters"));
        }
        let descriptor = serde_json::to_string_pretty(&json!({ "intendedAction": reason,
            "sourceMessageSha256": route.payload_hash }))
        .map_err(|e| HostError::params(e.to_string()))?;
        let core = self.core()?;
        let record = self.find_record(&core, sender)?;
        if !record.is_active() {
            return Err(HostError::new(
                "sender_inactive",
                "the sender is no longer paired or its lease ended",
            ));
        }
        let role = record.member_role();
        if !role.needs_phone() {
            return Ok(json!({ "state": "not_required", "role": role.as_str() }));
        }
        let queued = self.p.phone.confirm_submit(ConfirmSubmission {
            message_id: message_id.to_string(),
            sender_device_id: record.device.device_id.clone(),
            sender_pairing: record.pairing_id.clone(),
            sender_name: device_name(&record.device),
            sender_role: role,
            chat: route.to_name,
            summary: descriptor,
        })?;
        self.emit(
            "chat.confirm",
            json!({
                "id": queued["id"], "messageId": message_id, "role": role.as_str(),
                "outcome": "requested",
            }),
        );
        Ok(json!({
            "state": "pending", "id": queued["id"], "expiresMs": queued["expiresMs"],
            "role": role.as_str(),
        }))
    }

    pub(crate) fn chat_confirm_status(
        self: &Arc<Self>,
        params: &Value,
    ) -> Result<Value, HostError> {
        let id = str_param(params, "id")?;
        let core = self.core()?;
        let status = self.p.phone.confirm_status(id, &|sender, pairing| {
            core.link
                .device(sender)
                .ok()
                .flatten()
                .is_some_and(|record| record.is_active() && record.pairing_id == pairing)
        });
        if status["state"] != "pending" {
            self.emit(
                "chat.confirm",
                json!({ "id": id, "outcome": status["state"] }),
            );
        }
        Ok(status)
    }

    pub(crate) fn approvals_request(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        let request_id = str_param(params, "requestId")?;
        let operation = params
            .get("operation")
            .ok_or_else(|| HostError::params("missing param `operation`"))?;
        let attachment = params
            .get("attachmentData")
            .and_then(Value::as_str)
            .map(rightkit_crypto::base64_decode)
            .transpose()
            .map_err(|_| HostError::params("`attachmentData` is standard base64"))?;
        let core = self.core()?;
        let device = core.identity.device();
        let queued = self.p.phone.approval_submit(
            &device.device_id,
            &device_name(device),
            request_id,
            operation,
            attachment,
        )?;
        self.emit(
            "chat.confirm",
            json!({ "id": queued["id"], "kind": "approval", "outcome": "requested" }),
        );
        Ok(json!({
            "state": "pending", "id": queued["id"], "expiresMs": queued["expiresMs"],
            "operationHash": queued["operationHash"], "payloadHash": queued["payloadHash"],
        }))
    }

    pub(crate) fn approvals_status(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        let id = str_param(params, "id")?;
        let operation = params
            .get("operation")
            .ok_or_else(|| HostError::params("missing param `operation`"))?;
        let core = self.core()?;
        let own = core.identity.device().device_id.clone();
        let status = self
            .p
            .phone
            .approval_status(id, operation, &|sender, _pairing| sender == own)?;
        if status["state"] != "pending" {
            self.emit(
                "chat.confirm",
                json!({ "id": id, "kind": "approval", "outcome": status["state"] }),
            );
        }
        Ok(status)
    }

    pub(crate) fn phone_access(&self) -> Result<Value, HostError> {
        let settings = phone_settings(&self.p);
        let devices = self.registry_store().load()?.devices;
        let rows: Vec<Value> = devices
            .iter()
            .filter(|d| {
                d.is_active() && !d.is_guest() && platform_text(&d.device.platform) == "ios"
            })
            .map(|record| {
                let access = self.p.phone.access_for(
                    &record.device.device_id,
                    &record.pairing_id,
                    &settings,
                );
                match access {
                    Ok(a) => json!({
                        "deviceId": record.device.device_id,
                        "name": device_name(&record.device),
                        "read": a.read.as_str(),
                        "send": a.send.as_str(),
                        "admin": self
                            .p
                            .phone
                            .admin_allowed(&record.device.device_id, &record.pairing_id),
                        "terminal": self
                            .p
                            .phone
                            .terminal_allowed(&record.device.device_id, &record.pairing_id),
                        "desktop": self
                            .p
                            .phone
                            .desktop_allowed(&record.device.device_id, &record.pairing_id),
                        "desktopRelay": self
                            .p
                            .phone
                            .desktop_relay_allowed(&record.device.device_id, &record.pairing_id),
                    }),
                    Err(e) => json!({
                        "deviceId": record.device.device_id,
                        "name": device_name(&record.device),
                        "error": e.code,
                    }),
                }
            })
            .collect();
        Ok(json!({
            "relayWorker": self.p.phone.relay_worker(),
            "enabled": settings.enabled,
            "defaults": { "read": settings.read.as_str(), "send": settings.send.as_str() },
            "phones": rows,
        }))
    }

    pub(crate) fn phone_access_set(&self, params: &Value) -> Result<Value, HostError> {
        if let Some(address) = params.get("relayWorker").and_then(Value::as_str) {
            self.p.phone.set_relay_worker(Some(address))?;
            return self.phone_access();
        }
        let device_id = str_param(params, "deviceId")?;
        let relay = match params.get("desktopRelay") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(allow)) => Some(*allow),
            Some(_) => return Err(HostError::params("`desktopRelay` is true or false")),
        };
        let read = phone_change(params, "read")?;
        let send = phone_change(params, "send")?;
        let admin = match params.get("admin") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(allow)) => Some(*allow),
            Some(_) => return Err(HostError::params("`admin` is true or false")),
        };
        let terminal = match params.get("terminal") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(allow)) => Some(*allow),
            Some(_) => return Err(HostError::params("`terminal` is true or false")),
        };
        let desktop = match params.get("desktop") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(allow)) => Some(*allow),
            Some(_) => return Err(HostError::params("`desktop` is true or false")),
        };
        let record = self
            .registry_store()
            .load()?
            .devices
            .into_iter()
            .find(|d| d.is_active() && !d.is_guest() && d.device.device_id == device_id)
            .filter(|d| platform_text(&d.device.platform) == "ios")
            .ok_or_else(|| HostError::new("unknown_device", "no paired phone has that id"))?;
        self.p
            .phone
            .set_access(device_id, &record.pairing_id, read, send)?;
        if let Some(allow) = admin {
            self.p
                .phone
                .set_admin_access(device_id, &record.pairing_id, allow)?;
        }
        if let Some(allow) = terminal {
            let stored = self
                .p
                .phone
                .set_terminal_access(device_id, &record.pairing_id, allow);
            // An SSH tunnel is checked only before it opens, so an open one ends here.
            ending_on_removal(allow, stored.map(|_| record.clone()), |key| {
                close_live(&self.p, key)
            })?;
        }
        if let Some(allow) = relay {
            self.p
                .phone
                .set_desktop_relay(device_id, &record.pairing_id, allow)?;
        }
        if let Some(allow) = desktop {
            self.p
                .phone
                .set_desktop_access(device_id, &record.pairing_id, allow)?;
        }
        self.phone_access()
    }

    /// This computer's name for admin commands, and whether a phone may approve one.
    pub(crate) fn owner_run_context(&self) -> (String, bool) {
        let machine = self.p.phone.admin_machine();
        let phone = phone_settings(&self.p).enabled
            && self.registry_store().load().is_ok_and(|registry| {
                registry.devices.iter().any(|d| {
                    d.is_active()
                        && platform_text(&d.device.platform) == "ios"
                        && self
                            .p
                            .phone
                            .admin_allowed(&d.device.device_id, &d.pairing_id)
                })
            });
        (machine, phone)
    }

    pub(crate) fn admin_run(&self, params: &Value) -> Result<Value, HostError> {
        match params.get("op").and_then(Value::as_str) {
            Some("submit") => {
                let on = str_param(params, "on")?;
                let machine = self.p.phone.admin_machine();
                if !on.eq_ignore_ascii_case(&machine) {
                    return Err(HostError::new(
                        "wrong_machine",
                        format!(
                            "this is {machine}; admin run acts only on the computer it runs on (ask a chat on {on} instead)"
                        ),
                    ));
                }
                let settings = phone_settings(&self.p);
                if !settings.enabled {
                    return Err(HostError::new("phone_off", self.p.say(Say::PhoneOff)));
                }
                let approver = self.registry_store().load()?.devices.iter().any(|d| {
                    d.is_active()
                        && platform_text(&d.device.platform) == "ios"
                        && self
                            .p
                            .phone
                            .admin_allowed(&d.device.device_id, &d.pairing_id)
                });
                if !approver {
                    return Err(HostError::new("admin_off", self.p.say(Say::AdminOff)));
                }
                let argv = params
                    .get("argv")
                    .and_then(Value::as_array)
                    .and_then(|items| {
                        items
                            .iter()
                            .map(|item| item.as_str().map(str::to_string))
                            .collect::<Option<Vec<String>>>()
                    })
                    .ok_or_else(|| HostError::params("`argv` is a list of strings"))?;
                let text = |key: &str| params.get(key).and_then(Value::as_str).map(str::to_string);
                let request = AdminRequest {
                    argv,
                    cwd: text("cwd"),
                    reason: text("reason").unwrap_or_default(),
                    agent: text("agent").unwrap_or_default(),
                };
                let id = self.p.phone.admin_submit(request)?;
                Ok(json!({ "id": id, "machine": machine }))
            }
            Some("wait") => {
                let id = str_param(params, "id")?;
                let wait_ms = params
                    .get("waitMs")
                    .and_then(Value::as_u64)
                    .unwrap_or(15_000)
                    .min(15_000);
                match self.p.phone.admin_wait(id, Duration::from_millis(wait_ms)) {
                    Ok(o) => Ok(json!({
                        "state": "finished",
                        "exitCode": o.exit_code,
                        "stdout": o.stdout,
                        "stderr": o.stderr,
                        "truncated": o.truncated,
                        "timedOut": o.timed_out,
                    })),
                    Err(e) if e.code == "still_waiting" => Ok(json!({ "state": "waiting" })),
                    Err(e) => Err(e.into()),
                }
            }
            Some("withdraw") => {
                self.p.phone.admin_withdraw(str_param(params, "id")?);
                Ok(json!({ "ok": true }))
            }
            Some("offers") => Ok(self.p.phone.admin_key_offers()),
            _ => Err(HostError::params(
                "`op` is submit, wait, withdraw or offers",
            )),
        }
    }

    pub(crate) fn phone_typing_done(&self, params: &Value) -> Result<Value, HostError> {
        let id = str_param(params, "requestId")?;
        let state = str_param(params, "state")?;
        let reason = params.get("reason").and_then(Value::as_str).unwrap_or("");
        if self.p.phone.typing().done(id, state, reason) {
            Ok(json!({ "ok": true }))
        } else {
            Err(HostError::new(
                "unknown_request",
                "that typing request is no longer waiting (answered, or it timed out)",
            ))
        }
    }

    pub(crate) fn phone_answer(&self, params: &Value) -> Result<Value, HostError> {
        let ask_id = str_param(params, "askId")?;
        let allow = params
            .get("allow")
            .and_then(Value::as_bool)
            .ok_or_else(|| HostError::params("missing param `allow`"))?;
        if self.p.phone.asks().answer(ask_id, allow) {
            Ok(json!({ "ok": true }))
        } else {
            Err(HostError::new(
                "unknown_ask",
                "that message is no longer waiting (answered, or it timed out)",
            ))
        }
    }
}
