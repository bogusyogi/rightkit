//! Carrying this computer's Google sign-in to the always-on computer, and keeping one carried here.

use std::sync::Arc;

use serde_json::Value;

use crate::error::HostError;
use crate::ports::{Ports, Say};
use crate::shared::Shared;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn google_install_here(p: &Ports, request: &Value) -> Result<Value, HostError> {
    p.owner.google_allowed()?;
    let token = request
        .get("params")
        .and_then(|params| params.get("refreshToken"))
        .and_then(Value::as_str)
        .ok_or_else(|| HostError::params("missing param `refreshToken`"))?;
    p.owner.google_install(token)?;
    Ok(serde_json::json!({ "installed": true }))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn google_install_here(p: &Ports, _request: &Value) -> Result<Value, HostError> {
    Err(HostError::new(
        "google_not_built",
        p.say(Say::GoogleNotBuiltHere),
    ))
}

impl Shared {
    /// The token leaves this computer only once the owner approved this computer, account and
    /// fingerprint; the copy made for the call is wiped after it.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn google_carry(self: &Arc<Self>, params: &Value) -> Result<Value, HostError> {
        use rightkit_fs::digest::sha256_bytes;
        use rightkit_mesh::devicelink::guest_duty::device_label as device_name;
        use rightkit_mesh::devicelink::host_support::wipe_refresh_token;
        use serde_json::json;

        use crate::error::str_param;
        use crate::peer_calls::{paired_computers, peer_call, state_unavailable};
        use crate::util::{audit, now_ms, short};

        let device_id = str_param(params, "deviceId")?;
        let computer: String = paired_computers(&self.p)
            .transpose()
            .map_err(state_unavailable)?
            .unwrap_or_default()
            .into_iter()
            .find(|(id, _)| id == device_id)
            .map(|(_, name)| name.chars().take(120).collect())
            .ok_or_else(|| HostError::new("unknown_device", "that computer is not paired"))?;
        let grant =
            self.p.owner.google_pending()?.ok_or_else(|| {
                HostError::new("google_no_sign_in", self.p.say(Say::GoogleNoSignIn))
            })?;
        let email = if grant.email().is_empty() {
            "(account not named)"
        } else {
            grant.email()
        };
        let fingerprint: String = sha256_bytes(grant.refresh_token().as_bytes())
            .chars()
            .take(8)
            .collect();
        let operation = json!({
            "app": self.p.say(Say::CardApp),
            "action": "Carry the Google sign-in to the always-on computer",
            "target": { "computer": computer, "deviceId": device_id },
            "params": {
                "account": email,
                "fingerprint": fingerprint,
                "access": "reads Gmail and Calendar, read only",
            },
        });
        let core = self.core()?;
        let own = core.identity.device();
        let Some(id) = params
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 256)
        else {
            let stem: String = device_id
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .take(8)
                .collect();
            let request_id = format!("google-carry-{stem}-{}", now_ms());
            let queued = self.p.phone.approval_submit(
                &own.device_id,
                &device_name(own),
                &request_id,
                &operation,
                None,
            )?;
            self.emit(
                "chat.confirm",
                json!({ "id": queued["id"], "kind": "approval", "outcome": "requested" }),
            );
            return Ok(json!({
                "state": "pending", "id": queued["id"], "expiresMs": queued["expiresMs"],
                "operationHash": queued["operationHash"], "payloadHash": queued["payloadHash"],
                "email": email, "computer": computer,
            }));
        };
        let own_id = own.device_id.clone();
        let status = self
            .p
            .phone
            .approval_status(id, &operation, &|sender, _pairing| sender == own_id)?;
        if status["state"] != "pending" {
            self.emit(
                "chat.confirm",
                json!({ "id": id, "kind": "approval", "outcome": status["state"] }),
            );
        }
        if status["state"] != "approved" {
            return Ok(status);
        }
        let mut body = json!({ "refreshToken": grant.refresh_token() });
        let sent = peer_call(&self.p, device_id, "google.install", &body);
        wipe_refresh_token(&mut body);
        let installed = match sent {
            Ok(answer) if answer["installed"] == json!(true) => Ok(()),
            Ok(_) => Err((
                "install_unconfirmed".to_string(),
                "the computer did not confirm the install".to_string(),
                true,
            )),
            Err(failure) => Err((failure.code, failure.message, failure.may_have_arrived)),
        };
        match installed {
            Ok(()) => {
                audit(
                    "google.carry",
                    json!({ "device": short(device_id), "outcome": "carried" }),
                );
                let forgotten_here = self.p.owner.google_forget();
                Ok(json!({
                    "state": "carried", "email": email, "forgottenHere": forgotten_here,
                }))
            }
            Err((code, message, may_have_arrived)) => {
                audit(
                    "google.carry",
                    json!({ "device": short(device_id), "outcome": code }),
                );
                Ok(json!({
                    "state": "failed", "code": code, "message": message,
                    "mayHaveArrived": may_have_arrived,
                }))
            }
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(crate) fn google_carry(self: &Arc<Self>, _params: &Value) -> Result<Value, HostError> {
        Err(HostError::new(
            "google_not_built",
            self.p.say(Say::GoogleNotBuiltCarry),
        ))
    }
}
