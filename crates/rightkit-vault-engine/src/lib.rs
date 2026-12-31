//! What an app's engine process adds around the vault command set (`rightkit_password_vault::engine::VaultCommands`).
//!
//! | Module | What it adds |
//! | --- | --- |
//! | [`import`] | `vault.import.*` and `vault.export.*` for the window |
//! | [`health`] | `vault.health.*` for the window |
//! | [`autofill_copy`] | the sealed vault copy a macOS AutoFill extension reads |
//! | [`alias`] | `vault.alias.*` for the window email aliases through the owner's provider |
//! | [`grants`] | `vault.grant.*`, handed to the agent hook |
//! | [`passkey`] | `vault.passkey.*` for the app's own passkey provider program |
//! | [`browser`] | `vault.browser.lockdown` for the app's own browser host: is an agent at work? |
//! | [`popup`] | what the extension's pop-up may do, as window commands |
//! | [`pairing`] | the extension's pairing: signed requests and a click before a fill (contract C7) |
//! | [`ssh`] | one SSH agent endpoint for each paired agent |
//! | [`agent_ssh`] | the agent hook that wakes those endpoints after a change, and their directory |
//! | [`session`] | locks the vault on session lock, suspend and sign-out |
//! | `assembly` | feature `assembly`: the whole engine process an app runs, and the window's method list |
//! | `contract` | feature `assembly`: the app's command-line contract for agents, over names and words it gives |
//!
//! `import`, `health`, `alias` and the window's side of `grants` are [`WindowModule`]s: [`hook`] gives one the vault, [`commands`] adds its methods to the window's
//! command set and to nothing else. `passkey` and `browser` are served to one program each ([`SiblingService`]). The app supplies the
//! names of its services and programs, the signers it trusts and every word a person reads.
//!
//! A module takes the vault lock for short pieces only. Parsing, key derivation, analysis and requests run without it.

#[cfg(feature = "assembly")]
pub mod account;
pub mod agent_ssh;
pub mod alias;
#[cfg(feature = "assembly")]
pub mod assembly;
pub mod autofill_copy;
pub mod browser;
mod capture;
#[cfg(feature = "assembly")]
pub mod contract;
pub mod fill_queue;
pub mod grants;
pub mod health;
pub mod host;
pub mod import;
mod offers;
pub mod pairing;
pub mod passkey;
#[cfg(feature = "assembly")]
pub mod passkey_sync;
pub mod popup;
mod recent;
pub mod session;
mod sibling;
pub mod ssh;
mod window;

pub use sibling::{sibling_file, SiblingService};
pub use window::{commands, hook, WindowModule};

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use rightkit_password_vault::engine::{JobError, JobResult, VaultHandle};
use rightkit_password_vault::Error as VaultError;
use serde_json::Value;

/// Called after a module wrote to the vault, so a sync host can send the change. It must not wait.
pub type Changed = Arc<dyn Fn() + Send + Sync>;

/// The vault, once the command set handed it over.
#[derive(Default)]
struct Slot(Mutex<Option<VaultHandle>>);

impl Slot {
    fn set(&self, handle: VaultHandle) {
        *lock(&self.0) = Some(handle);
    }

    fn get(&self) -> JobResult<VaultHandle> {
        lock(&self.0).clone().ok_or_else(locked)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn refuse(code: &str, message: impl Into<String>) -> JobError {
    JobError::new(code, message)
}

fn invalid(message: impl Into<String>) -> JobError {
    refuse("invalid", message)
}

fn locked() -> JobError {
    refuse("locked", "the vault is locked")
}

fn vault_error(error: VaultError) -> JobError {
    match error {
        VaultError::Locked | VaultError::NotFound => locked(),
        VaultError::Unknown(_) => refuse("unknown_item", "no such item or collection"),
        VaultError::Invalid { what, reason } => invalid(format!("{what}: {reason}")),
        _ => refuse("vault_error", "the vault could not complete the request"),
    }
}

fn text<'a>(params: &'a Value, name: &str) -> JobResult<&'a str> {
    optional_text(params, name)?.ok_or_else(|| invalid(format!("missing text parameter `{name}`")))
}

fn optional_text<'a>(params: &'a Value, name: &str) -> JobResult<Option<&'a str>> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(invalid(format!("`{name}` must be text"))),
    }
}

/// Absent is false. Anything but a boolean is refused, so `"true"` never confirms a thing.
fn flag(params: &Value, name: &str) -> JobResult<bool> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(invalid(format!("`{name}` must be true or false"))),
    }
}
