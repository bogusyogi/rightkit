//! The system SSH agent (P6.7): the socket the owner's own `ssh` and `git` use. Off until the owner switches it on,
//! which needs the owner check; every signature then waits for the owner's approval in the same queue as an agent's.
//! It lists the `SshKey` items marked exposable, and nothing while the vault is locked or access is halted.
//!
//! The switch is a marker file beside the halt marker, so the socket is back after a restart before the first unlock
//! (and lists nothing until then).

use std::path::PathBuf;

use rightkit_password_vault::engine::{Caller, Channel, JobResult, VaultAccess};
use rightkit_password_vault::Vault;
use rightkit_vault_ssh::{
    ApprovalOutcome, ApprovalPrompt, Approver, KeyEntry, KeySource, Refusal, Signature,
    SystemAgent, SystemAgentError,
};
use serde_json::{json, Value};

use super::*;

/// The principal a system agent's approval is filed under. No paired principal can have it (theirs start `ag_`).
pub(super) const SYSTEM_PRINCIPAL: &str = "system_ssh";

/// `{enabled, socket?}`.
pub(super) const GET: &str = "vault.agent.ssh_system";
/// `{enabled, password?}`.
pub(super) const SET: &str = "vault.agent.ssh_system.set";

fn exposable(vault: &Vault) -> Vec<KeyEntry> {
    vault
        .list()
        .unwrap_or_default()
        .iter()
        .filter_map(|item| ssh_entry(vault, &item.id))
        .filter(|entry| entry.exposable)
        .collect()
}

struct Keys(Weak<Core>);

impl KeySource for Keys {
    fn keys(&self) -> Result<Vec<KeyEntry>, Refusal> {
        let core = self.0.upgrade().ok_or(Refusal::Locked)?;
        core.ssh_write(|vault, inner, _now| {
            if inner.data.halted {
                return Err(Refusal::Locked);
            }
            if !inner.data.system_ssh {
                return Ok(Vec::new());
            }
            Ok(exposable(vault))
        })
    }

    fn with_secret(
        &self,
        key_id: &str,
        f: &mut dyn FnMut(&[u8]) -> Result<Signature, Refusal>,
    ) -> Result<Signature, Refusal> {
        let core = self.0.upgrade().ok_or(Refusal::Locked)?;
        core.ssh_write(|vault, inner, now| {
            if inner.data.halted {
                return Err(Refusal::Locked);
            }
            if !inner.data.system_ssh {
                return Err(Refusal::UnknownKey);
            }
            let entry = exposable(vault)
                .into_iter()
                .find(|e| e.key_id == key_id)
                .ok_or(Refusal::UnknownKey)?;
            let seed = read_seed(vault, key_id).ok_or(Refusal::KeyMaterial)?;
            let signature = f(&seed)?;
            // No receipt, no signature.
            add_receipt(
                inner,
                now,
                ReceiptSeed {
                    principal_id: SYSTEM_PRINCIPAL,
                    request_id: "",
                    task_id: "ssh",
                    service: &entry.comment,
                    connector: "ssh",
                    action: "system_sign",
                    target: "",
                    method: "SIGN",
                    path: &ssh_fingerprint(&entry.public_blob),
                    decision: Some("approved_by_owner".to_string()),
                    status: RStatus::Ok,
                },
            )
            .map_err(|_| Refusal::Internal)?;
            Ok(signature)
        })
    }
}

struct Ask(Weak<Core>);

impl Approver for Ask {
    fn approve(&self, prompt: &ApprovalPrompt) -> ApprovalOutcome {
        let Some(core) = self.0.upgrade() else {
            return ApprovalOutcome::Unavailable;
        };
        match core.file_system_ssh(prompt) {
            Ok(request_id) => core.await_ssh_decision(&request_id),
            Err(_) => ApprovalOutcome::Unavailable,
        }
    }
}

