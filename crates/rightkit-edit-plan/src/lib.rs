//! Edit plans and the decision ledger for projects of `rightkit-video-project`.
//!
//! - [`ledger`]: append-only, hash-chained decision ledger.
//! - [`plan`]: an edit plan validated and applied as one revision group.
//! - [`plan_intent`]: the record that settles an interrupted application.
//! - [`diff`]: structural diff of two timelines.
//! - [`cmd`]: the `plan.*` methods and the single-revision apply.
//! - `listing` (feature `engine-commands`): `editplan.list`, the stored editorial plans in output time.

pub mod cmd;
pub mod diff;
pub mod error;
pub mod ledger;
#[cfg(feature = "engine-commands")]
pub mod listing;
pub mod plan;
pub mod plan_intent;

pub use error::{LedgerError, PlanIssue};

/// What one host stores in its projects under its own name.
#[derive(Debug, Clone, Copy)]
pub struct Profile {
    /// `schema` of an edit-plan document.
    pub plan_schema: &'static str,
    /// `schema` of a plan-intent file.
    pub intent_schema: &'static str,
    /// Name written into the ledger's lock file.
    pub lock_label: &'static str,
    /// `reason` of the receipt `plan.rollback` writes.
    pub rollback_reason: &'static str,
    /// `reason` of the receipt [`cmd::apply_actions`] writes.
    pub batch_reason: &'static str,
}
