//! Device unlock (feature `protected-unlock`): open the vault with Touch ID, Windows Hello or, on a Mac where no
//! fingerprint can be used, the Mac's login password, instead of typing the vault's
//! password, with the password and the Secret Key as the fallback that always works.
//!
//! **Enrolling** needs the vault unlocked. The Account Root Key is sealed by an OS-bound key
//! (`rightkit-credentials` `protected_key::ProtectedKey`: a Secure Enclave key bound to the current Touch ID set on
//! macOS, a Windows Hello key credential on Windows) and the sealed blob is kept in a record beside the vault file
//! (format in `keys.rs`). Enrolling opens the blob once before it keeps it, so a mode that cannot unlock is never
//! left behind, and it proves the person was present.
//!
//! **Unlocking** asks the OS to verify the person and release the key; only then does the root key exist in the
//! process. A blob that can never open again (biometric set changed, Windows Hello reset, record damaged or stale)
//! retires the record and answers [`DeviceError::Invalidated`]: the caller falls back to the password and the Secret
//! Key, and may enrol again afterwards.
//!
//! What this is not: it does not protect against a compromised OS or code running as the same user while the vault is
//! unlocked, and no biometric template is ever seen here. **Windows is the less protected mode** (`LESS_PROTECTED`):
//! `rightkit-credentials` derives the wrapping key from a Hello-gated signature, which is a documented gate on
//! signing and not a documented gated key release (`02_Architecture.md` D.5). A host must say so wherever it offers
//! the mode, until a device qualification shows otherwise. Nothing here ever falls back to a file, a PIN or memory.
//! Which Mac protection a key has is chosen when device unlock is turned on, by whether a fingerprint can be used
//! then, and kept in the record; a failure later never changes it.

use std::path::{Path, PathBuf};

use rightkit_credentials::protected_key::{
    fingerprint, hello_supported, Fingerprint, ProtectedKey, ProtectedKeyError, Protection,
};
use rightkit_credentials::{Namespace, Secret};
use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::keys::Aad;
use crate::secret::{hex_decode, hex_encode, Key};
use crate::vault::Vault;

const RECORD_FORMAT: &str = "rightkit-password-vault/device/1";
/// The `revision` in the blob's associated data; changes with `RECORD_FORMAT`.
const RECORD_REVISION: u64 = 1;
const MAX_RECORD_BYTES: u64 = 16 * 1024;
const REASON_ENROLL: &str = "Turn on device unlock for the password vault";
const REASON_UNLOCK: &str = "Unlock the password vault";

/// The OS mechanism this build uses: `secure-enclave` (macOS), `windows-hello` (Windows), `none` elsewhere.
pub const MECHANISM: &str = if cfg!(target_os = "macos") {
    "secure-enclave"
} else if cfg!(windows) {
    "windows-hello"
} else {
    "none"
};

/// True where the unlock key is derived from a Hello-gated signature rather than released by a documented key
/// unwrap (Windows). A host shows this as a weaker mode.
pub const LESS_PROTECTED: bool = cfg!(windows);

