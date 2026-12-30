//! The WebAssembly binding of the RightPass vault core (W3-06).
//!
//! * [`Core`] is one unlocked vault as plain Rust: JSON strings and bytes in, JSON strings and bytes out, the exact
//!   surface of `web/src/crypto/pkg.d.ts`. It runs natively (the offline consumer proves it) and in a browser.
//! * [`PairingSession`], [`RecoveryKeys`], [`roster_verify`] and the passkey (PRF) functions are the enrollment
//!   surface of `web/src/enroll/pkg-enroll.d.ts` (W3-07), also as plain Rust.
//! * With `wasm32` the `wasm` module exports it through wasm-bindgen as `VaultCore`, `generate_password`,
//!   `abi_version`, `kdf_capacity_kib` and the enrollment surface, and nothing else.
//!
//! The vault is `rightkit-password-vault` with no default features and no file: it lives in memory, and the browser
//! keeps ciphertext only. See README.md for the build command.
//!
//! Unreviewed: neither this binding nor the vault format has had an independent cryptographic review.

// Unsafe code is refused everywhere but the wasm-bindgen exports, whose generated glue is unsafe; each other module
// denies it again, so this only opens `wasm`.
#![cfg_attr(not(target_arch = "wasm32"), deny(unsafe_code))]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::indexing_slicing
)]

pub mod account;
mod app;
mod backup;
mod browse;
mod checkup;
mod crypt;
mod error;
mod import;
mod keys;
mod lock;
mod manage;
mod origin;
#[cfg(test)]
mod page_tests;
mod prf;
mod prf_enroll;
mod provider;
pub mod recovery;
mod roster;
mod schedule;
mod session;
mod sheet;
mod signin;
mod signup;
mod sync;
pub mod totp;
mod wire;

#[cfg(target_arch = "wasm32")]
mod wasm;

pub use app::{app, use_app};
pub use backup::BackupFile;
pub use error::{Code, CoreError, Result};
pub use import::MAX_IMPORT_BYTES;
pub use keys::{CoreKeys, Made};
pub use lock::{LockEvent, LockPolicy, LockReason, SessionEvent, SessionPhase, DEFAULT_IDLE_MS};
pub use manage::{forms, password_strength};
pub use origin::PinnedOrigin;
pub use prf::{canary_open, canary_seal, PrfInput};
pub use prf_enroll::{PrfBegin, PrfEnrollment, PrfUnlockedBegin, PRF_WINDOW_MS};
pub use provider::{provider_begin, provider_returned, ProviderRedirect};
pub use recovery::{
    prf_unlock_from_hex, recovery_prf_salt_hex, CfRedirect, PendingPasswordRotate, Recovery,
    RecoveryStep, RecoveryUnlock,
};
pub use rightkit_account_client::{AppProfile, PRANA, WARD};
pub use roster::roster_verify;
pub use schedule::{PassEnd, SyncSchedule, CHANGE_DELAY_MS, POLL_MS};
pub use session::PASSWORD_FRESH_MS;
pub use session::{generate_password, seconds, Core};
pub use sheet::{RecoverySheet, SIGN_IN_ADDRESS, WARNING};
pub use signin::{SignIn, WorkerRequest};
pub use signup::{
    sign_up_pending, sign_up_takes_over, CreatedVault, Effect, KeyCeremony, Progress, SignUp,
    SignUpConfig, Stage, View,
};
pub use sync::{verify_device_ownership, Call, Fetch, Reply, WebSync};

/// The boundary version. `web/src/crypto/wasm.ts` `WASM_ABI_VERSION` must equal it; bump both with any change to
/// `pkg.d.ts`.
pub const ABI_VERSION: u32 = 15;

/// The vault file format a stored header must carry (`web/src/crypto/types.ts` `VAULT_FORMAT`).
pub const VAULT_FORMAT: &str = "rightkit-password-vault/3";

/// The name of the first collection a new vault gets. The web app takes the first collection it is shown.
pub const FIRST_COLLECTION: &str = "Personal";

/// The ceiling on wasm linear memory, in bytes: `WASM_HEAP_CEILING_BYTES` in `wasm.ts`, and the `--max-memory` link
/// argument in README.md. 256 MiB.
pub const HEAP_CEILING_BYTES: u64 = 256 * 1024 * 1024;

/// Memory kept back from the Argon2id working set for the module itself, the vault and one opened vault's records.
const KDF_RESERVE_BYTES: u64 = 48 * 1024 * 1024;

/// The Argon2id memory this build can allocate, in KiB, for an empty vault: the ceiling less a fixed reserve. `open`
/// also refuses a vault whose records, with its cost, would not fit.
pub const fn kdf_capacity_kib() -> u32 {
    ((HEAP_CEILING_BYTES - KDF_RESERVE_BYTES) / 1024) as u32
}

// ---- bounds, checked before any input is parsed ---------------------------------------------------------------

/// Bytes of a password. `LIMITS.passwordChars` is 1024 characters; four bytes each.
pub const MAX_PASSWORD_BYTES: usize = 4096;
pub const MAX_ID_BYTES: usize = 128;
pub const MAX_FIELD_BYTES: usize = 128;
pub const MAX_OPTIONS_BYTES: usize = 1024;
/// The persisted vault as JSON. About 30 000 typical revisions at base64 size; larger is refused (`memory`).
pub const MAX_PERSISTED_BYTES: usize = 64 * 1024 * 1024;
/// One revision envelope (the vault's own limit, and the store's).
pub const MAX_ENVELOPE_BYTES: usize = 1024 * 1024;
/// A draft as JSON.
pub const MAX_DRAFT_BYTES: usize = 4 * 1024 * 1024;
/// `LIMITS.titleChars`.
pub const MAX_TITLE_CHARS: usize = 512;
/// `LIMITS.secretChars`.
pub const MAX_SECRET_CHARS: usize = 64 * 1024;
pub const MAX_SECRETS: usize = 64;
/// `LIMITS.queryChars`.
pub const MAX_QUERY_CHARS: usize = 256;
/// `LIMITS.searchHits`.
pub const MAX_SEARCH_HITS: usize = 200;
/// A passkey context as JSON: account, device id and a credential id of up to 1024 characters.
pub const MAX_CONTEXT_BYTES: usize = 4096;
/// A roster as JSON. `LIMITS.rosterEntries` in `web/src/enroll/types.ts` is 4096 entries of about 1 KiB each.
pub const MAX_ROSTER_BYTES: usize = 8 * 1024 * 1024;
/// `LIMITS.rosterEntries`.
pub const MAX_ROSTER_ENTRIES: usize = 4096;
/// The largest integer a JavaScript number holds exactly: 2^53 - 1.
pub const MAX_SAFE_SECONDS: f64 = 9_007_199_254_740_991.0;
