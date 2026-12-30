//! The two recovery wraps an open vault holds (R9): the printed code's and the recovery passkey's. Each is stamped with a
//! check value of the root key it wraps, so a wrap of a replaced root key is never stored or published again. A password
//! change and a new recovery code keep the root key, so the passkey's wrap stays.
#![deny(unsafe_code)]

use data_encoding::BASE64URL_NOPAD;
use rightkit_password_vault::{RecoveryMethod, RecoveryWrap};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{seconds, to_json, Core};
use crate::crypt::{hex_encode, random_array};
use crate::error::{from_vault, CoreError, Result};
use crate::recovery::recovery_prf_salt_hex;
use crate::wire::DeltaWire;

/// Added beside the wrap's own fields; `RecoveryWrap` ignores both when it reads one.
const ROOT_CHECK: &str = "rootCheck";
/// Which of two wraps of one method is the newer one: a number that only rises.
const MADE_AT: &str = "madeAt";

/// The vault's local record of a recovery code made by a password reset and not yet seen by the person. Local records
/// are sealed under the root key, stay in this browser and are never published.
pub(crate) const UNSHOWN_CODE: &str = "unshown-recovery-code";

const PASSKEY_RP_NAME: &str = "Ward";
const PASSKEY_USER_NAME: &str = "Ward recovery";

fn digest(label: &[u8], value: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(label);
    h.update(value);
    h.finalize().into()
}

fn made_at(wrap: &Value) -> u64 {
    wrap.get(MADE_AT).and_then(Value::as_u64).unwrap_or(0)
}

impl Core {
    /// `None` when the vault is locked.
    fn root_check(&self) -> Option<String> {
        let root = self.vault.export_root_key().ok()?;
        Some(hex_encode(&digest(
            b"ward/recovery-wrap-root/1\0",
            root.expose(),
        )))
    }

    fn current_wrap(&self, stored: Option<&str>) -> Option<Value> {
        let wrap: Value = serde_json::from_str(stored?).ok()?;
        match self.root_check() {
            Some(now) if wrap.get(ROOT_CHECK).and_then(Value::as_str) != Some(now.as_str()) => None,
            _ => Some(wrap),
        }
    }

    /// The recovery code's wrap of the root key, as the server keeps it beside the header.
    pub(crate) fn recovery_wrap_value(&self) -> Option<Value> {
        self.current_wrap(self.recovery_wrap.as_deref())
    }

    /// The recovery passkey's wrap of the root key.
    pub(crate) fn passkey_wrap_value(&self) -> Option<Value> {
        self.current_wrap(self.passkey_wrap.as_deref())
    }

    /// The code's `wrap` as storage keeps it: stamped with its root key, and newer than the one held.
    pub(super) fn stamped(&self, wrap: &RecoveryWrap) -> Result<String> {
        let mut value = serde_json::to_value(wrap).map_err(|_| CoreError::internal())?;
        self.stamp(&mut value)?;
        let next = self
            .recovery_wrap_value()
            .map_or(1, |held| made_at(&held).saturating_add(1));
        value
            .as_object_mut()
            .ok_or_else(CoreError::internal)?
            .insert(MADE_AT.to_string(), Value::from(next));
        to_json(&value)
    }

    fn stamp(&self, wrap: &mut Value) -> Result<()> {
        let check = self.root_check().ok_or_else(CoreError::locked)?;
        wrap.as_object_mut()
            .ok_or_else(CoreError::internal)?
            .insert(ROOT_CHECK.to_string(), Value::String(check));
        Ok(())
    }

    /// A code wrap written before wraps were stamped is taken as this vault's as it was opened.
    pub(super) fn stamp_unstamped(&mut self) {
        let Some(mut wrap) = self
            .recovery_wrap
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
        else {
            return;
        };
        if wrap.get(ROOT_CHECK).is_none() && self.stamp(&mut wrap).is_ok() {
            self.recovery_wrap = Some(wrap.to_string());
        }
    }

    /// Take the newest wraps the server holds for this root key. Publishing replaces the server's wraps, so this runs
    /// before every publish: another browser's passkey or newer code is not erased, and a replaced one does not return.
    pub(crate) fn adopt_served_wraps(&mut self, served: &[Value]) {
        let Some(now) = self.root_check() else {
            return;
        };
        for wrap in served {
            if wrap.get(ROOT_CHECK).and_then(Value::as_str) != Some(now.as_str()) {
                continue;
            }
            let Ok(method) =
                serde_json::from_value::<RecoveryWrap>(wrap.clone()).map(|w| w.method())
            else {
                continue;
            };
            let (held, slot) = match method {
                RecoveryMethod::Code => (self.recovery_wrap_value(), &mut self.recovery_wrap),
                RecoveryMethod::PasskeyPrf => (self.passkey_wrap_value(), &mut self.passkey_wrap),
            };
            // Two made at once have equal numbers; the text decides, so every browser settles on the same one.
            let rank = |w: &Value| (made_at(w), w.to_string());
            if held.is_none_or(|held| rank(wrap) > rank(&held)) {
                *slot = Some(wrap.to_string());
            }
        }
    }

    /// The code wrap this browser has just made replaces every one the server holds.
    pub(crate) fn supersede_served_codes(&mut self, served: &[Value]) {
        let newest = served
            .iter()
            .filter(|w| {
                serde_json::from_value::<RecoveryWrap>((*w).clone())
                    .is_ok_and(|w| w.method() == RecoveryMethod::Code)
            })
            .map(made_at)
            .max();
        if let (Some(newest), Some(mut mine)) = (newest, self.recovery_wrap_value()) {
            let next = newest.max(made_at(&mine)).saturating_add(1);
            if let Some(map) = mine.as_object_mut() {
                map.insert(MADE_AT.to_string(), Value::from(next));
                self.recovery_wrap = Some(mine.to_string());
            }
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
        let after = self
            .passkey_wrap_value()
            .map_or(0, |held| made_at(&held).saturating_add(1));
        let mut value = serde_json::to_value(wrap).map_err(|_| CoreError::internal())?;
        self.stamp(&mut value)?;
        value
            .as_object_mut()
            .ok_or_else(CoreError::internal)?
            .insert(MADE_AT.to_string(), Value::from(now.max(after)));
        self.passkey_wrap = Some(to_json(&value)?);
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
