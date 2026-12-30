//! macOS Data Protection Keychain helpers for shared App Group / Keychain Access Group items.
//!
//! Matches `RightKitCredentials` (`PresenceGatedSecrets.swift` / `RightKitRootKeyStore.swift`) byte for byte:
//! `kSecClassGenericPassword`, `kSecUseDataProtectionKeychain = true`, `kSecAttrSynchronizable = false`,
//! `kSecAttrAccessGroup`, `kSecAttrService`, `kSecAttrAccount`, and `kSecAttrAccessControl`
//! (`kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly` + `biometryCurrentSet` or `userPresence`).
//!
//! Requires the host executable to carry a matching `keychain-access-groups` entitlement; an unsigned or
//! unentitled process receives `errSecMissingEntitlement` (-34018), mapped to `Error::Unavailable`.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use crate::error::{Error, Result};

type CFTypeRef = *const c_void;
type OSStatus = i32;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFBooleanTrue: CFTypeRef;
    static kCFBooleanFalse: CFTypeRef;
    static kCFTypeDictionaryKeyCallBacks: u8;
    static kCFTypeDictionaryValueCallBacks: u8;
    fn CFRelease(cf: CFTypeRef);
    fn CFDictionaryCreate(
        allocator: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        count: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFTypeRef;
    fn CFDataCreate(allocator: CFTypeRef, bytes: *const u8, length: isize) -> CFTypeRef;
    fn CFStringCreateWithBytes(
        allocator: CFTypeRef,
        bytes: *const u8,
        length: isize,
        encoding: u32,
        is_external: u8,
    ) -> CFTypeRef;
    fn CFErrorGetCode(error: CFTypeRef) -> isize;
}

#[link(name = "Security", kind = "framework")]
extern "C" {
    static kSecClass: CFTypeRef;
    static kSecClassGenericPassword: CFTypeRef;
    static kSecAttrService: CFTypeRef;
    static kSecAttrAccount: CFTypeRef;
    static kSecAttrAccessGroup: CFTypeRef;
    static kSecAttrSynchronizable: CFTypeRef;
    static kSecUseDataProtectionKeychain: CFTypeRef;
    static kSecValueData: CFTypeRef;
    static kSecAttrAccessControl: CFTypeRef;
    static kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly: CFTypeRef;
    fn SecAccessControlCreateWithFlags(
        allocator: CFTypeRef,
        protection: CFTypeRef,
        flags: usize,
        error: *mut CFTypeRef,
    ) -> CFTypeRef;
    fn SecItemAdd(attributes: CFTypeRef, result: *mut CFTypeRef) -> OSStatus;
    fn SecItemDelete(query: CFTypeRef) -> OSStatus;
}

const ERR_USER_CANCELED: OSStatus = -128;
const ERR_AUTH_FAILED: OSStatus = -25293;
const ERR_DUPLICATE: OSStatus = -25299;
const ERR_NOT_FOUND: OSStatus = -25300;
const ERR_INTERACTION_NOT_ALLOWED: OSStatus = -25308;
const ERR_MISSING_ENTITLEMENT: OSStatus = -34018;
const ACL_USER_PRESENCE: usize = 1 << 0;
const ACL_BIOMETRY_CURRENT_SET: usize = 1 << 3;
const CF_STRING_UTF8: u32 = 0x0800_0100;

/// Owner-presence gate enforced by the macOS Data Protection Keychain ACL on a shared group secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupPresence {
    /// Currently enrolled Touch ID / biometry; adding or removing a finger invalidates the item.
    BiometryCurrentSet,
    /// Enrolled biometry or the device login password.
    UserPresence,
}

struct Cf(CFTypeRef);

impl Cf {
    fn raw(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is a +1 CoreFoundation reference obtained from a Create/Copy call.
            unsafe { CFRelease(self.0) };
        }
    }
}

fn own(raw: CFTypeRef, op: &'static str) -> Result<Cf> {
    if raw.is_null() {
        Err(Error::Backend { op, code: 0 })
    } else {
        Ok(Cf(raw))
    }
}