impl Core {
    fn file_system_ssh(&self, prompt: &ApprovalPrompt) -> Result<String, Refusal> {
        let request_id = random_hex("rq_", 16).map_err(|_| Refusal::Internal)?;
        let data = hex(&prompt.data_sha256);
        let lines = prompt.lines();
        self.ssh_write(|_vault, inner, now| {
            if inner.data.halted {
                return Err(Refusal::Locked);
            }
            let waiting = inner
                .pending
                .iter()
                .filter(|p| p.state == ReqState::Pending && p.principal_id == SYSTEM_PRINCIPAL)
                .count();
            if waiting >= PENDING_PER_PRINCIPAL || inner.pending.len() >= PENDING_TOTAL {
                return Err(Refusal::RateLimited);
            }
            let host = prompt
                .host_key_fingerprint
                .clone()
                .unwrap_or_else(|| "unverified".to_string());
            inner.pending.push(Pending {
                request_id: request_id.clone(),
                principal_id: SYSTEM_PRINCIPAL.to_string(),
                alias: clean_text(&prompt.key_comment, 64),
                resource_id: prompt.key_id.clone(),
                connector: "ssh".to_string(),
                action: "system_sign".to_string(),
                host,
                method: "SIGN".to_string(),
                path: prompt.key_fingerprint.clone(),
                exact: true,
                claimed_target: prompt
                    .claimed
                    .as_ref()
                    .map(|c| clean_text(&format!("{}@{}", c.username, c.service), 120)),
                // The system agent's requester states no reason; what is known is in `lines`, under `checked`.
                reason: "(SSH states no reason)".to_string(),
                task_id: "ssh".to_string(),
                requested_seconds: None,
                plan_hash: sha_hex(&["ward-system-ssh/1", &request_id, &prompt.key_id, &data]),
                created_at: now,
                expires_at: now.saturating_add(SSH_APPROVAL_SECS),
                state: ReqState::Pending,
                settled_at: 0,
                grant_expires_at: None,
                once: None,
                ssh: true,
                asked: None,
                grant_id: None,
                lines: lines.clone(),
                write: None,
            });
            Ok(())
        })?;
        Ok(request_id)
    }

    fn switch_marker(&self) -> Option<PathBuf> {
        self.halt_marker
            .as_ref()
            .map(|p| p.with_extension("ssh-system"))
    }

    fn socket_path(&self) -> Option<PathBuf> {
        self.halt_marker
            .as_ref()
            .and_then(|p| p.parent())
            .map(|dir| dir.join("ssh-system").join("agent.sock"))
    }

    fn start_system_ssh(self: &Arc<Self>) -> Result<(), SystemAgentError> {
        let path = self.socket_path().ok_or(SystemAgentError::BadPath)?;
        let mut slot = lock(&self.system_ssh);
        if slot.as_ref().is_some_and(SystemAgent::is_running) {
            return Ok(());
        }
        // The old one removes its socket as it goes, so it goes before the new one binds.
        drop(slot.take());
        let core = Arc::downgrade(self);
        *slot = Some(SystemAgent::start(&path, Keys(core.clone()), Ask(core))?);
        Ok(())
    }

    /// At start-up: the socket comes back if the owner left the switch on.
    pub(super) fn restore_system_ssh(self: &Arc<Self>) {
        if self.switch_marker().is_some_and(|m| m.exists()) {
            // The next `get` says it is not running.
            let _started = self.start_system_ssh();
        }
    }

    fn system_ssh_state(&self) -> Value {
        let slot = lock(&self.system_ssh);
        let running = slot.as_ref().filter(|a| a.is_running());
        json!({
            "enabled": self.switch_marker().is_some_and(|m| m.exists()),
            "running": running.is_some(),
            "socket": running.map(|a| a.path().display().to_string()),
        })
    }

    fn keep_switch(
        &self,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        on: bool,
    ) -> JobResult<()> {
        self.window(access, caller, |_vault, inner, _now| {
            inner.data.system_ssh = on;
            inner.dirty_state = true;
            Ok(())
        })
    }

    pub(super) fn system_ssh_method(
        self: &Arc<Self>,
        access: &VaultAccess<'_>,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> JobResult<Value> {
        if caller.channel != Channel::Window {
            return Err(forbidden());
        }
        // Locked, or a connection that said hello: refused.
        self.window(access, caller, |_vault, _inner, _now| Ok(()))?;
        if method == GET {
            return Ok(self.system_ssh_state());
        }
        let enabled = params
            .get("enabled")
            .and_then(Value::as_bool)
            .ok_or_else(invalid)?;
        let marker = self
            .switch_marker()
            .ok_or_else(|| refuse("unavailable", "there is nowhere to keep the switch"))?;
        if enabled {
            self.confirm_owner(
                access,
                "Let programs on this computer ask Ward to sign with your SSH keys",
                &sha_hex(&["ssh-system", "on"]),
                params,
            )?;
            self.start_system_ssh().map_err(|e| match e {
                SystemAgentError::Unsupported => {
                    refuse("unsupported", "no system SSH socket on this system")
                }
                SystemAgentError::Occupied => refuse("conflict", "the socket is in use"),
                _ => refuse("unavailable", "the SSH socket could not be made"),
            })?;
            std::fs::File::create(&marker)
                .map_err(|_| refuse("unavailable", "the switch could not be kept"))?;
            self.keep_switch(access, caller, true)?;
        } else {
            self.keep_switch(access, caller, false)?;
            drop(lock(&self.system_ssh).take());
            match std::fs::remove_file(&marker) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(refuse("unavailable", "the switch could not be kept")),
            }
        }
        Ok(self.system_ssh_state())
    }
}
