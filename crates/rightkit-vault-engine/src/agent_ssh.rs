//! Connects the agent module to the SSH endpoints: the agent hook that wakes them after a change, and the directory they
//! reconcile against.
//!
//! The agent module ([`AgentEngine`]) is built by the host, which also chooses its connectors and halt marker. This module
//! only wires it: [`notifying_hook`] is the hook for the vault command set (`VaultCommands::with_agent`), and
//! [`ssh_directory`] is what the [`SshHost`](crate::ssh::SshHost) reconciles against. No secret crosses either.
use std::sync::Arc;

use rightkit_password_vault::engine::{
    AgentHook, Caller, CommandSet, JobResult, Sink, VaultAccess, VaultHandle,
};
use rightkit_vault_agent::AgentEngine;
use rightkit_vault_ssh::SshSigner;
use serde_json::Value;

use crate::ssh::{SshDirectory, SshWake};

/// The owner's switch for one system-wide SSH agent socket: read it, and set it with `{enabled}`. Window only. The
/// agent module answers both; until it does, they are refused.
pub const SYSTEM_SSH_METHODS: &[&str] = &["vault.agent.ssh_system", "vault.agent.ssh_system.set"];

/// Window-only methods after which the set of principals with an SSH endpoint may have changed. A method added here
/// wakes the endpoints after it runs; a method missing here is only caught by the reconcile tick.
const SSH_RELEVANT: &[&str] = &[
    "vault.agent.pair",
    "vault.agent.revoke",
    "vault.agent.decide",
    "vault.agent.halt",
    "vault.agent.resume",
    "vault.agent.ssh_system.set",
];

/// The hook to install with `VaultCommands::with_agent`. `wake` is poked after anything that can change which principals
/// have an SSH endpoint, and on every lock.
pub fn notifying_hook(engine: Arc<AgentEngine>, wake: SshWake) -> Arc<dyn AgentHook> {
    Arc::new(NotifyingHook {
        inner: engine,
        wake,
    })
}

/// Adds [`SYSTEM_SSH_METHODS`] to the window's command set. `inner` is the vault's own window command set, which hands
/// every `vault.agent.*` call to the agent hook; it only does not list these two.
pub fn system_ssh_commands(inner: Arc<dyn CommandSet>) -> Arc<dyn CommandSet> {
    Arc::new(SystemSshCommands { inner })
}

struct SystemSshCommands {
    inner: Arc<dyn CommandSet>,
}

impl CommandSet for SystemSshCommands {
    fn methods(&self) -> Vec<String> {
        let mut methods = self.inner.methods();
        methods.extend(SYSTEM_SSH_METHODS.iter().map(|m| (*m).to_string()));
        methods
    }

    fn is_long(&self, method: &str, params: &Value) -> bool {
        self.inner.is_long(method, params)
    }

    fn call(&self, method: &str, params: &Value, dry_run: bool, emit: &Sink) -> JobResult<Value> {
        self.inner.call(method, params, dry_run, emit)
    }

    fn connection_closed(&self, conn: u64) {
        self.inner.connection_closed(conn);
    }

    fn shutdown(&self) {
        self.inner.shutdown();
    }
}

/// The directory the SSH endpoints reconcile against. Both answers come from the engine's own vault, through the handle
/// the module was given by `with_agent`: no key bytes and no vault lock cross this boundary.
pub fn ssh_directory(engine: Arc<AgentEngine>) -> Arc<dyn SshDirectory> {
    Arc::new(EngineDirectory { engine })
}

/// Forwards to the agent module and pokes the SSH endpoints. It takes no vault lock and never waits: `on_lock` runs
/// with the vault lock held.
struct NotifyingHook {
    inner: Arc<dyn AgentHook>,
    wake: SshWake,
}

impl NotifyingHook {
    fn poke(&self) {
        self.wake.poke();
    }
}

impl AgentHook for NotifyingHook {
    fn call(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
        vault: &VaultAccess<'_>,
    ) -> JobResult<Value> {
        let result = self.inner.call(caller, method, params, vault);
        if SSH_RELEVANT.contains(&method) {
            self.poke();
        }
        result
    }

