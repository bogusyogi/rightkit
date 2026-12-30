//! The one place sign-up meets contract C1: the vault is `rightkit-password-vault` format 3, its keys derived from the
//! master password with the level-1 account id, and its strength floor is that crate's.
#![deny(unsafe_code)]

use rightkit_password_vault::{check_master_password, KdfParams};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::app::app;
use crate::error::{from_vault, CoreError, Result};
use crate::session::Core;
use crate::signup::{CreatedVault, KeyCeremony};

/// Replaced by the device's own id as soon as its keys exist.
const UNNAMED_DEVICE: &str = "dev_pending";

/// A vault made by sign-up, for the worker to keep open and store.
pub struct Made {
    pub core: Core,
    /// `PersistedWire` JSON.
    pub persisted: String,
    /// The sealed device keys and the roster pin, as the sync records store them.
    pub device_keys: String,
    pub pin: String,
}

/// The key work of sign-up: over the vault open in this browser, or the one it makes.
pub struct CoreKeys<'a> {
    open: Option<&'a Core>,
    pub made: Option<Made>,
}

impl<'a> CoreKeys<'a> {
    pub fn new(open: Option<&'a Core>) -> CoreKeys<'a> {
        CoreKeys { open, made: None }
    }

    fn vault(&self) -> Result<&Core> {
        self.made
            .as_ref()
            .map(|m| &m.core)
            .or(self.open)
            .ok_or_else(CoreError::locked)
    }
}

/// What `Core::prepare_owner_claim` answers, read back.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Claim {
    entry_json: String,
    device_keys: Value,
    pin: Value,
    worker_auth: Option<Value>,
}

impl KeyCeremony for CoreKeys<'_> {
    fn check_strength(&self, master: &str) -> Result<()> {
        check_master_password(master).map_err(from_vault)
    }

    fn create_vault(&mut self, account_id: &str, master: &str) -> Result<CreatedVault> {
        let mut core =
            Core::create_for_account(account_id, master, KdfParams::recommended(), UNNAMED_DEVICE)?;
        let code = core.new_recovery_code()?;
        let claim: Claim = serde_json::from_str(&core.prepare_owner_claim(None, None)?)
            .map_err(|_| CoreError::internal())?;
        let registration = claim.worker_auth.ok_or_else(CoreError::internal)?;
        let field = |name: &str| {
            registration
                .get(name)
                .cloned()
                .ok_or_else(CoreError::internal)
        };
        let text = |name: &str| {
            field(name)?
                .as_str()
                .map(str::to_string)
                .ok_or_else(CoreError::internal)
        };
        let (public_key, salt, kdf) = (text("public_key")?, text("salt")?, field("kdf")?);
        let entry: Value =
            serde_json::from_str(&claim.entry_json).map_err(|_| CoreError::internal())?;
        let owner_claim = json!({ "entry": entry });
        self.made = Some(Made {
            persisted: core.persisted_json()?,
            device_keys: claim.device_keys.to_string(),
            pin: claim.pin.to_string(),
            core,
        });
        Ok(CreatedVault {
            public_key,
            salt,
            kdf,
            owner_claim,
            recovery_code: code,
        })
    }

    fn discard_vault(&mut self) {
        self.made = None;
    }

    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>> {
        self.vault()?.seal_note(app().recovery_sheet_purpose, plain)
    }

    fn open(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        self.vault()?
            .open_note(app().recovery_sheet_purpose, sealed)
    }
}
