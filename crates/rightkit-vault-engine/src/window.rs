//! Modules that add methods to the window's command set.
use std::sync::Arc;

use rightkit_password_vault::engine::{
    AgentHook, Caller, CommandSet, JobResult, Sink, VaultAccess, VaultHandle,
};
use serde_json::{json, Value};

/// A set of methods for the window, over the vault.
pub trait WindowModule: Send + Sync + 'static {
    fn methods(&self) -> &'static [&'static str];
    /// Does this call wait on a disk, a network or a slow key derivation?
    fn is_long(&self, _method: &str) -> bool {
        true
    }
    fn call(&self, method: &str, params: &Value) -> JobResult<Value>;
    /// Called once, with the vault. Take no vault lock here.
    fn attach(&self, handle: VaultHandle);
    /// The vault locked. Runs with the vault lock held: signal only.
    fn on_lock(&self) {}
}

/// Wraps the hook for `VaultCommands::with_agent`, so the module gets the vault and hears of every lock.
pub fn hook(module: Arc<dyn WindowModule>, inner: Arc<dyn AgentHook>) -> Arc<dyn AgentHook> {
    Arc::new(ModuleHook { module, inner })
}

/// Adds the module's methods to `inner`. Give the result to the window only: a broker built before this has none of them.
pub fn commands(module: Arc<dyn WindowModule>, inner: Arc<dyn CommandSet>) -> Arc<dyn CommandSet> {
    Arc::new(ModuleCommands { module, inner })
}

struct ModuleHook {
    module: Arc<dyn WindowModule>,
    inner: Arc<dyn AgentHook>,
}

impl AgentHook for ModuleHook {
    fn call(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
        vault: &VaultAccess<'_>,
    ) -> JobResult<Value> {
        self.inner.call(caller, method, params, vault)
    }

    fn on_lock(&self) {
        self.inner.on_lock();
        self.module.on_lock();
    }

    fn connection_closed(&self, conn: u64) {
        self.inner.connection_closed(conn);
    }

    fn attach_vault(&self, handle: VaultHandle) {
        self.module.attach(handle.clone());
        self.inner.attach_vault(handle);
    }
}

struct ModuleCommands {
    module: Arc<dyn WindowModule>,
    inner: Arc<dyn CommandSet>,
}

impl CommandSet for ModuleCommands {
    fn methods(&self) -> Vec<String> {
        let mut methods = self.inner.methods();
        methods.extend(self.module.methods().iter().map(ToString::to_string));
        methods
    }

    fn is_long(&self, method: &str, params: &Value) -> bool {
        if self.module.methods().contains(&method) {
            self.module.is_long(method)
        } else {
            self.inner.is_long(method, params)
        }
    }

    fn dry_run_input(&self, method: &str, params: &Value) -> JobResult<Option<Value>> {
        if self.module.methods().contains(&method) {
            return Ok(None);
        }
        self.inner.dry_run_input(method, params)
    }

    fn call(&self, method: &str, params: &Value, dry_run: bool, emit: &Sink) -> JobResult<Value> {
        if !self.module.methods().contains(&method) {
            return self.inner.call(method, params, dry_run, emit);
        }
        if dry_run {
            return Ok(json!({ "dry_run": true, "method": method }));
        }
        self.module.call(method, params)
    }

    fn connection_closed(&self, conn: u64) {
        self.inner.connection_closed(conn);
    }

    fn shutdown(&self) {
        self.inner.shutdown();
    }
}
