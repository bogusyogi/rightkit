//! `rightkit-content-records`: content records (reusable media keyed by venture, channel and account, with
//! stable occurrence ids), per-platform cooldowns, expiry, withdrawal, caption and CTA variants, and the
//! experiment verdict.
//!
//! - [`commands`]: the record, variant, occurrence and next-allowed commands, routed by [`dispatch`].
//! - [`experiments`]: the declared primary metric and the variant summary (winner or insufficient evidence).
//! - [`gate`]: [`may_publish`], the question the publish path asks before it posts a calendar entry.
//! - [`rules`]: the checks that need no database (cooldown, expiry, derived state, verdicts).
//! - [`protocol`]: the payload shapes.
//! - [`store`]: the port the host implements: [`ContentStore`] over its own tables, and the publish job and
//!   metric observations the experiment reads.
//!
//! The rules hold no SQL. The schema of `content_records`, `content_variants`, `content_occurrences` and
//! `content_primary_metrics` is the host's, with its migrations. Nothing here posts.

pub mod commands;
pub mod experiments;
pub mod gate;
pub mod protocol;
pub mod rules;
pub mod store;

pub use commands::{dispatch, METHODS, WRITE_METHODS};
pub use gate::may_publish;
pub use rightkit_social_publish::Fail;
pub use store::{ContentStore, Observation};
