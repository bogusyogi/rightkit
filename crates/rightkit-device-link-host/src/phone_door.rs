//! The phone door: one request line from a paired phone or computer, checked, routed and answered.

use std::sync::Arc;
use std::time::Instant;

use rightkit_fs::digest::hex;
use rightkit_mesh::devicelink::guest_duty::{
    device_label as device_name, platform_word as platform_text,
};
use rightkit_mesh::devicelink::host_support::{
    wipe_browser_text, wipe_google_grant, wipe_password,
};
use rightkit_mesh::devicelink::{PairedDevice, RegistryStore, phone_service, policy};
use rightkit_mesh::link_call::{read_line_request, refusal_answer};
use rightkit_mesh::{BlockingStream, StreamService};
use serde_json::{Value, json};

use crate::consts::{MESH_CALL_WAIT, SLOW_REQUEST_MS};
use crate::error::HostError;
use crate::inbound::{answer_of, send_answer};
use crate::log;
use crate::peer_calls::{
    serve_chat, serve_duty, serve_google_install, serve_relay, serve_sync, serve_usage,
};
use crate::ports::{Ports, Say};
use crate::settings;
use crate::util::{audit, now_ms, short};

/// Serves [`HostNames::alpn_phone`](crate::HostNames::alpn_phone).
pub(crate) struct PhoneService {
    pub(crate) store: RegistryStore,
    pub(crate) p: Arc<Ports>,
}

impl PhoneService {
    fn guest_seen(&self, device_id: &str) {
        self.store.note_guest_seen(device_id);
    }

    fn handle(&self, caller: &phone_service::Caller, request: &Value) -> Result<Value, HostError> {
        self.p
            .phone
            .handle(caller, &settings::phone_settings(&self.p), request)
            .map_err(HostError::from)
    }

    fn chat_send(
        &self,
        caller: &phone_service::Caller,
        request: &Value,
    ) -> Result<Value, HostError> {
        let mut send = || self.handle(caller, request);
        match self.p.live.own_id() {
            Some(computer) => self.p.owner.chat_send(
                Some(&computer),
                &caller.device_id,
                &request["params"],
                &mut send,
            ),
            None => send(),
        }
    }

    fn chat_read(
        &self,
        caller: &phone_service::Caller,
        request: &Value,
    ) -> Result<Value, HostError> {
        let answer = self.handle(caller, request)?;
        self.p.owner.chat_was_read(&caller.device_id, &answer);
        Ok(answer)
    }

    fn emit(
        &self,
        device_id: &str,
        method: &str,
        outcome: &Result<Value, HostError>,
        started: Instant,
    ) {
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let known = [
            "phone.hello",
            "chat.list",
            "chat.read",
            "usage.read",
            "chat.send",
            "chat.peers",
            "chat.deliver",
            "chat.said",
            "chat.receipt",
            "chat.trace",
            "ledger.history",
            "activity.lease",
            "send.text",
            "send.files.begin",
            "send.files.chunk",
            "send.files.end",
            "send.files.cancel",
            "admin.pending",
            "admin.approve",
            "admin.deny",
            "admin.status",
            "confirm.challenge",
            "confirm.approve",
            "confirm.deny",
            "approvals.pending",
            "approvals.challenge",
            "approvals.approve",
            "approvals.deny",
            "approvals.attachment",
            "browser.pending",
            "browser.challenge",
            "browser.approve",
            "browser.deny",
            "browser.sessions",
            "browser.frame",
            "browser.input",
            "browser.done",
            "spot.current",
            "spot.frame",
            "spot.input",
            "spot.end",
            "receive.list",
            "receive.take",
            "receive.ack",
            "google.install",
            "presence.report",
            "alert.show",
            "alert.clear",
            "alert.dismiss",
            "alert.snooze",
            "sync.key.begin",
            "sync.key.reveal",
            "sync.key.transfer",
            "sync.wipe",
            "task.relay",
            "task.relay.result",
            "task.relay.cancel",
        ];
        let method = if known.contains(&method) || self.p.work.assistant_serves(method) {
            method
        } else {
            "unknown"
        };
        let state = match outcome {
            Ok(value) if method.starts_with("chat.") => value["state"]
                .as_str()
                .or_else(|| value["status"].as_str())
                .filter(|s| {
                    matches!(
                        *s,
                        "delivered"
                            | "queued"
                            | "sent"
                            | "held"
                            | "refused"
                            | "unsupported"
                            | "unknown"
                    )
                })
                .map(str::to_string),
            _ => None,
        };
        let mut payload = match outcome {
            Ok(_) => json!({ "deviceId": device_id, "method": method, "ok": true }),
            Err(e) => {
                json!({ "deviceId": device_id, "method": method, "ok": false, "reason": e.code })
            }
        };
        payload["durationMs"] = json!(duration_ms);
        if let Some(state) = state {
            payload["state"] = json!(state);
        }
        let routine = match method {
            "send.files.chunk" => duration_ms < SLOW_REQUEST_MS,
            "activity.lease" | "browser.frame" | "browser.input" | "chat.read" | "chat.list"
            | "chat.peers" | "usage.read" => true,
            _ => false,
        };
        if routine && outcome.is_ok() {
            return;
        }
        self.p.emit("device.phone.request", payload);
    }