/// Why a device unlock step did not happen. No variant carries a key; messages are safe to show.
#[derive(Debug, thiserror::Error)]
pub enum DeviceError {
    /// This device, or this build, has no OS-bound key (other platforms; macOS without the keychain entitlement).
    #[error("device unlock is not supported on this device")]
    Unsupported,
    /// No Touch ID or Windows Hello method is set up for this user.
    #[error("no Touch ID or Windows Hello method is set up on this device")]
    NoVerificationMethod,
    /// This device has not enrolled for this vault.
    #[error("device unlock is not turned on for this vault")]
    NotEnabled,
    /// The person dismissed the prompt.
    #[error("the verification was cancelled")]
    Cancelled,
    /// The verification failed or the OS denied it.
    #[error("the verification was denied")]
    Denied,
    /// The OS key is gone or no longer opens the record (biometrics changed, Windows Hello reset). The record has
    /// been removed. Use the password and the Secret Key.
    #[error("device unlock is no longer valid; use the password and the Secret Key")]
    Invalidated,
    /// The OS security service is busy, locked or absent.
    #[error("the operating system's security service is unavailable")]
    Unavailable,
    /// The device record could not be read or written, or is of a version this build does not use.
    #[error("device unlock record: {0}")]
    Record(&'static str),
    /// Any other OS failure: operation name and status code only.
    #[error("device unlock failed in the operating system ({op}, code {code})")]
    Os { op: &'static str, code: i64 },
    #[error(transparent)]
    Vault(#[from] Error),
}

fn from_protected(e: ProtectedKeyError) -> DeviceError {
    match e {
        ProtectedKeyError::Unsupported => DeviceError::Unsupported,
        ProtectedKeyError::NotEnrolled => DeviceError::NoVerificationMethod,
        ProtectedKeyError::Denied => DeviceError::Denied,
        ProtectedKeyError::Cancelled => DeviceError::Cancelled,
        // The key existed and is gone, or its blob will never open: the shortcut is dead, not the vault.
        ProtectedKeyError::Invalidated
        | ProtectedKeyError::Missing
        | ProtectedKeyError::BadBlob => DeviceError::Invalidated,
        ProtectedKeyError::Unavailable => DeviceError::Unavailable,
        ProtectedKeyError::Os { op, code } => DeviceError::Os { op, code },
        ProtectedKeyError::InvalidName => DeviceError::Record("key name"),
        // `ProtectedKeyError` is non-exhaustive: an error this build does not know is a failure, never a pass.
        _ => DeviceError::Unavailable,
    }
}

/// What a status line may say. Reading it never prompts and never changes anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceState {
    /// Nothing on this device can hold the key.
    Unsupported,
    /// The device can enrol and has not. On macOS this cannot be probed without trying, so a missing entitlement
    /// shows up as [`DeviceError::Unsupported`] when enrolling.
    Available,
    /// A record exists and its OS key is present.
    Enrolled,
    /// A record exists and its OS key is gone: the password and the Secret Key are needed.
    Invalidated,
    /// The state cannot be read now (OS service unavailable, record unreadable).
    Unavailable,
}

impl DeviceState {
    pub fn as_str(self) -> &'static str {
        match self {
            DeviceState::Unsupported => "unsupported",
            DeviceState::Available => "available",
            DeviceState::Enrolled => "enrolled",
            DeviceState::Invalidated => "invalidated",
            DeviceState::Unavailable => "unavailable",
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Record {
    format: String,
    account: String,
    mechanism: String,
    blob: String,
    /// Records from before this was kept were all made for a fingerprint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    protection: Option<String>,
}

/// The record's `protection` for a key the Mac's login password opens.
const PASSWORD_PROTECTION: &str = "user-presence";

/// The fingerprint wherever there is one, the login password where there is none, and nothing while a reader is only
/// away: an enrolment made then would keep the weaker protection for good.
fn protection_for(found: Fingerprint) -> Option<Protection> {
    match found {
        Fingerprint::Usable => Some(Protection::BiometryCurrentSet),
        Fingerprint::Absent => Some(Protection::UserPresence),
        Fingerprint::NotNow => None,
    }
}

/// The protection to enrol with, or the refusal while the reader is away.
fn enrol_protection(found: Fingerprint) -> Result<Protection, DeviceError> {
    protection_for(found).ok_or(DeviceError::Unavailable)
}

/// What the person is asked for to unlock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    TouchId,
    MacPassword,
    Hello,
    None,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::TouchId => "touch_id",
            Method::MacPassword => "mac_password",
            Method::Hello => "hello",
            Method::None => "none",
        }
    }

    fn of(mechanism: &str, protection: Protection) -> Method {
        match (mechanism, protection) {
            ("secure-enclave", Protection::UserPresence) => Method::MacPassword,
            ("secure-enclave", Protection::BiometryCurrentSet) => Method::TouchId,
            ("windows-hello", _) => Method::Hello,
            _ => Method::None,
        }
    }
}

impl Record {
    fn method(&self) -> Method {
        let protection = if self.protection.as_deref() == Some(PASSWORD_PROTECTION) {
            Protection::UserPresence
        } else {
            Protection::BiometryCurrentSet
        };
        Method::of(&self.mechanism, protection)
    }
}

/// How the person turned on device unlock for this vault, read from its record; `None` when they have not. Never
/// prompts.
pub fn enrolled_method(vault_path: &Path, account: &str) -> Option<Method> {
    let bytes = std::fs::read(record_path(vault_path).ok()?).ok()?;
    let record: Record = serde_json::from_slice(&bytes).ok()?;
    let ours = record.format == RECORD_FORMAT
        && record.account == account
        && record.mechanism == MECHANISM;
    ours.then(|| record.method())
}

/// The device unlock of one vault on one device.
pub struct DeviceUnlock {
    key: ProtectedKey,
    record: PathBuf,
    account: String,
}

fn record_path(vault_path: &Path) -> Result<PathBuf, DeviceError> {
    let mut name = vault_path
        .file_name()
        .ok_or(DeviceError::Record("vault path has no file name"))?
        .to_os_string();
    name.push(".device");
    Ok(vault_path.with_file_name(name))
}

fn device_aad(account: &str) -> Vec<u8> {
    Aad {
        account,
        purpose: "device-root-key",
        collection: "",
        item: "",
        revision: RECORD_REVISION,
    }
    .encode()
}

impl DeviceUnlock {
    /// Handle for the vault file at `vault_path` whose account is `account`, with its OS key in `namespace`.
    /// Touches nothing.
    pub fn new(
        namespace: &Namespace,
        vault_path: &Path,
        account: &str,
    ) -> Result<DeviceUnlock, DeviceError> {
        // One OS key per account, so two vaults on one device never share or replace each other's key.
        let key = ProtectedKey::new(namespace, &format!("vault-root.{account}"))
            .map_err(from_protected)?;
        Ok(DeviceUnlock {
            key,
            record: record_path(vault_path)?,
            account: account.to_string(),
        })
    }

