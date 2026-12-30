//! `rightkit-vault-health`: local vault health for RightPass.
//!
//! - [`analyze`] / [`analyze_with`] / [`analyze_with_sites`]: reused, duplicate, weak and old items, and a missing-2FA
//!   hint, as a [`HealthReport`] of ids, group labels, booleans and scores. No secret, hash or prefix is in a report.
//! - [`advise`]: one suggested step per item, with a reason code.
//! - [`TwoFactorSites`]: the versioned list of sites that offer two-factor sign-in; a newer list can come from JSON.
//! - [`BreachChecker`], [`BreachScanner`], [`DisabledBreachChecker`], [`apply_breach_check`]: the opt-in k-anonymity
//!   breach check; only a 5-character SHA-1 prefix ever reaches a checker.
//! - `pwned::PwnedPasswords` (feature `pwned-http`): the checker over `rightkit-http`, pinned to api.pwnedpasswords.com.
//! - [`check_up`]: the check-up screen as data: ordered sections of item ids, and what may be said about breaches.
//! - [`check_email`] with [`EmailBreachChecker`]: the opt-in e-mail breach watch; only a 6-character SHA-1 prefix of
//!   the address reaches a checker. `pwned::PwnedAccounts` is the checker, with the owner's own key.
//! - [`scan`] with [`Consent`] and [`Limits`]: development files (`.env`, private keys, credentials, expired tokens) under
//!   roots the owner chose. Content is never returned.

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod advice;
mod analyze;
mod breach;
mod checkup;
mod common;
mod dev_files;
mod email;
mod error;
#[cfg(feature = "pwned-http")]
pub mod pwned;
mod report;
mod strength;
mod twofa;

pub use advice::{advise, Advice, AdviceReason};
pub use analyze::{analyze, analyze_with, analyze_with_sites, HealthInput, Options};
pub use breach::{
    apply_breach_check, parse_range, BreachChecker, BreachScanner, DisabledBreachChecker,
    RangeEntry, PREFIX_LEN,
};
pub use checkup::{check_up, BreachState, CheckUp, Section, SectionKind};
pub use dev_files::{scan, Consent, Finding, FindingKind, Limits, ScanError};
pub use email::{check_email, EmailBreachChecker, EmailRangeEntry, EMAIL_PREFIX_LEN};
pub use error::BreachError;
pub use report::{HealthReport, ItemHealth, Summary};
pub use strength::{assess, Strength, WeakReason};
pub use twofa::{SiteListError, TwoFactorSites, BUILTIN_VERSION};
