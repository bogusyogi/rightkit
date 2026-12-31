//! The shared core of a vault's platform providers, in safe Rust.
//!
//! * **Where the vault is**: [`Layout`] names the vault directory, the file and the field names the host uses. The
//!   reserved agent collection is the vault package's own constant. Nothing else about the host's names is built in.
//! * **Opening**: [`Session::open`] takes this process's claim and unlocks the file with a 32-byte root key the host
//!   released after its own user verification. A claim waits up to ten seconds for another thread's; the same thread answers `locked`. [`Session::open_read_only`] and
//!   [`Session::open_from_bytes`] take no claim and never write: a read-only copy (the AutoFill extension's) has no method
//!   that could.
//! * **Logins**: [`ops::list_logins`], [`ops::reveal_login`], [`ops::save_login`]. A page is believed only through the
//!   matcher's `WebBinding` (exact origin plus explicit aliases), and a native app only through `decide_app`.
//! * **Passkeys**: [`ops::list_passkeys`], [`ops::create_passkey`], [`ops::get_assertion`], over `rightkit-passkeys`. The
//!   caller is validated before the vault file is read; a device-bound counter is stored before its signature is released.
//! * **AutoFill copy**: [`Session::identities_json`], [`Session::password_fill_json`], [`Session::passkey_assert_json`].
//! * **Phone**: [`ops::enrol`] (the root key, once, for the platform key store to seal), [`ops::save_login`],
//!   [`ops::generate`], [`ops::create_passkey`], and the card and address fills [`ops::fill_items`], [`ops::card_fill`],
//!   [`ops::address_fill`]. A reply that holds a secret ([`ops::generate`], [`ops::reveal_login`], [`ops::card_fill`],
//!   [`Session::password_fill_json`]) is a zeroing byte buffer; [`ops::envelope_secret`] wraps it for a host.
//! * **The host's vault screens**: [`items::call`] (browse, read, save, trash, import, strength and check-up).
//!
//! Every refusal is a [`Failure`] with a stable code, a fixed detail and a [`Status`]. No error carries a value.
//! The host's boundary (a JNI call, a C ABI function, a Swift wrapper) is not in this crate. [`ops::envelope`] is a plain
//! function that renders a result as the JSON reply text a host may read; the crate itself does no I/O beyond the vault
//! file.

#![forbid(unsafe_code)]

pub mod assetlinks;
pub mod caller;
#[cfg(feature = "sync")]
pub mod cloudflare;
mod error;
mod filelock;
pub mod items;
mod layout;
pub mod lock;
pub mod logins;
#[cfg(feature = "sync")]
pub mod net;
pub mod ops;
#[cfg(feature = "sync")]
pub mod pairing;
#[cfg(feature = "sync")]
pub mod phone;
#[cfg(feature = "sync")]
mod phone_turn;
mod reply;
pub mod session;
pub mod signals;
#[cfg(feature = "sync")]
pub mod signin;
mod status;
mod store;
pub mod webauthn;

pub use error::Failure;
pub use layout::Layout;
#[cfg(feature = "record-store")]
pub use session::password_candidates_at;
pub use session::{password_fill_at, Session};
pub use status::Status;

#[cfg(test)]
mod provider_scale_tests;

#[cfg(test)]
pub(crate) mod test_support {
    use crate::layout::Layout;

    /// A layout of synthetic names. Not any product's names.
    pub(crate) fn synthetic() -> Layout {
        Layout {
            vault_dir: "vault".to_string(),
            vault_file: "vault.rkpv".to_string(),
            passkey_record_field: "passkey_record".to_string(),
            passkey_rp_id_field: "rp_id".to_string(),
            passkey_credential_id_field: "credential_id".to_string(),
            login_password_field: "password".to_string(),
            app_bindings_field: "app_bindings".to_string(),
        }
    }
}