fn cf_string(text: &str) -> Result<Cf> {
    // SAFETY: `text` pointer and length are valid UTF-8 bytes copied by CoreFoundation.
    own(
        unsafe {
            CFStringCreateWithBytes(
                null(),
                text.as_ptr(),
                text.len() as isize,
                CF_STRING_UTF8,
                0,
            )
        },
        "cf_string",
    )
}

fn cf_data(bytes: &[u8]) -> Result<Cf> {
    // SAFETY: `bytes` pointer and length are valid for the duration of `CFDataCreate`, which copies them.
    own(
        unsafe { CFDataCreate(null(), bytes.as_ptr(), bytes.len() as isize) },
        "cf_data",
    )
}

fn cf_dict(pairs: &[(CFTypeRef, CFTypeRef)]) -> Result<Cf> {
    let keys: Vec<CFTypeRef> = pairs.iter().map(|p| p.0).collect();
    let values: Vec<CFTypeRef> = pairs.iter().map(|p| p.1).collect();
    // SAFETY: all keys and values are valid CFTypeRef objects; standard CFType callbacks retain them.
    own(
        unsafe {
            CFDictionaryCreate(
                null(),
                keys.as_ptr(),
                values.as_ptr(),
                pairs.len() as isize,
                (&kCFTypeDictionaryKeyCallBacks as *const u8).cast(),
                (&kCFTypeDictionaryValueCallBacks as *const u8).cast(),
            )
        },
        "cf_dict",
    )
}

fn map_dp_status(op: &'static str, status: OSStatus) -> Error {
    match status {
        ERR_INTERACTION_NOT_ALLOWED => Error::InteractionRequired,
        ERR_USER_CANCELED | ERR_AUTH_FAILED => Error::Denied,
        ERR_MISSING_ENTITLEMENT => Error::Unavailable(
            "data-protection keychain access requires the keychain-access-groups entitlement"
                .into(),
        ),
        code => Error::Backend {
            op,
            code: i64::from(code),
        },
    }
}

fn validate_non_empty(what: &'static str, value: &str) -> Result<()> {
    if value.is_empty() {
        return Err(Error::Invalid {
            what,
            reason: "must not be empty".into(),
        });
    }
    Ok(())
}

/// Creates or replaces a non-synchronizable, presence-gated secret in the macOS Data Protection Keychain
/// under `access_group` / `service` / `account` (matching `RightKitRootKeyStore.store`).
pub fn set_group_secret(
    access_group: &str,
    service: &str,
    account: &str,
    bytes: &[u8],
    presence: GroupPresence,
) -> Result<()> {
    validate_non_empty("access_group", access_group)?;
    validate_non_empty("service", service)?;
    validate_non_empty("account", account)?;
    if bytes.is_empty() {
        return Err(Error::Invalid {
            what: "secret",
            reason: "must not be empty".into(),
        });
    }
    let flags = match presence {
        GroupPresence::BiometryCurrentSet => ACL_BIOMETRY_CURRENT_SET,
        GroupPresence::UserPresence => ACL_USER_PRESENCE,
    };
    let mut err: CFTypeRef = null();
    // SAFETY: constant protection class and valid SecAccessControlCreateFlags bitmask.
    let access_raw = unsafe {
        SecAccessControlCreateWithFlags(
            null(),
            kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly,
            flags,
            &mut err,
        )
    };
    if access_raw.is_null() {
        let code = if err.is_null() {
            0
        } else {
            let err_cf = Cf(err);
            // SAFETY: `err_cf` is a CFError returned by `SecAccessControlCreateWithFlags`.
            unsafe { CFErrorGetCode(err_cf.raw()) as OSStatus }
        };
        return Err(map_dp_status("access_control", code));
    }
    let access = Cf(access_raw);
    let cf_group = cf_string(access_group)?;
    let cf_service = cf_string(service)?;
    let cf_account = cf_string(account)?;
    let cf_value = cf_data(bytes)?;
    // SAFETY: Security/CoreFoundation static symbols and live owned CF references.
    let identity = unsafe {
        cf_dict(&[
            (kSecClass, kSecClassGenericPassword),
            (kSecAttrService, cf_service.raw()),
            (kSecAttrAccount, cf_account.raw()),
            (kSecAttrAccessGroup, cf_group.raw()),
            (kSecAttrSynchronizable, kCFBooleanFalse),
            (kSecUseDataProtectionKeychain, kCFBooleanTrue),
        ])?
    };
    // SAFETY: Security/CoreFoundation static symbols and live owned CF references.
    let attrs = unsafe {
        cf_dict(&[
            (kSecClass, kSecClassGenericPassword),
            (kSecAttrService, cf_service.raw()),
            (kSecAttrAccount, cf_account.raw()),
            (kSecAttrAccessGroup, cf_group.raw()),
            (kSecAttrSynchronizable, kCFBooleanFalse),
            (kSecUseDataProtectionKeychain, kCFBooleanTrue),
            (kSecValueData, cf_value.raw()),
            (kSecAttrAccessControl, access.raw()),
        ])?
    };
    // SAFETY: `attrs` is a valid CFDictionary.
    let mut status = unsafe { SecItemAdd(attrs.raw(), null_mut()) };
    if status == ERR_DUPLICATE {
        // SAFETY: `identity` is a valid CFDictionary targeting only this access group/service/account.
        let removed = unsafe { SecItemDelete(identity.raw()) };
        if removed != 0 && removed != ERR_NOT_FOUND {
            return Err(map_dp_status("group_secret_delete", removed));
        }
        // SAFETY: `attrs` is still live and valid.
        status = unsafe { SecItemAdd(attrs.raw(), null_mut()) };
    }
    if status == 0 {
        Ok(())
    } else {
        Err(map_dp_status("group_secret_add", status))
    }
}