    fn on_lock(&self) {
        self.inner.on_lock();
        self.poke();
    }

    fn connection_closed(&self, conn: u64) {
        self.inner.connection_closed(conn);
    }

    fn agent_at_work(&self) -> bool {
        self.inner.agent_at_work()
    }

    /// `VaultCommands::with_agent` calls this once with the vault. It must reach the agent module, or the SSH
    /// signers have no vault and list nothing. The module keeps the handle private to its SSH signing path.
    fn attach_vault(&self, handle: VaultHandle) {
        self.inner.attach_vault(handle);
    }
}

/// Adapts the agent module to the SSH endpoints' directory.
struct EngineDirectory {
    engine: Arc<AgentEngine>,
}

impl SshDirectory for EngineDirectory {
    fn active_principals(&self) -> Vec<String> {
        self.engine.ssh_principals()
    }

    fn signer_for(&self, principal: &str) -> Option<Arc<dyn SshSigner>> {
        self.engine.ssh_signer(principal)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::Receiver;

    use rightkit_password_vault::engine::{DeviceKeyStore, VaultCommands};
    use rightkit_password_vault::KdfParams;
    use serde_json::json;
    use zeroize::Zeroizing;

    use super::*;

    struct NoKeys;

    impl DeviceKeyStore for NoKeys {
        fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
            Ok(None)
        }

        fn save(&self, _: &[u8]) -> Result<(), String> {
            Err("no key store in this test".into())
        }
    }

    #[derive(Default)]
    struct Inner {
        calls: AtomicUsize,
        locks: AtomicUsize,
    }

    impl AgentHook for Inner {
        fn call(
            &self,
            _: &Caller<'_>,
            _: &str,
            _: &Value,
            _: &VaultAccess<'_>,
        ) -> JobResult<Value> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(Value::Null)
        }

        fn on_lock(&self) {
            self.locks.fetch_add(1, Ordering::SeqCst);
        }

        fn agent_at_work(&self) -> bool {
            true
        }
    }

    fn hooked() -> (Arc<Inner>, Arc<NotifyingHook>, Receiver<()>) {
        let inner = Arc::new(Inner::default());
        let (wake, woken) = SshWake::channel();
        let hook = Arc::new(NotifyingHook {
            inner: inner.clone(),
            wake,
        });
        (inner, hook, woken)
    }

    #[test]
    fn a_method_that_changes_endpoints_wakes_them_and_a_read_does_not() {
        let (inner, hook, woken) = hooked();
        // Agent methods go to the hook before the vault is opened, so there is no vault file here.
        let vault = VaultCommands::new(
            PathBuf::from("no-such-folder/vault"),
            KdfParams::minimum(),
            Box::new(NoKeys),
        )
        .with_agent(hook);
        let sink: Sink = Arc::new(|_| {});
        // Spelled out, so that a method dropped from `SSH_RELEVANT` fails here.
        for method in [
            "vault.agent.pair",
            "vault.agent.revoke",
            "vault.agent.decide",
            "vault.agent.halt",
            "vault.agent.resume",
            "vault.agent.ssh_system.set",
        ] {
            assert!(vault.call(method, &json!({}), false, &sink).is_ok());
            assert_eq!(woken.try_iter().count(), 1, "{method}");
        }
        assert!(vault
            .call("vault.agent.receipts", &json!({}), false, &sink)
            .is_ok());
        assert_eq!(woken.try_iter().count(), 0);
        assert_eq!(inner.calls.load(Ordering::SeqCst), 7);
    }

    #[test]
    fn a_lock_reaches_the_module_and_wakes_the_endpoints() {
        let (inner, hook, woken) = hooked();
        hook.on_lock();
        assert_eq!(inner.locks.load(Ordering::SeqCst), 1);
        assert_eq!(woken.try_iter().count(), 1);
        assert!(hook.agent_at_work());
    }
}
