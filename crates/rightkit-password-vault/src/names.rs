//! The names a vault is written with, in one place for the desktop engine, the browser host and the phone providers, so
//! one vault opens on each. Changing a file or field name makes existing vaults unreadable.

/// The directory under the app's data folder that holds the vault file.
pub const VAULT_DIR: &str = "vault";
/// The vault file in [`VAULT_DIR`], and the file an accounts folder holds before it lists any account.
pub const VAULT_FILE: &str = "vault.rkpv";
/// The field of a passkey item that holds its relying party id.
pub const PASSKEY_RP_ID_FIELD: &str = "rp_id";
/// The field of a passkey item that holds its credential id (base64url, no padding).
pub const PASSKEY_CREDENTIAL_ID_FIELD: &str = "credential_id";
/// The secret field of a login that holds its password.
pub const LOGIN_PASSWORD_FIELD: &str = "password";
/// The field of a login that lists the native apps it may be filled into, one per line.
pub const APP_BINDINGS_FIELD: &str = "app_bindings";
/// The engine method the app's browser host calls while an agent is using the browser.
pub const BROWSER_LOCKDOWN: &str = "vault.browser.lockdown";
