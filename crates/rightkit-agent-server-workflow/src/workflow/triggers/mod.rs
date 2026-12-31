//! WP-06 — Daemon-side normalized trigger events and occurrence
//! admission.
//!
//! This module owns three layers, in the order the data flows through
//! them:
//!
//! 1. [`event`] — the post-admission shape of a trigger event.
//!    `NormalizedTriggerEvent`, the trust envelope, and the persisted
//!    projections live here.
//! 2. [`dedupe`] — stable event-id / content-hash / dedupe-key derivation.
//!    The same helper is used by the live write path and the recovery
//!    worker so restarts and replays converge.
//! 3. [`occurrence`] — typed admission policy. Combines the trigger's
//!    `OccurrencePolicy` (dedupe / overlap / misfire / version pin) with
//!    the daemon's wall-clock view to produce one of
//!    `Admit` / `Coalesce` / `Skip` / `Queue` / `Replace` / `Reject`.
//!
//! The upstream `api_triggers` delivery route is responsible for
//! authentication (HMAC), replay suppression, body-size limits, workspace
//! validation, and trust classification; by the time a value reaches
//! this module it has already been authenticated and shaped into a bounded
//! [`NormalizedTriggerEvent`].
//!
//! ## Constraint summary
//!
//! - Every value here is built once. Re-deriving the event id from
//!   `(source, external_id, time)` is the only way to reproduce the id
//!   across restarts and replays; [`dedupe::derive_event_id`] exposes
//!   that derivation.
//! - The trigger id (when present) must use the `wft_` namespace prefix.
//! - The `(source, dedupe_key)` tuple is the storage layer's
//!   idempotency key. Two events with the same tuple but different
//!   content hashes will not collide because `dedupe_key` already folds
//!   in `content_hash`.

#![forbid(unsafe_code)]

pub mod dedupe;
pub mod event;
pub mod occurrence;

// Public surface — what the rest of the daemon reaches into this module
// for. Kept narrow so internal refactors of `dedupe` /
// `occurrence` don't ripple into the rest of the workspace.
pub use dedupe::{derive_dedupe_key, derive_event_id};
pub use event::{
    format_unix_ms_as_iso, NormalizedData, NormalizedTriggerEvent, TrustInfo, TrustLevel,
    TrustOrigin,
};
pub use occurrence::{OccurrenceAdmissionLayer, OccurrenceDecision, OccurrenceInputs};

#[cfg(test)]
mod tests {
    use super::{derive_dedupe_key, occurrence::resolve_cron_due};
    use rightkit_workflow::control_plane::{domain::ContentHash, trigger::DstResolutionPolicy};

    #[test]
    fn retries_share_a_key_but_other_triggers_and_payloads_do_not() {
        let key = |trigger: &str, payload: &[u8]| {
            derive_dedupe_key(
                "monitor",
                "delivery-1",
                &ContentHash::sha256(payload),
                Some(trigger),
            )
        };
        let first = key("build", b"finished");
        assert_eq!(first, key("build", b"finished"));
        assert_ne!(first, key("alert", b"finished"));
        assert_ne!(first, key("build", b"failed"));
    }

    #[test]
    fn cron_uses_the_next_minute_and_rejects_an_unknown_zone() {
        let due = |zone| {
            resolve_cron_due(
                "* * * * *",
                zone,
                1_704_067_259_999,
                DstResolutionPolicy::SkipGap,
            )
        };
        assert_eq!(due("UTC").unwrap(), Some(1_704_067_260_000));
        assert!(due("No/Such_Zone").is_err());
    }
}