    /// The record for this vault and this OS, or `None`. A record of another account or another OS mechanism is
    /// ignored; one of another format version is an error and is left in place.
    fn read_record(&self) -> Result<Option<Record>, DeviceError> {
        let length = match std::fs::metadata(&self.record) {
            Ok(meta) => meta.len(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(DeviceError::Record("cannot be read")),
        };
        if length > MAX_RECORD_BYTES {
            return Err(DeviceError::Record("too large"));
        }
        let bytes =
            std::fs::read(&self.record).map_err(|_| DeviceError::Record("cannot be read"))?;
        let record: Record =
            serde_json::from_slice(&bytes).map_err(|_| DeviceError::Record("malformed"))?;
        if record.format != RECORD_FORMAT {
            return Err(DeviceError::Record("unknown version"));
        }
        if record.account != self.account || record.mechanism != MECHANISM {
            return Ok(None);
        }
        Ok(Some(record))
    }

    fn write_record(&self, blob: &[u8], protection: Protection) -> Result<(), DeviceError> {
        let record = Record {
            format: RECORD_FORMAT.to_string(),
            account: self.account.clone(),
            mechanism: MECHANISM.to_string(),
            blob: hex_encode(blob),
            protection: (protection == Protection::UserPresence)
                .then(|| PASSWORD_PROTECTION.to_string()),
        };
        let bytes =
            serde_json::to_vec_pretty(&record).map_err(|_| DeviceError::Record("encode"))?;
        if let Some(parent) = self.record.parent() {
            rightkit_fs::ensure_private_dir(parent)
                .map_err(|_| DeviceError::Record("directory cannot be made"))?;
        }
        rightkit_fs::atomic_write_private(&self.record, &bytes)
            .map_err(|_| DeviceError::Record("cannot be written"))
    }

    fn remove_record(&self) -> Result<(), DeviceError> {
        match std::fs::remove_file(&self.record) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(DeviceError::Record("cannot be removed")),
        }
    }

    /// Drop a shortcut that can never open again. Best effort: a record that stays is retired again next time.
    fn retire(&self) {
        let _record_removed = self.remove_record().is_ok();
        let _key_removed = self.key.delete().is_ok();
    }

    /// What the person is asked for: what they turned on, else what turning it on now would ask. Never prompts.
    pub fn method(&self) -> Method {
        match self.read_record() {
            Ok(Some(record)) => record.method(),
            _ => Method::of(
                MECHANISM,
                protection_for(fingerprint()).unwrap_or(Protection::BiometryCurrentSet),
            ),
        }
    }