    /// Route one request of a paired device. The order of the branches is the order of the checks.
    fn route(
        &self,
        record: &PairedDevice,
        caller: &phone_service::Caller,
        method: &str,
        request: &Value,
    ) -> Result<Value, HostError> {
        let p = &self.p;
        let guest = record.is_guest();
        if guest && (method.starts_with("admin.") || method.starts_with("approvals.")) {
            audit(
                "guest.refused",
                json!({
                    "door": "phone",
                    "device": short(&caller.device_id),
                    "reason": "admin_path",
                }),
            );
            Err(HostError::new(
                "forbidden",
                "a cloud agent has no admin path; that is for the owner's phone",
            ))
        } else if guest && !guest_may_call(method) {
            audit(
                "guest.refused",
                json!({
                    "door": "phone",
                    "device": short(&caller.device_id),
                    "reason": "method_not_listed",
                }),
            );
            Err(HostError::new(
                "forbidden",
                "a cloud agent may not call this method",
            ))
        } else if p.work.assistant_serves(method) {
            let empty = json!({});
            let params = request
                .get("params")
                .filter(|p| p.is_object())
                .unwrap_or(&empty);
            p.work.assistant(
                record,
                &p.root,
                caller,
                settings::phone_settings(p).enabled,
                method,
                params,
            )
        } else if method == "ledger.history" {
            ledger_history(p, record, request)
        } else if method == "usage.read" && !policy::is_phone_platform(&caller.platform) {
            serve_usage(p, record)
        } else if rightkit_chat_bridge::chat::mesh::METHODS.contains(&method) {
            serve_chat(p, record, method, request)
        } else if method == "google.install" {
            serve_google_install(p, record, request)
        } else if matches!(
            method,
            "presence.report" | "alert.show" | "alert.clear" | "alert.dismiss" | "alert.snooze"
        ) {
            serve_duty(p, record, method, request)
        } else if p.names.sync_methods.contains(&method) {
            serve_sync(p, record, method, request)
        } else if matches!(
            method,
            "task.relay" | "task.relay.result" | "task.relay.cancel"
        ) {
            serve_relay(p, record, method, request)
        } else if method == "activity.lease" {
            Ok(activity_lease_phone(p, caller))
        } else if method.starts_with("browser.") {
            let empty = json!({});
            let params = request
                .get("params")
                .filter(|p| p.is_object())
                .unwrap_or(&empty);
            p.phone
                .browser(caller, method, params)
                .map_err(HostError::from)
        } else if method == "chat.send" {
            self.chat_send(caller, request)
        } else if method == "chat.read" {
            self.chat_read(caller, request)
        } else if method.starts_with("receive.") && !settings::phone_receive_enabled(p) {
            Err(HostError::new(
                "phone_receive_off",
                p.say(Say::PhoneReceiveOff),
            ))
        } else {
            self.handle(caller, request)
        }
    }
}

