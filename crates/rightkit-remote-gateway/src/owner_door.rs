//! The engine's answers to the gateway's own methods: the `remote.*` and `screen.*` methods of the
//! owner's surfaces, and the approval questions other programs send. The host names its two
//! surfaces and its sentences, and verifies which program is calling before it asks.

use crate::engine_door::{RecoverySurfaces, take_settings};
use crate::{
    Origin, Refusal, agent_secrets, approval_sig, approvals, owner_settings, protected_store,
    screen, unlock,
};
use rightkit_engine_host::params::{Failure, Reply, opt, req};
use serde_json::{Value, json};

pub const APPROVALS_PENDING: &str = "remote.approvals.pending";
pub const APPROVALS_DECIDE: &str = "remote.approvals.decide";
pub const UNLOCK_DECIDE: &str = "remote.unlock.decide";
pub const UNLOCK_PIN_STATUS: &str = "remote.unlock.pin.status";
pub const UNLOCK_PIN_SET: &str = "remote.unlock.pin.set";
pub const SECURITY_RECOVER: &str = "remote.security.recover";
pub const SECURITY_RECOVER_CHALLENGE: &str = "remote.security.recover.challenge";
pub const OWNER_KEY_STATUS: &str = "remote.owner.key.status";
pub const OWNER_KEY_REGISTER: &str = "remote.owner.key.register";
pub const OWNER_KEY_ENROL_LOCAL: &str = "remote.owner.key.enrol.local";
pub const OWNER_KEY_BIND_LOCAL: &str = "remote.owner.key.bind.local";
pub const OWNER_KEY_REVOKE: &str = "remote.owner.key.revoke";
pub const OWNER_KEY_CHECK_REVOKE: &str = "remote.owner.key.check.revoke";
pub const SETTINGS_SET: &str = "remote.settings.set";
pub const SETTINGS_CHALLENGE: &str = "remote.settings.challenge";
pub const SETTINGS_TAKE: &str = "remote.settings.take";
pub const SECURE_PUT: &str = "remote.secure.put";
pub const SECURE_LIST: &str = "remote.secure.list";
pub const SECURE_REMOVE: &str = "remote.secure.remove";
pub const SCREEN_PERMISSIONS_STATUS: &str = "screen.permissions.status";
pub const SCREEN_PERMISSIONS_REQUEST: &str = "screen.permissions.request";
pub const SCREEN_SPOT_CURRENT: &str = "screen.spot.current";
pub const SCREEN_SPOT_END: &str = "screen.spot.end";
pub const SCREEN_LEASE_CURRENT: &str = "screen.lease.current";
pub const SCREEN_LEASE_END: &str = "screen.lease.end";

/// The methods [`approval`] serves.
pub const APPROVAL_QUERY_METHODS: &[&str] = &[
    "remote.approvals.request",
    "remote.approvals.outcome",
    "remote.approvals.take",
    "remote.approvals.session",
    "remote.approvals.revoke",
    "remote.settings.protected",
];

fn refused(r: Refusal) -> Failure {
    Failure::Coded(r.code, r.message)
}

/// The owner's two surfaces by their caller labels, and what others are told.
#[derive(Clone, Copy, Debug)]
pub struct OwnerDoor<'a> {
    /// The always-running desktop shell.
    pub shell: &'a str,
    /// The settings window.
    pub window: &'a str,
    pub recovery_refused: &'a str,
    pub take_refused: &'a str,
}

