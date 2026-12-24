//! The port this crate needs from its host: the content tables and the publish job and metric
//! observations the experiment reads. The host implements [`ContentStore`] over its database; the
//! rules here never touch SQL.
//!
//! Transactions: the host implements [`WriteTxn`] (one write transaction per [`in_txn`] body, commit on
//! `Ok`, roll back on `Err`). Every method below runs inside the open transaction when there is one.
//!
//! Contract for the host:
//! - Reads return stored values only. `expired` is never stored; the rules derive it from the clock.
//! - Records come back with their media parsed. A stored media text that is not valid JSON is an
//!   `internal` error naming the content id, as the host's own message.
//! - `variants_of` returns caption variants first, each kind in creation order (created_at, then
//!   variant_id). `occurrences_of` and `occurrences_for_entry` return ordered by scheduled instant, then
//!   occurrence id. `records_of` is ordered by content id.
//! - Instants are the fixed-width UTC text `YYYY-MM-DDTHH:MM:SSZ`; text order is time order.
//! - Every write is scoped by the full [`Scope`]. A write that matches no row returns `false` where a
//!   return value is given, and the rules turn it into `revision_conflict`.
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::WriteTxn;

use crate::protocol::{ContentOccurrence, ContentRecord, ContentVariant};
use crate::Fail;

/// One stored lifetime observation of a metric for a publish job. `state` is `value` when the platform
/// reported a number, and `value` then holds its decimal text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    pub state: String,
    pub value: Option<String>,
    pub observed_at: String,
}

/// What the content rules need from the host's database.
pub trait ContentStore: WriteTxn {
    /// The stored record with its media parsed and its stored state (`active` or `withdrawn`). `None`
    /// when no record has this id in the scope.
    fn record(&self, scope: &Scope, content_id: &str) -> Result<Option<ContentRecord>, Fail>;

    /// Whether a record with this id exists in the scope. Does not parse the media.
    fn record_exists(&self, scope: &Scope, content_id: &str) -> Result<bool, Fail>;

    /// Every record of the scope, stored state, ordered by content id.
    fn records_of(&self, scope: &Scope) -> Result<Vec<ContentRecord>, Fail>;

    /// Inserts a new record. The host stores `state` as given (`active`), `revision` as given (1), and
    /// `created_at` and `updated_at` as given.
    fn insert_record(&self, record: &ContentRecord) -> Result<(), Fail>;

    /// Rewrites the editable fields (title, media, base caption, evergreen, cooldown, expiry) and sets
    /// `revision` and `updated_at` from `record`. Leaves the state and withdrawal reason unchanged. Only
    /// when the stored revision equals `expected_revision` and the record is active. `true` when one row
    /// matched.
    fn put_record(&self, record: &ContentRecord, expected_revision: i64) -> Result<bool, Fail>;

    /// Sets the state, withdrawal reason, `revision` and `updated_at` from `record`, under the same
    /// condition as [`ContentStore::put_record`].
    fn withdraw_record(&self, record: &ContentRecord, expected_revision: i64)
        -> Result<bool, Fail>;

    /// Sets only `revision` and `updated_at` from `record`, under the same condition as
    /// [`ContentStore::put_record`].
    fn bump_record(&self, record: &ContentRecord, expected_revision: i64) -> Result<bool, Fail>;

    /// Cancels every planned occurrence of the record, setting `updated_at` to `stamp`.
    fn cancel_planned_for_record(
        &self,
        scope: &Scope,
        content_id: &str,
        stamp: &str,
    ) -> Result<(), Fail>;

    /// One stored variant by id in the scope.
    fn variant(&self, scope: &Scope, variant_id: &str) -> Result<Option<ContentVariant>, Fail>;

    /// Variants of one record, caption kind first, each kind in creation order.
    fn variants_of(&self, scope: &Scope, content_id: &str) -> Result<Vec<ContentVariant>, Fail>;

    /// Inserts one variant. Variants never change once written.
    fn insert_variant(&self, variant: &ContentVariant) -> Result<(), Fail>;

    /// One occurrence by id in the scope, any state.
    fn occurrence(
        &self,
        scope: &Scope,
        occurrence_id: &str,
    ) -> Result<Option<ContentOccurrence>, Fail>;

    /// Every occurrence of one record, all states.
    fn occurrences_of(
        &self,
        scope: &Scope,
        content_id: &str,
    ) -> Result<Vec<ContentOccurrence>, Fail>;

    /// Every occurrence in the scope that names this calendar entry, all states.
    fn occurrences_for_entry(
        &self,
        scope: &Scope,
        calendar_entry_id: &str,
    ) -> Result<Vec<ContentOccurrence>, Fail>;

    /// Inserts one planned occurrence, as given (state `planned`, no published instant).
    fn insert_occurrence(&self, occurrence: &ContentOccurrence) -> Result<(), Fail>;

    /// Moves a planned occurrence to `cancelled` and sets `updated_at` to `stamp`. `true` when one row
    /// matched (the occurrence was planned).
    fn cancel_occurrence(
        &self,
        scope: &Scope,
        occurrence_id: &str,
        stamp: &str,
    ) -> Result<bool, Fail>;

    /// Moves a planned occurrence to `published` with `published_at`, and sets `updated_at` to `stamp`.
    /// `true` when one row matched.
    fn mark_occurrence_published(
        &self,
        scope: &Scope,
        occurrence_id: &str,
        published_at: &str,
        stamp: &str,
    ) -> Result<bool, Fail>;

    /// The primary metric declared for a record and its declaration instant, if any.
    fn declared_metric(
        &self,
        scope: &Scope,
        content_id: &str,
    ) -> Result<Option<(String, String)>, Fail>;

    /// Stores the one primary metric of a record (lifetime window), declared at `stamp`.
    fn insert_declared_metric(
        &self,
        scope: &Scope,
        content_id: &str,
        metric: &str,
        stamp: &str,
    ) -> Result<(), Fail>;

    /// The latest complete publish job of a calendar entry as `(job_id, updated_at)`, the instant it was
    /// published. `None` when the entry has no complete job.
    fn latest_complete_job(
        &self,
        scope: &Scope,
        calendar_entry_id: &str,
    ) -> Result<Option<(String, String)>, Fail>;

    /// Every stored lifetime observation of `metric` for one publish job.
    fn lifetime_observations(
        &self,
        scope: &Scope,
        job_id: &str,
        metric: &str,
    ) -> Result<Vec<Observation>, Fail>;
}
