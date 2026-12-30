//! `vault.grant.*`: the grant methods, handed to the agent hook. This module decides nothing: the agent module answers,
//! and until it has a method that method is refused.
//!
//! The window reaches [`WINDOW_GRANT_METHODS`] here. An agent reaches the hook through the broker's agent endpoint,
//! which `rightkit_password_vault` gives all nine. No grant method returns a stored secret, and `vault.reveal` is
//! not among them.
use std::sync::Arc;

use rightkit_password_vault::engine::{AgentHook, Caller, JobResult, VaultHandle};
use serde_json::Value;

use crate::window::WindowModule;
use crate::Slot;

/// Every grant method.
pub const GRANT_METHODS: &[&str] = &[
    "vault.grant.request",
    "vault.grant.list",
    "vault.grant.show",
    "vault.grant.revoke",
    "vault.grant.proxy",
    "vault.grant.token",
    "vault.grant.run",
    "vault.grant.fill",
    "vault.grant.log",
];

/// The owner's side: what the window may call. Asking for a grant and using one are an agent's.
pub const WINDOW_GRANT_METHODS: &[&str] = &[
    "vault.grant.list",
    "vault.grant.show",
    "vault.grant.revoke",
    "vault.grant.log",
];

/// The window's way to the grant methods of `hook`.
pub struct GrantHost {
    hook: Arc<dyn AgentHook>,
    vault: Slot,
}

impl GrantHost {
    pub fn new(hook: Arc<dyn AgentHook>) -> Arc<GrantHost> {
        Arc::new(GrantHost {
            hook,
            vault: Slot::default(),
        })
    }
}

impl WindowModule for GrantHost {
    fn methods(&self) -> &'static [&'static str] {
        WINDOW_GRANT_METHODS
    }

    fn attach(&self, handle: VaultHandle) {
        self.vault.set(handle);
    }

    fn call(&self, method: &str, params: &Value) -> JobResult<Value> {
        let handle = self.vault.get()?;
        self.hook
            .call(&Caller::window_stdio(), method, params, &handle.access())
    }
}