impl OwnerDoor<'_> {
    /// An owner-surface method called by the program labelled `label`. `None` when `method` is
    /// not one of the gateway's.
    pub fn owner(&self, label: &str, method: &str, params: &Value) -> Option<Reply> {
        self.answer(label, method, params).transpose()
    }

    fn answer(&self, label: &str, method: &str, params: &Value) -> Result<Option<Value>, Failure> {
        let shell = label == self.shell;
        let window = label == self.window;
        let surfaces = [self.shell, self.window];
        let recovery = RecoverySurfaces {
            labels: &surfaces,
            refused: self.recovery_refused,
        };
        let reply = match method {
            APPROVALS_PENDING => approvals::pending_rows().map_err(refused)?,
            APPROVALS_DECIDE => approvals_decide(params)?,
            UNLOCK_DECIDE => unlock_decide(params)?,
            UNLOCK_PIN_STATUS => {
                let set = unlock::pin_is_set().map_err(refused)?;
                let lost = unlock::pin_is_lost().map_err(refused)?;
                json!({ "set": set, "lost": lost })
            }
            UNLOCK_PIN_SET => {
                let pin: String = req(params, "pin")?;
                let current: Option<String> = opt(params, "current")?;
                unlock::pin_set(&pin, current.as_deref()).map_err(refused)?;
                json!({ "set": true })
            }
            SECURITY_RECOVER => recovery.recover(params, label)?,
            SECURITY_RECOVER_CHALLENGE => recovery.challenge(label)?,
            OWNER_KEY_STATUS => {
                let mut status = approval_sig::status().map_err(refused)?;
                approval_sig::add_bind_offer(&mut status, params["offer"].as_bool() == Some(true));
                status
            }
            OWNER_KEY_REGISTER => approval_sig::register(params, shell).map_err(refused)?,
            OWNER_KEY_ENROL_LOCAL => {
                approval_sig::enrol_owner_check_key(params, shell, window).map_err(refused)?
            }
            OWNER_KEY_BIND_LOCAL => {
                approval_sig::bind_owner_check_key(params, shell, window).map_err(refused)?
            }
            OWNER_KEY_REVOKE => approval_sig::revoke(params, shell).map_err(refused)?,
            OWNER_KEY_CHECK_REVOKE => {
                approval_sig::revoke_owner_check_key(params, shell, window).map_err(refused)?
            }
            SETTINGS_SET => settings_set(params)?,
            SETTINGS_CHALLENGE => {
                let key: String = req(params, "key")?;
                let value = params.get("value").cloned().unwrap_or(Value::Null);
                owner_settings::challenge(&key, &value).map_err(refused)?
            }
            SETTINGS_TAKE => take_settings(label, self.shell, self.take_refused)?,
            SECURE_PUT => agent_secrets::put(params).map_err(refused)?,
            SECURE_LIST => agent_secrets::list().map_err(refused)?,
            SECURE_REMOVE => {
                let id: String = req(params, "id")?;
                agent_secrets::remove(&id).map_err(refused)?
            }
            SCREEN_PERMISSIONS_STATUS => screen::permissions_status(),
            SCREEN_PERMISSIONS_REQUEST => {
                let grant: String = req(params, "grant")?;
                screen::permissions_request(&grant).map_err(refused)?
            }
            SCREEN_SPOT_CURRENT => screen::spot_current(),
            SCREEN_SPOT_END => {
                let id: String = req(params, "id")?;
                let outcome: String = req(params, "outcome")?;
                screen::spot_end(&id, &outcome).map_err(refused)?
            }
            SCREEN_LEASE_CURRENT => screen::lease_current(),
            SCREEN_LEASE_END => screen::lease_end(),
            _ => return Ok(None),
        };
        Ok(Some(reply))
    }
}

fn approvals_decide(p: &Value) -> Reply {
    let id: String = req(p, "id")?;
    let approve: bool = req(p, "approve")?;
    let digest: String = req(p, "digest")?;
    let method: Option<String> = opt(p, "method")?;
    let pin: Option<String> = opt(p, "pin")?;
    let decided = approvals::decide_signed(
        &id,
        approve,
        &digest,
        method.as_deref(),
        pin.as_deref(),
        p.get("sig"),
    )
    .map_err(refused)?;
    Ok(json!({ "id": id, "approve": approve, "decided": decided }))
}