/// Deletes a secret from the macOS Data Protection Keychain under `access_group` / `service` / `account`.
/// Returns `Ok(true)` if an item was removed and `Ok(false)` if none existed.
pub fn delete_group_secret(access_group: &str, service: &str, account: &str) -> Result<bool> {
    validate_non_empty("access_group", access_group)?;
    validate_non_empty("service", service)?;
    validate_non_empty("account", account)?;
    let cf_group = cf_string(access_group)?;
    let cf_service = cf_string(service)?;
    let cf_account = cf_string(account)?;
    // SAFETY: Security/CoreFoundation static symbols and live owned CF references.
    let identity = unsafe {
        cf_dict(&[
            (kSecClass, kSecClassGenericPassword),
            (kSecAttrService, cf_service.raw()),
            (kSecAttrAccount, cf_account.raw()),
            (kSecAttrAccessGroup, cf_group.raw()),
            (kSecAttrSynchronizable, kCFBooleanFalse),
            (kSecUseDataProtectionKeychain, kCFBooleanTrue),
        ])?
    };
    // SAFETY: `identity` is a valid CFDictionary.
    match unsafe { SecItemDelete(identity.raw()) } {
        0 => Ok(true),
        ERR_NOT_FOUND => Ok(false),
        other => Err(map_dp_status("group_secret_delete", other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_arguments_are_refused_before_touching_keychain() {
        assert!(matches!(
            set_group_secret(
                "",
                "svc",
                "acct",
                b"1234",
                GroupPresence::BiometryCurrentSet
            ),
            Err(Error::Invalid {
                what: "access_group",
                ..
            })
        ));
        assert!(matches!(
            set_group_secret("grp", "", "acct", b"1234", GroupPresence::UserPresence),
            Err(Error::Invalid {
                what: "service",
                ..
            })
        ));
        assert!(matches!(
            set_group_secret("grp", "svc", "", b"1234", GroupPresence::UserPresence),
            Err(Error::Invalid {
                what: "account",
                ..
            })
        ));
        assert!(matches!(
            set_group_secret("grp", "svc", "acct", b"", GroupPresence::UserPresence),
            Err(Error::Invalid { what: "secret", .. })
        ));
        assert!(matches!(
            delete_group_secret("", "svc", "acct"),
            Err(Error::Invalid {
                what: "access_group",
                ..
            })
        ));
    }

    #[test]
    fn missing_entitlement_maps_to_unavailable() {
        assert!(matches!(
            map_dp_status("group_secret_add", ERR_MISSING_ENTITLEMENT),
            Error::Unavailable(_)
        ));
    }
}