    /// Whether this device is enrolled, without prompting.
    pub fn state(&self) -> DeviceState {
        let platform = cfg!(target_os = "macos") || hello_supported();
        match self.read_record() {
            Err(_) => DeviceState::Unavailable,
            Ok(None) => {
                if platform {
                    DeviceState::Available
                } else {
                    DeviceState::Unsupported
                }
            }
            Ok(Some(_)) => match self.key.public_key() {
                Ok(Some(_)) => DeviceState::Enrolled,
                // A record exists only because its key did.
                Ok(None) | Err(ProtectedKeyError::Invalidated) => DeviceState::Invalidated,
                Err(ProtectedKeyError::Unsupported) => DeviceState::Unsupported,
                Err(_) => DeviceState::Unavailable,
            },
        }
    }

    /// Seal `root` under a fresh OS key and keep the record. Any earlier enrolment of this vault on this device is
    /// replaced, and is lost if this fails (the password and the Secret Key still unlock). May prompt.
    pub(crate) fn enroll_root(&self, root: &Key) -> Result<(), DeviceError> {
        // Asked before anything is removed: it cannot be turned on while the reader is away.
        let protection = enrol_protection(fingerprint())?;
        // The old record goes first: once the old key is deleted it could only fail.
        self.remove_record()?;
        // A key from an earlier enrolment is never reused: its protection level and history are unknown.
        self.key.delete().map_err(from_protected)?;
        match self.seal_and_keep(root, protection) {
            Ok(()) => Ok(()),
            Err(e) => {
                let _key_removed = self.key.delete().is_ok();
                Err(e)
            }
        }
    }

    fn seal_and_keep(&self, root: &Key, protection: Protection) -> Result<(), DeviceError> {
        let aad = device_aad(&self.account);
        // Touch ID of the CURRENT set: adding or removing a finger invalidates the key by design. A Mac with no
        // fingerprint to use takes its login password instead, and keeps doing so if a reader is added.
        self.key.create(protection).map_err(from_protected)?;
        let blob = self.key.seal(root.expose(), &aad).map_err(from_protected)?;
        // Open it once before keeping it: a blob that does not open is not an enrolment.
        let proof = self
            .key
            .unseal(&blob, &aad, REASON_ENROLL)
            .map_err(from_protected)?;
        if !proof.ct_eq(&Secret::from_bytes(root.expose().to_vec())) {
            return Err(DeviceError::Record(
                "sealed key did not open to the same key",
            ));
        }
        self.write_record(&blob, protection)
    }

    /// Ask the OS to verify the person and release the root key. Prompts. A key that can never open again retires
    /// the record and answers [`DeviceError::Invalidated`].
    pub(crate) fn release_root(&self) -> Result<Key, DeviceError> {
        let record = self.read_record()?.ok_or(DeviceError::NotEnabled)?;
        let blob = hex_decode(&record.blob).ok_or(DeviceError::Record("malformed"))?;
        let aad = device_aad(&self.account);
        match self.key.unseal(&blob, &aad, REASON_UNLOCK) {
            Ok(secret) => match Key::from_slice(secret.expose_bytes()) {
                Ok(root) => Ok(root),
                Err(_) => {
                    self.retire();
                    Err(DeviceError::Invalidated)
                }
            },
            Err(e) => {
                let e = from_protected(e);
                if matches!(e, DeviceError::Invalidated) {
                    self.retire();
                }
                Err(e)
            }
        }
    }

    /// Turn the shortcut off: remove the record, then the OS key. Needs no prompt and no unlocked vault. Idempotent.
    pub fn unenroll(&self) -> Result<(), DeviceError> {
        self.remove_record()?;
        match self.key.delete() {
            Ok(_) | Err(ProtectedKeyError::Unsupported) => Ok(()),
            Err(e) => Err(from_protected(e)),
        }
    }

    /// Enrol this device with the vault's current root key. The vault must be unlocked and be this account's.
    pub fn enroll(&self, vault: &Vault) -> Result<(), DeviceError> {
        self.check_account(vault)?;
        let root = vault.export_root()?;
        self.enroll_root(&root)
    }