fn unlock_decide(p: &Value) -> Reply {
    let id: String = req(p, "id")?;
    let approve: bool = req(p, "approve")?;
    let digest: String = req(p, "digest")?;
    let method: Option<String> = opt(p, "method")?;
    let pin: Option<String> = opt(p, "pin")?;
    let decided = unlock::decide_signed(
        &id,
        approve,
        &digest,
        method.as_deref(),
        pin.as_deref(),
        p.get("sig"),
    )
    .map_err(refused)?;
    Ok(json!({ "id": id, "approve": approve, "decided": decided }))
}

fn settings_set(p: &Value) -> Reply {
    let key: String = req(p, "key")?;
    let pin: Option<String> = opt(p, "pin")?;
    let challenge: Option<String> = opt(p, "challenge")?;
    let sig = p.get("sig").cloned();
    let value = p.get("value").cloned().unwrap_or(Value::Null);
    owner_settings::request(
        &key,
        &value,
        pin.as_deref(),
        challenge.as_deref(),
        sig.as_ref(),
    )
    .map_err(refused)?;
    Ok(json!({ "queued": true, "key": key }))
}

/// An approval question from the program labelled `label`, which reached the engine by the door
/// `origin`. `None` when `method` is not one of [`APPROVAL_QUERY_METHODS`].
pub fn approval(label: &str, origin: Origin, method: &str, params: &Value) -> Option<Reply> {
    answer_approval(label, origin, method, params).transpose()
}

fn answer_approval(
    label: &str,
    origin: Origin,
    method: &str,
    p: &Value,
) -> Result<Option<Value>, Failure> {
    let reply = match method {
        "remote.approvals.request" => {
            let kind: String = req(p, "kind")?;
            let scope: String = req(p, "scope")?;
            let bind: String = opt::<String>(p, "bind")?.unwrap_or_default();
            let summary: String = req(p, "summary")?;
            let client: String = opt::<String>(p, "client")?.unwrap_or_default();
            approvals::serve_request(label, &client, origin, &kind, &scope, &bind, &summary)
                .map_err(refused)?
        }
        "remote.approvals.outcome" => {
            let id: String = req(p, "id")?;
            approvals::serve_outcome(&id).map_err(refused)?.to_json()
        }
        "remote.approvals.take" => {
            let tool: String = req(p, "tool")?;
            let bind: String = req(p, "bind")?;
            let id: String = req(p, "id")?;
            approvals::serve_take(label, origin, &tool, &bind, &id).map_err(refused)?
        }
        "remote.approvals.session" => {
            let family: String = req(p, "family")?;
            let client: String = opt::<String>(p, "client")?.unwrap_or_default();
            let active = approvals::serve_session(origin, &client, &family).map_err(refused)?;
            json!({ "active": active })
        }
        "remote.approvals.revoke" => {
            let family: String = req(p, "family")?;
            let removed = approvals::serve_revoke(&family).map_err(refused)?;
            json!({ "removed": removed })
        }
        "remote.settings.protected" => protected_store::serve().map_err(refused)?,
        _ => return Ok(None),
    };
    Ok(Some(reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOOR: OwnerDoor<'static> = OwnerDoor {
        shell: "shell",
        window: "window",
        recovery_refused: "recovery runs elsewhere",
        take_refused: "only the shell takes changes",
    };

    fn refusal(label: &str, method: &str) -> Option<(&'static str, String)> {
        match DOOR.owner(label, method, &json!({})) {
            Some(Err(Failure::Coded(code, message))) => Some((code, message)),
            _ => None,
        }
    }

    #[test]
    fn queued_changes_and_recovery_are_refused_to_other_callers() {
        assert_eq!(
            refusal("window", SETTINGS_TAKE),
            Some(("owner_ui_required", "only the shell takes changes".into()))
        );
        assert_eq!(
            refusal("cli", SECURITY_RECOVER_CHALLENGE),
            Some(("unlock_needs_auth", "recovery runs elsewhere".into()))
        );
    }

    #[test]
    fn other_methods_are_not_the_gateways() {
        assert!(DOOR.owner("shell", "profile.list", &json!({})).is_none());
        assert!(approval("shell", Origin::Local, "profile.list", &json!({})).is_none());
    }
}
