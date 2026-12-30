//! The two recovery wraps an open vault holds (R9): the printed code's and the recovery passkey's. Each is stamped as
//! `rightkit_vault_sync::recovery_wraps` says, so a wrap of a replaced root key is never stored or published again. A
//! password change and a new recovery code keep the root key, so the passkey's wrap stays.
#![deny(unsafe_code)]

use data_encoding::BASE64URL_NOPAD;
use rightkit_password_vault::{RecoveryMethod, RecoveryWrap};
use rightkit_vault_sync::recovery_wraps;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{seconds, to_json, Core};
use crate::crypt::random_array;
use crate::error::{from_vault, CoreError, Result};
use crate::recovery::recovery_prf_salt_hex;
use crate::wire::DeltaWire;

/// The vault's local record of a recovery code made by a password reset and not yet seen by the person. Local records
/// are sealed under the root key, stay in this browser and are never published.
pub(crate) const UNSHOWN_CODE: &str = "unshown-recovery-code";

const PASSKEY_RP_NAME: &str = "Ward";
const PASSKEY_USER_NAME: &str = "Ward recovery";

/// The clock in seconds; zero when it cannot be read.
#[cfg(target_arch = "wasm32")]
fn wall_seconds() -> u64 {
    seconds(js_sys::Date::now() / 1000.0).unwrap_or(0)
}

/// The clock in seconds; zero when it cannot be read.
#[cfg(not(target_arch = "wasm32"))]
fn wall_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn digest(label: &[u8], value: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(label);
    h.update(value);
    h.finalize().into()
}

impl Core {
    /// `madeAt` of a wrap the root key vouches for. `None` also when the vault is locked.
    pub(super) fn number_of(&self, wrap: &Value) -> Option<u64> {
        let root = self.vault.export_root_key().ok()?;
        recovery_wraps::verified(root.expose(), self.account(), wrap)
    }

    /// `wrap` with the number `made_at` and the MAC of this vault's root key.
    fn numbered(&self, wrap: &Value, made_at: u64) -> Result<Value> {
        let root = self
            .vault
            .export_root_key()
            .map_err(|_| CoreError::locked())?;
        recovery_wraps::stamp(root.expose(), self.account(), wrap, made_at)
            .ok_or_else(CoreError::internal)
    }

    /// The stored wrap, unless the vault is open and its root key does not vouch for it.
    fn current_wrap(&self, stored: Option<&str>) -> Option<Value> {
        let wrap: Value = serde_json::from_str(stored?).ok()?;
        let open = self.vault.is_unlocked();
        (!open || self.number_of(&wrap).is_some()).then_some(wrap)
    }

    /// The recovery code's wrap of the root key, as the server keeps it beside the header.
    pub(crate) fn recovery_wrap_value(&self) -> Option<Value> {
        self.current_wrap(self.recovery_wrap.as_deref())
    }

    /// The recovery passkey's wrap of the root key.
    pub(crate) fn passkey_wrap_value(&self) -> Option<Value> {
        self.current_wrap(self.passkey_wrap.as_deref())
    }

    /// The code's `wrap` as storage keeps it: stamped, and newer than the one held.
    pub(super) fn stamped(&self, wrap: &RecoveryWrap) -> Result<String> {
        let held = self
            .recovery_wrap_value()
            .and_then(|held| self.number_of(&held));
        let next = recovery_wraps::next_number(held, wall_seconds());
        let value = serde_json::to_value(wrap).map_err(|_| CoreError::internal())?;
        to_json(&self.numbered(&value, next)?)
    }

    /// A wrap this browser holds from before wraps carried a MAC is stamped as its own.
    pub(super) fn stamp_unstamped(&mut self) {
        self.adopt_served_wraps(&[]);
    }

    /// Take the newest wraps the server holds for this root key. Publishing replaces the server's wraps, so this runs
    /// before every publish: another device's passkey or newer code is not erased, and a replaced one does not return.
    pub(crate) fn adopt_served_wraps(&mut self, served: &[Value]) {
        let Ok(root) = self.vault.export_root_key() else {
            return;
        };
        let account = self.account().to_string();
        let slots = [
            (RecoveryMethod::Code, &mut self.recovery_wrap),
            (RecoveryMethod::PasskeyPrf, &mut self.passkey_wrap),
        ];
        for (method, slot) in slots {
            let held = slot
                .as_deref()
                .and_then(|text| serde_json::from_str::<Value>(text).ok());
            let newest =
                recovery_wraps::merge(root.expose(), &account, held.as_ref(), method, served);
            if let Some(newest) = newest {
                *slot = Some(newest.to_string());
            }
        }
    }