    /// Unlock `vault` through the OS. A key that can never open again retires the record and answers
    /// [`DeviceError::Invalidated`]; the caller falls back to the password and the Secret Key.
    pub fn unlock(&self, vault: &mut Vault) -> Result<(), DeviceError> {
        self.check_account(vault)?;
        let root = self.release_root()?;
        self.open(vault, root)
    }

    /// Open `vault` with a released root. A root that is not the vault's retires the record.
    pub(crate) fn open(&self, vault: &mut Vault, root: Key) -> Result<(), DeviceError> {
        match vault.unlock_with_root(root) {
            Ok(()) => Ok(()),
            Err(Error::UnlockFailed) => {
                self.retire();
                Err(DeviceError::Invalidated)
            }
            Err(e) => Err(DeviceError::Vault(e)),
        }
    }

    fn check_account(&self, vault: &Vault) -> Result<(), DeviceError> {
        if vault.account() == self.account {
            Ok(())
        } else {
            Err(DeviceError::Record("account does not match the vault"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{KdfParams, Vault};

    const PASSWORD: &str = "correct horse battery staple";

    #[test]
    fn the_password_protects_only_where_no_fingerprint_can_be_used() {
        let usable = Some(Protection::BiometryCurrentSet);
        assert_eq!(protection_for(Fingerprint::Usable), usable);
        let absent = Some(Protection::UserPresence);
        assert_eq!(protection_for(Fingerprint::Absent), absent);
        // A reader that is only away chooses nothing.
        assert_eq!(protection_for(Fingerprint::NotNow), None);
        assert!(matches!(
            enrol_protection(Fingerprint::NotNow),
            Err(DeviceError::Unavailable)
        ));
        for (mechanism, protection, method) in [
            ("secure-enclave", Protection::BiometryCurrentSet, "touch_id"),
            ("secure-enclave", Protection::UserPresence, "mac_password"),
            ("windows-hello", Protection::BiometryCurrentSet, "hello"),
            ("none", Protection::BiometryCurrentSet, "none"),
        ] {
            assert_eq!(Method::of(mechanism, protection).as_str(), method);
        }
    }

    #[test]
    fn a_record_without_a_protection_is_a_fingerprint_one() -> Result<(), serde_json::Error> {
        let old: Record = serde_json::from_str(
            r#"{"format":"f","account":"a","mechanism":"secure-enclave","blob":"00"}"#,
        )?;
        assert_eq!(old.method(), Method::TouchId);
        let password: Record = serde_json::from_str(
            r#"{"format":"f","account":"a","mechanism":"secure-enclave","blob":"00","protection":"user-presence"}"#,
        )?;
        assert_eq!(password.method(), Method::MacPassword);
        Ok(())
    }

    /// The OS key cannot run here, so this starts where it ends: the root it released, against the vault file (S5, S6).
    #[test]
    fn a_released_root_opens_only_the_untampered_vault_of_that_root(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let namespace = Namespace::new("app.example.device-test")?;
        let dir = std::env::temp_dir().join(format!("rkpv-device-{}", std::process::id()));
        let path = dir.join("vault.rkpv");
        let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
        let device = DeviceUnlock::new(&namespace, &path, vault.account())?;
        let root = vault.export_root()?;
        let file: serde_json::Value = serde_json::from_slice(&vault.to_bytes()?)?;
        let opened =
            |file: &serde_json::Value, root: Key| -> Result<bool, Box<dyn std::error::Error>> {
                let mut vault = Vault::open_from_bytes(&serde_json::to_vec(file)?)?;
                Ok(device.open(&mut vault, root).is_ok() && vault.is_unlocked())
            };
        assert!(opened(&file, root.copy())?);
        for (field, value) in [
            ("salt", serde_json::json!("00".repeat(16))),
            (
                "kdf",
                serde_json::json!({ "memory_kib": 131_072, "iterations": 2, "lanes": 1 }),
            ),
            ("manifest", serde_json::json!({ "item_x": "00" })),
        ] {
            let mut damaged = file.clone();
            damaged[field] = value;
            assert!(!opened(&damaged, root.copy())?, "{field}");
        }
        vault.rotate_root()?;
        let rotated: serde_json::Value = serde_json::from_slice(&vault.to_bytes()?)?;
        assert!(!opened(&rotated, root.copy())?);
        Ok(())
    }
}
