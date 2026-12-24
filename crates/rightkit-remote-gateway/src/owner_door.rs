//! The engine's answers to the gateway's own methods: the `remote.*` and `screen.*` methods of the
//! owner's surfaces, and the approval questions other programs send. The host names its two
//! surfaces and its sentences and verifies which program is calling; the refusal of a program that
//! is not an owner surface, and of a read-only engine, are made here.

use crate::engine_door::{RecoverySurfaces, take_settings};
use crate::{
    Origin, Refusal, agent_secrets, approval_sig, approvals, owner_settings, protected_store,
    screen, unlock,
};
use rightkit_engine_host::gate::Gate;
use rightkit_engine_host::params::{Failure, Reply, opt, req};
use rightkit_job_queue::{JobError, JobResult};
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
    /// Every method [`OwnerDoor::owner`] serves; each is the owner's alone. A method that is not
    /// listed here is not served.
    pub const METHODS: &'static [&'static str] = &[
        APPROVALS_PENDING,
        APPROVALS_DECIDE,
        UNLOCK_DECIDE,
        UNLOCK_PIN_STATUS,
        UNLOCK_PIN_SET,
        SECURITY_RECOVER,
        SECURITY_RECOVER_CHALLENGE,
        OWNER_KEY_STATUS,
        OWNER_KEY_REGISTER,
        OWNER_KEY_ENROL_LOCAL,
        OWNER_KEY_BIND_LOCAL,
        OWNER_KEY_REVOKE,
        OWNER_KEY_CHECK_REVOKE,
        SETTINGS_SET,
        SETTINGS_CHALLENGE,
        SETTINGS_TAKE,
        SECURE_PUT,
        SECURE_LIST,
        SECURE_REMOVE,
        SCREEN_PERMISSIONS_STATUS,
        SCREEN_PERMISSIONS_REQUEST,
        SCREEN_SPOT_CURRENT,
        SCREEN_SPOT_END,
        SCREEN_LEASE_CURRENT,
        SCREEN_LEASE_END,
    ];

    /// An owner-surface method called by the program labelled `label`. `None` when `method` is
    /// not one of [`OwnerDoor::METHODS`].
    ///
    /// # Errors
    ///
    /// `owner_ui_required` or the method's own sentence for a program that may not call it,
    /// `read_only` when another engine owns the computer, or the method's refusal.
    pub fn owner(
        &self,
        gate: &Gate<'_>,
        label: &str,
        method: &str,
        params: &Value,
    ) -> Option<JobResult<Value>> {
        if !Self::METHODS.contains(&method) {
            return None;
        }
        if let Err(refusal) = self.admit(gate, label, method) {
            return Some(Err(refusal));
        }
        self.answer(label, method, params)
            .map_err(JobError::from)
            .transpose()
    }

    /// Recovery and the queued settings changes refuse other programs in their own words.
    fn admit(&self, gate: &Gate<'_>, label: &str, method: &str) -> JobResult<()> {
        let own_words = matches!(
            method,
            SECURITY_RECOVER | SECURITY_RECOVER_CHALLENGE | SETTINGS_TAKE
        );
        if !own_words && label != self.shell && label != self.window {
            return Err(gate.owner_ui_required(method));
        }
        gate.owned(method)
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
///
/// # Errors
///
/// `read_only` when another engine owns the computer, or the question's refusal.
pub fn approval(
    gate: &Gate<'_>,
    label: &str,
    origin: Origin,
    method: &str,
    params: &Value,
) -> Option<JobResult<Value>> {
    if !APPROVAL_QUERY_METHODS.contains(&method) {
        return None;
    }
    if let Err(refusal) = gate.owned(method) {
        return Some(Err(refusal));
    }
    answer_approval(label, origin, method, params)
        .map_err(JobError::from)
        .transpose()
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

    const OWNING: Gate<'static> = Gate {
        app: "Demo",
        owner_surfaces: "the panel",
        read_only: false,
    };

    const SECOND: Gate<'static> = Gate {
        read_only: true,
        ..OWNING
    };

    fn refusal(label: &str, method: &str) -> Option<(String, String)> {
        match DOOR.owner(&OWNING, label, method, &json!({})) {
            Some(Err(error)) => Some((error.code, error.message)),
            _ => None,
        }
    }

    #[test]
    fn queued_changes_and_recovery_are_refused_to_other_callers() {
        assert_eq!(
            refusal("window", SETTINGS_TAKE),
            Some((
                "owner_ui_required".into(),
                "only the shell takes changes".into()
            ))
        );
        assert_eq!(
            refusal("cli", SECURITY_RECOVER_CHALLENGE),
            Some(("unlock_needs_auth".into(), "recovery runs elsewhere".into()))
        );
    }

    #[test]
    fn every_method_is_refused_to_a_program_that_is_not_an_owner_surface() {
        for method in OwnerDoor::METHODS {
            for label in ["cli", "gateway", "unverified", ""] {
                let code = refusal(label, method).map(|(code, _)| code);
                let wanted = match *method {
                    SECURITY_RECOVER | SECURITY_RECOVER_CHALLENGE => "unlock_needs_auth",
                    _ => "owner_ui_required",
                };
                assert_eq!(code.as_deref(), Some(wanted), "{method} for {label:?}");
            }
        }
    }

    #[test]
    fn a_read_only_engine_serves_no_owner_method_and_no_approval_question() {
        for method in OwnerDoor::METHODS {
            let refused = DOOR.owner(&SECOND, "shell", method, &json!({}));
            let code = refused.and_then(Result::err).map(|error| error.code);
            assert_eq!(code.as_deref(), Some("read_only"), "{method}");
        }
        for method in APPROVAL_QUERY_METHODS {
            let refused = approval(&SECOND, "shell", Origin::Local, method, &json!({}));
            let code = refused.and_then(Result::err).map(|error| error.code);
            assert_eq!(code.as_deref(), Some("read_only"), "{method}");
        }
    }

    #[test]
    fn an_owner_surface_is_admitted() {
        for label in ["shell", "window"] {
            let code = refusal(label, UNLOCK_PIN_SET).map(|(code, _)| code);
            assert_eq!(code.as_deref(), Some("invalid_params"));
        }
    }

    #[test]
    fn other_methods_are_not_the_gateways() {
        let params = json!({});
        assert!(
            DOOR.owner(&OWNING, "shell", "profile.list", &params)
                .is_none()
        );
        assert!(approval(&OWNING, "shell", Origin::Local, "profile.list", &params).is_none());
    }
}
