use super::*;

fn publish_trust(service: &Service, object: &mut serde_json::Map<String, Value>) {
    let entries = service.devices_trust();
    let default = service.default_state();
    let mut present = std::collections::HashSet::new();
    if let Some(Value::Array(list)) = object.get_mut("devices") {
        for device in list {
            let fingerprint = device["fingerprint"]
                .as_str()
                .unwrap_or("")
                .to_ascii_lowercase();
            let state = entries
                .iter()
                .find(|e| e.fingerprint == fingerprint)
                .map(|e| e.state)
                .unwrap_or(default);
            device["state"] = json!(state.as_str());
            present.insert(fingerprint);
        }
    }
    let devices: Vec<Value> = entries
        .iter()
        .map(|e| {
            json!({
                "fingerprint": e.fingerprint,
                "label": e.label,
                "alias": e.alias_seen,
                "model": e.model,
                "kind": e.kind,
                "state": e.state.as_str(),
                "present": present.contains(&e.fingerprint),
                "verified": e.proof.as_deref() == Some("certificate"),
                "proof": e.proof,
                "firstSeenMs": e.first_seen_ms,
                "lastSeenMs": e.last_seen_ms,
                "refused": e.refused,
            })
        })
        .collect();
    object.insert(
        "trust".into(),
        json!({"defaultState": default.as_str(), "devices": devices}),
    );
}

const STATE_HEARTBEAT: Duration = Duration::from_secs(9);

impl<H: ShareHost> Supervisor<H> {
    pub(super) fn state_value(&'static self, apply: bool) -> Value {
        let running = self
            .running
            .lock()
            .ok()
            .map(|r| r.is_some())
            .unwrap_or(false);
        let error = self.error.lock().ok().and_then(|e| e.clone());
        let notice = self.notice_slot.lock().ok().and_then(|n| n.clone());
        let mut value = match self.current_service() {
            Some(service) => {
                let snapshot = service.snapshot();
                let mut value = serde_json::to_value(&snapshot).unwrap_or(Value::Null);
                if let Some(object) = value.as_object_mut() {
                    object.insert(
                        "transfers".into(),
                        json!(
                            snapshot
                                .transfers
                                .iter()
                                .map(|transfer| self.transfer_json(transfer))
                                .collect::<Vec<_>>()
                        ),
                    );
                    object.insert(
                        "warnings".into(),
                        json!(
                            snapshot
                                .warnings
                                .iter()
                                .map(|warning| self.host.error_words(warning))
                                .collect::<Vec<_>>()
                        ),
                    );
                }
                value
            }
            None => json!({
                "devices": [], "incoming": [], "transfers": [], "warnings": [],
                "localNetwork": "unknown", "scanning": false,
                "trust": {"defaultState": "ask", "devices": []},
            }),
        };
        if let Some(object) = value.as_object_mut() {
            object.insert("schema".into(), json!(1));
            object.insert("running".into(), json!(running));
            let requests: serde_json::Map<String, Value> = self
                .requests
                .lock()
                .map(|m| {
                    m.iter()
                        .map(|(r, t)| (r.clone(), Value::from(t.clone())))
                        .collect()
                })
                .unwrap_or_default();
            object.insert("sendRequests".into(), Value::Object(requests));
            let failures: serde_json::Map<String, Value> = self
                .failures
                .lock()
                .map(|m| {
                    m.iter()
                        .map(|(r, why)| (r.clone(), Value::from(why.clone())))
                        .collect()
                })
                .unwrap_or_default();
            object.insert("sendFailures".into(), Value::Object(failures));
            let kind = error.as_deref().map(|e| {
                if e.contains(self.host.port_in_use_marker()) {
                    "port_in_use"
                } else if e == self.host.text(Text::WaitingForIdentity) {
                    "waiting_for_identity"
                } else {
                    "start_failed"
                }
            });
            object.insert(
                "errorKind".into(),
                kind.map(Value::from).unwrap_or(Value::Null),
            );
            if let Some(service) = self.current_service() {
                publish_trust(&service, object);
            }
            self.mesh().append_state(object, apply);
            object.insert("chat".into(), self.host.chat_state());
            object.insert(
                "error".into(),
                error.map(Value::from).unwrap_or(Value::Null),
            );
            object.insert(
                "notice".into(),
                notice
                    .map(|(id, text)| json!({"id": id, "text": text}))
                    .unwrap_or(Value::Null),
            );
            object.insert("updatedAt".into(), json!(crate::now_ms()));
        }
        value
    }

    pub(super) fn write_state(&'static self) {
        let mut value = self.state_value(true);
        let stamp = value
            .as_object_mut()
            .and_then(|object| object.remove("updatedAt"));
        let Ok(body) = serde_json::to_vec(&value) else {
            return;
        };
        let mut last = self
            .written
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if last
            .as_ref()
            .is_some_and(|(written, at)| *written == body && at.elapsed() < STATE_HEARTBEAT)
        {
            return;
        }
        if let (Some(stamp), Some(object)) = (stamp, value.as_object_mut()) {
            object.insert("updatedAt".into(), stamp);
        }
        let dir = self.state_dir();
        self.mesh()
            .host
            .removed("create_dir_all", std::fs::create_dir_all(&dir));
        let Ok(bytes) = serde_json::to_vec(&value) else {
            return;
        };
        let file = dir.join(crate::hub_client::STATE_FILE);
        if crate::hub_client::write_plain(&file, &bytes).is_ok() {
            *last = Some((body, Instant::now()));
            self.post(self.host.notifications().state);
        }
    }
}