    /// The code wrap this browser has just made replaces every one the server holds.
    pub(crate) fn supersede_served_codes(&mut self, served: &[Value]) {
        let Some(mine) = self.recovery_wrap_value() else {
            return;
        };
        let newest = served
            .iter()
            .filter(|w| {
                serde_json::from_value::<RecoveryWrap>((*w).clone())
                    .is_ok_and(|w| w.method() == RecoveryMethod::Code)
            })
            .filter_map(|w| self.number_of(w))
            .max();
        let known = newest.max(self.number_of(&mine));
        let next = recovery_wraps::next_number(known, wall_seconds());
        if let Ok(renumbered) = self.numbered(&mine, next) {
            self.recovery_wrap = Some(renumbered.to_string());
        }
    }

    /// WebAuthn create options for a recovery passkey: `{rpName, userId, userName, challenge, prfSalt}`. The vault must
    /// sync, because recovery opens what its server holds under the account id, which a synced vault is named by.
    pub fn recovery_passkey_begin(&self, sealed_address: Option<&str>) -> Result<String> {
        self.check_open()?;
        self.root_key()?;
        let sealed = sealed_address
            .ok_or_else(|| CoreError::invalid("Turn on sync before adding a recovery passkey."))?;
        self.open_sync_address(sealed)?;
        // The same id every time, so an authenticator replaces this account's earlier recovery passkey.
        let user = digest(b"ward/recovery-passkey-user/1\0", self.account().as_bytes());
        to_json(&json!({
            "rpName": PASSKEY_RP_NAME,
            "userId": BASE64URL_NOPAD.encode(&user),
            "userName": PASSKEY_USER_NAME,
            "challenge": BASE64URL_NOPAD.encode(&random_array::<32>()?),
            "prfSalt": recovery_prf_salt_hex(self.account()),
        }))
    }

    /// Wrap the root key for the recovery passkey's 32-byte PRF output, replacing an earlier passkey's wrap and leaving
    /// the recovery code's. Returns the `DeltaWire` to persist; the next sync publishes it.
    pub fn recovery_passkey_finish(
        &mut self,
        output: Zeroizing<Vec<u8>>,
        now_seconds: f64,
    ) -> Result<String> {
        self.check_open()?;
        let now = seconds(now_seconds)?;
        if output.len() != 32 {
            return Err(CoreError::invalid("The passkey output is not 32 bytes."));
        }
        let wrap = self
            .vault
            .recovery_wrap(RecoveryMethod::PasskeyPrf, &output)
            .map_err(from_vault)?;
        drop(output);
        let held = self
            .passkey_wrap_value()
            .and_then(|held| self.number_of(&held));
        let next = recovery_wraps::next_number(held, now);
        let value = serde_json::to_value(wrap).map_err(|_| CoreError::internal())?;
        self.passkey_wrap = Some(to_json(&self.numbered(&value, next)?)?);
        to_json(&DeltaWire::replacing(self.meta()?))
    }

    /// Keeps a reset's new recovery code, sealed in the vault, until the person has seen it.
    pub(crate) fn keep_unshown_recovery_code(&mut self, code: &str) -> Result<()> {
        self.vault_mut()
            .set_local_record(UNSHOWN_CODE, Some(code.as_bytes()))
            .map_err(from_vault)
    }

    /// The new recovery code of a reset the person has not confirmed seeing: a reload does not lose it.
    pub fn unshown_recovery_code(&self) -> Result<Option<Zeroizing<String>>> {
        self.check_open()?;
        let record = self.vault.local_record(UNSHOWN_CODE).map_err(from_vault)?;
        Ok(record
            .and_then(|bytes| String::from_utf8(bytes.to_vec()).ok())
            .map(Zeroizing::new))
    }

    /// The person has seen it. Returns the `PersistDelta` JSON to write.
    pub fn recovery_code_shown(&mut self) -> Result<String> {
        self.check_open()?;
        self.vault_mut()
            .set_local_record(UNSHOWN_CODE, None)
            .map_err(from_vault)?;
        to_json(&DeltaWire::replacing(self.meta()?))
    }

    /// Whether a recovery passkey opens this vault's current root key.
    pub fn recovery_passkey_enabled(&self) -> Result<bool> {
        self.check_open()?;
        self.root_key()?;
        Ok(self.passkey_wrap_value().is_some())
    }
}