impl StreamService for PhoneService {
    fn serve(&self, peer: [u8; 32], mut stream: BlockingStream) {
        stream.control().set_timeout(MESH_CALL_WAIT);
        let Some(request) = read_line_request(&mut stream, phone_service::LINE_MAX) else {
            return;
        };
        let key = hex(&peer);
        let record = self.store.load().map(|r| {
            r.devices
                .into_iter()
                .find(|d| d.is_active() && d.public_key == key)
        });
        let answer = match (record, request) {
            (Err(error), _) => {
                log::step_failed("device.link.peer_lookup", error);
                audit(
                    "link.peer_refused",
                    json!({ "door": "phone", "reason": "state_unavailable" }),
                );
                refusal_answer("state_unavailable", &self.p.say(Say::ListUnreadable), true)
            }
            (Ok(None), _) => {
                audit(
                    "link.peer_refused",
                    json!({ "door": "phone", "reason": "not_paired" }),
                );
                refusal_answer("forbidden", "not a paired device", false)
            }
            (Ok(Some(_)), Err(())) => refusal_answer("malformed", "bad request line", false),
            (Ok(Some(record)), Ok(mut request)) => {
                let caller = phone_service::Caller {
                    device_id: record.device.device_id.clone(),
                    pairing_id: record.pairing_id.clone(),
                    name: device_name(&record.device),
                    platform: platform_text(&record.device.platform),
                };
                let method = request["method"].as_str().unwrap_or("").to_string();
                let started = Instant::now();
                let guest = record.is_guest();
                let outcome = self.route(&record, &caller, &method, &request);
                let outcome = if method == "phone.hello" {
                    outcome.map(|mut hello| {
                        if let (false, Some(folder), Some(send)) = (
                            record.is_guest(),
                            self.p.share.headless_folder(),
                            hello.get_mut("send").and_then(Value::as_object_mut),
                        ) {
                            send.insert("folder".into(), json!(folder.to_string_lossy()));
                        }
                        self.p.work.trim_hello(hello, &record, &self.p.root)
                    })
                } else {
                    outcome
                };
                wipe_password(&mut request);
                wipe_browser_text(&mut request);
                wipe_google_grant(&mut request);
                if guest && outcome.is_ok() && !guest_keepalive(&method) {
                    self.guest_seen(&caller.device_id);
                }
                self.emit(&caller.device_id, &method, &outcome, started);
                answer_of(outcome)
            }
        };
        stream.control().set_timeout(MESH_CALL_WAIT);
        send_answer(&mut stream, &answer);
    }
}

const GUEST_PHONE_METHODS: [&str; 5] = [
    "phone.hello",
    "chat.list",
    "chat.read",
    "chat.send",
    "activity.lease",
];

fn guest_keepalive(method: &str) -> bool {
    matches!(method, "phone.hello" | "activity.lease")
}

fn guest_may_call(method: &str) -> bool {
    !matches!(method, "chat.said" | "chat.trace")
        && (GUEST_PHONE_METHODS.contains(&method)
            || rightkit_chat_bridge::chat::mesh::METHODS.contains(&method)
            || method.starts_with("browser."))
}

/// Who may read this computer's chat history: the gate of `sync.*`. A pairing alone, a reversible
/// grant and a computer whose `admit` the owner removed are refused.
fn history_gate(record: &PairedDevice, now_ms: u64) -> Result<(), HostError> {
    if !policy::is_own_computer(record) {
        return Err(HostError::new(
            "forbidden",
            "history is shared with paired computers only",
        ));
    }
    let rule =
        policy::authorize(record, now_ms).map_err(|why| HostError::new("not_granted", why))?;
    if rule != "owner" {
        return Err(HostError::new(
            "not_granted",
            "history is shared with your own computers only",
        ));
    }
    Ok(())
}

fn ledger_history(p: &Ports, record: &PairedDevice, request: &Value) -> Result<Value, HostError> {
    history_gate(record, now_ms())?;
    let cursor = match request.get("params").and_then(|p| p.get("cursor")) {
        None | Some(Value::Null) => serde_json::Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => return Err(HostError::params("`cursor` is an object")),
    };
    p.work.history(&cursor)
}

fn activity_lease_phone(p: &Ports, caller: &phone_service::Caller) -> Value {
    let client = format!("phone-{}", caller.device_id);
    json!({ "recorded": p.app.lease(&client) })
}

#[cfg(test)]
mod history_gate_tests {
    use rightkit_mesh::devicelink::PairedDevice;
    use serde_json::{Value, json};

    use super::history_gate;

    fn record(platform: &str, grants: Value, admit: bool, denied: bool) -> PairedDevice {
        serde_json::from_value(json!({
            "schema_version": 1,
            "pairing_id": "pairing-1",
            "device": { "schema_version": 1, "device_id": "d1", "platform": platform },
            "public_key": "00",
            "paired_at_ms": 1,
            "revision": 1,
            "state": { "state": "active" },
            "grants": grants,
            "grants_expire_at_ms": null,
            "manage_peers": false,
            "admit": admit,
            "admit_denied": denied,
        }))
        .expect("a registry record")
    }

    fn refusal(record: &PairedDevice) -> Option<String> {
        history_gate(record, 2).err().map(|e| e.code)
    }

    #[test]
    fn history_is_read_only_by_an_admitted_computer() {
        let not_granted = Some("not_granted".to_string());
        assert_eq!(refusal(&record("mac", json!([]), true, false)), None);
        assert_eq!(
            refusal(&record("mac", json!([]), false, false)),
            not_granted
        );
        assert_eq!(
            refusal(&record("mac", json!(["reversible"]), false, false)),
            not_granted
        );
        // `admit` removed (`set_admit(false)`).
        assert_eq!(refusal(&record("mac", json!([]), false, true)), not_granted);
        assert_eq!(
            refusal(&record("ios", json!([]), true, false)),
            Some("forbidden".to_string())
        );
    }
}
