//! `rightkit-vault-health`: local vault health for RightPass (W5-01).
//!
//! - [`analyze`] / [`analyze_with`]: reused, duplicate, weak and old items, and a missing-2FA hint, as a [`HealthReport`]
//!   of ids, group labels, booleans and scores. No secret, hash or prefix is in a report.
//! - [`BreachChecker`], [`BreachScanner`], [`DisabledBreachChecker`], [`apply_breach_check`]: the opt-in k-anonymity
//!   breach check; only a 5-character SHA-1 prefix ever reaches a checker.
//! - `pwned::PwnedPasswords` (feature `pwned-http`): the checker over `rightkit-http`, pinned to api.pwnedpasswords.com.

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod analyze;
mod breach;
mod common;
mod error;
#[cfg(feature = "pwned-http")]
pub mod pwned;
mod report;
mod strength;
mod twofa;

pub use analyze::{analyze, analyze_with, HealthInput, Options};
pub use breach::{
    apply_breach_check, parse_range, BreachChecker, BreachScanner, DisabledBreachChecker,
    RangeEntry, PREFIX_LEN,
};
pub use error::BreachError;
pub use report::{HealthReport, ItemHealth, Summary};
pub use strength::{assess, Strength, WeakReason};
