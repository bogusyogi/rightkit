//! Contract C6: the seams other lanes code against exist, reach the agent hook, and refuse.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rightkit_password_vault::engine::{
    AgentHook, Caller, Channel, CommandSet, DeviceKeyStore, JobError, JobResult, Sink, VaultAccess,
    VaultCommands, AGENT_METHODS,
};
use rightkit_password_vault::KdfParams;
use rightkit_vault_engine::alias::AliasHost;
use rightkit_vault_engine::grants::{GrantHost, GRANT_METHODS, WINDOW_GRANT_METHODS};
use rightkit_vault_engine::{agent_ssh, commands, hook};
use serde_json::{json, Value};
use zeroize::Zeroizing;

struct NoKeys;

impl DeviceKeyStore for NoKeys {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        Ok(None)
    }

    fn save(&self, _: &[u8]) -> Result<(), String> {
        Err("no key store in this test".into())
    }
}

/// Records what reaches the hook and refuses it, as the agent module does with a method it does not have.
#[derive(Default)]
struct Recorder(Mutex<Vec<(Channel, String)>>);

impl AgentHook for Recorder {
    fn call(
        &self,
        caller: &Caller<'_>,
        method: &str,
        _: &Value,
        _: &VaultAccess<'_>,
    ) -> JobResult<Value> {
        self.0
            .lock()
            .map_err(|_| JobError::new("error", "poisoned"))?
            .push((caller.channel, method.to_string()));
        Err(JobError::new("unknown_method", "unknown method"))
    }
}

/// The vault's command set as the broker gives it to the window: without the agent endpoint's methods.
struct WindowVault(Arc<VaultCommands>);

impl CommandSet for WindowVault {
    fn methods(&self) -> Vec<String> {
        let mut methods = self.0.methods();
        methods.retain(|m| !AGENT_METHODS.contains(&m.as_str()));
        methods
    }

    fn call(&self, method: &str, params: &Value, dry_run: bool, emit: &Sink) -> JobResult<Value> {
        self.0.call(method, params, dry_run, emit)
    }
}

/// The window's command set as the assembly stacks it, over a vault that was never created.
fn window(recorder: Arc<Recorder>) -> Arc<dyn CommandSet> {
    let aliases = AliasHost::new();
    let grants = GrantHost::new(recorder.clone());
    let chain = hook(aliases.clone(), hook(grants.clone(), recorder));
    let vault = VaultCommands::new(
        PathBuf::from("no-such-folder/vault"),
        KdfParams::minimum(),
        Box::new(NoKeys),
    )
    .with_agent(chain);
    let vault = agent_ssh::system_ssh_commands(Arc::new(WindowVault(Arc::new(vault))));
    commands(aliases, commands(grants, vault))
}

fn code(set: &dyn CommandSet, method: &str) -> Option<String> {
    let sink: Sink = Arc::new(|_| {});
    set.call(method, &json!({}), false, &sink)
        .err()
        .map(|e| e.code.to_string())
}

#[test]
fn the_windows_grant_and_ssh_switch_calls_reach_the_hook_as_the_owner() {
    let recorder = Arc::new(Recorder::default());
    let set = window(recorder.clone());
    let wanted: Vec<&str> = WINDOW_GRANT_METHODS
        .iter()
        .chain(agent_ssh::SYSTEM_SSH_METHODS)
        .copied()
        .collect();
    for method in &wanted {
        assert!(set.methods().iter().any(|m| m == method), "{method}");
        assert_eq!(
            code(set.as_ref(), method).as_deref(),
            Some("unknown_method")
        );
    }
    let seen = recorder
        .0
        .lock()
        .map(|seen| seen.clone())
        .unwrap_or_default();
    let expected: Vec<(Channel, String)> = wanted
        .iter()
        .map(|m| (Channel::Window, (*m).to_string()))
        .collect();
    assert_eq!(seen, expected);
}

#[test]
fn the_window_cannot_ask_for_or_use_a_grant_and_no_grant_method_reveals() {
    let set = window(Arc::new(Recorder::default()));
    let listed = set.methods();
    for method in GRANT_METHODS {
        assert!(method.starts_with("vault.grant."), "{method}");
        assert_eq!(
            listed.iter().any(|m| m == method),
            WINDOW_GRANT_METHODS.contains(method),
            "{method}"
        );
    }
    assert!(!GRANT_METHODS.iter().any(|m| m.contains("reveal")));
}

#[test]
fn an_alias_is_not_made_without_a_provider_key_and_the_owners_yes() {
    let set = window(Arc::new(Recorder::default()));
    assert_eq!(
        code(set.as_ref(), "vault.alias.create").as_deref(),
        Some("invalid")
    );
    assert_eq!(code(set.as_ref(), "vault.alias.providers"), None);
}
