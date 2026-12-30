//! Tells the OS passkey provider that the list changed, on Windows: after an unlock, and after a passkey is added or
//! removed, the app's provider program is run with `--sync` and reads `vault.passkey.all` itself.
//!
//! The engine looks every [`EVERY`] while it runs. A locked vault is forgotten, so the next unlock runs it again.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_password_vault::engine::{JobResult, VaultHandle};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::passkey::all;
use crate::window::WindowModule;
use crate::{lock, refuse, Slot};

/// How often the engine looks for a change.
pub const EVERY: Duration = Duration::from_secs(5);

/// Runs the provider program.
pub type Run = Box<dyn Fn() -> Result<(), String> + Send + Sync>;

/// Runs `program --sync` through the child-process path, without waiting for it.
pub fn run_program(program: PathBuf) -> Run {
    Box::new(move || {
        let mut child = rightkit_child_process::command_std(&program)
            .arg("--sync")
            .spawn()
            .map_err(|e| e.to_string())?;
        // Collected off this thread, so a slow provider delays nothing.
        std::thread::Builder::new()
            .name("rightkit-passkey-sync-wait".into())
            .spawn(move || child.wait().map(|_| ()))
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
}

pub struct PasskeySync {
    vault: Slot,
    run: Run,
    told: Mutex<Option<[u8; 32]>>,
}

impl PasskeySync {
    pub fn new(run: Run) -> Arc<PasskeySync> {
        Arc::new(PasskeySync {
            vault: Slot::default(),
            run,
            told: Mutex::new(None),
        })
    }

    /// Runs the provider if the passkeys differ from what it was last told. Returns whether it ran.
    pub fn refresh(&self) -> JobResult<bool> {
        let mut told = lock(&self.told);
        let listed = self.vault.get()?.access().with(|vault| {
            if vault.is_unlocked() {
                all(vault, &Value::Null).map(Some)
            } else {
                Ok(None)
            }
        });
        let listed = match listed {
            Ok(Some(listed)) => listed,
            Ok(None) => {
                *told = None;
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        let digest: [u8; 32] = Sha256::digest(listed.to_string().as_bytes()).into();
        if *told == Some(digest) {
            return Ok(false);
        }
        (self.run)().map_err(|e| refuse("passkey_sync", e))?;
        *told = Some(digest);
        Ok(true)
    }

    /// Keeps the provider told until the process ends. `notice` is told the first time it cannot.
    pub fn keep_told(self: &Arc<Self>, notice: fn(&str)) -> Result<(), String> {
        let sync = Arc::clone(self);
        std::thread::Builder::new()
            .name("rightkit-passkey-sync".into())
            .spawn(move || {
                let mut said = false;
                loop {
                    std::thread::sleep(EVERY);
                    match sync.refresh() {
                        Ok(_) => said = false,
                        Err(e) if e.code == "locked" => {}
                        Err(e) if !said => {
                            notice(&format!("the passkey list could not be sent: {}", e.code));
                            said = true;
                        }
                        Err(_) => {}
                    }
                }
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// Only the vault is taken from the window's command set.
impl WindowModule for PasskeySync {
    fn methods(&self) -> &'static [&'static str] {
        &[]
    }

    fn call(&self, _method: &str, _params: &Value) -> JobResult<Value> {
        Err(refuse("unknown_method", "unknown method"))
    }

    fn attach(&self, handle: VaultHandle) {
        self.vault.set(handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::hook;
    use rightkit_password_vault::engine::{
        AgentHook, Caller, CommandSet, DeviceKeyStore, JobError, Sink, VaultAccess, VaultCommands,
    };
    use rightkit_password_vault::KdfParams;
    use serde_json::json;
    use zeroize::Zeroizing;

    #[derive(Default)]
    struct Keys(Mutex<Option<Vec<u8>>>);

    impl DeviceKeyStore for Keys {
        fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
            Ok(lock(&self.0).clone().map(Zeroizing::new))
        }

        fn save(&self, key: &[u8]) -> Result<(), String> {
            *lock(&self.0) = Some(key.to_vec());
            Ok(())
        }
    }

    struct NoAgent;

    impl AgentHook for NoAgent {
        fn call(
            &self,
            _: &Caller<'_>,
            _: &str,
            _: &Value,
            _: &VaultAccess<'_>,
        ) -> JobResult<Value> {
            Err(JobError::new("unknown_method", "no agent"))
        }
    }

    #[test]
    fn the_provider_is_run_once_after_each_unlock_and_not_while_locked() {
        let dir = std::env::temp_dir().join(format!("rk-passkey-sync-{}", std::process::id()));
        let _removed = std::fs::remove_dir_all(&dir).is_ok();
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let runs = Arc::new(AtomicUsize::new(0));
        let counted = runs.clone();
        let sync = PasskeySync::new(Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }));
        let vault = VaultCommands::new(
            dir.join("vault"),
            KdfParams::minimum(),
            Box::new(Keys::default()),
        )
        .with_agent(hook(sync.clone(), Arc::new(NoAgent)));
        let sink: Sink = Arc::new(|_| {});
        let run = |method: &str, params: Value| vault.call(method, &params, false, &sink).is_ok();
        let password = "made-up test passphrase 41";

        assert!(run(
            "vault.create",
            json!({ "account_id": "made-up-account", "password": password })
        ));
        assert_eq!(sync.refresh().ok(), Some(true));
        assert_eq!(sync.refresh().ok(), Some(false));
        assert!(run("vault.lock", json!({})));
        assert_eq!(sync.refresh().ok(), Some(false));
        assert!(run("vault.unlock", json!({ "password": password })));
        assert_eq!(sync.refresh().ok(), Some(true));
        assert_eq!(runs.load(Ordering::SeqCst), 2);
        let _removed = std::fs::remove_dir_all(&dir).is_ok();
    }
}
