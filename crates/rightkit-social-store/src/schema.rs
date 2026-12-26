//! The one numbered migration list of the channel store. Stores on disk are at these version numbers, so the
//! numbers, the SQL and the order are fixed: a change is a new step after the last one, never an edit.

use rightkit_db::rusqlite::{self, Connection};
use rightkit_db::Migration;

mod v01_v22;
mod v23_v44;

/// The schema version this build expects (`PRAGMA user_version`).
pub const SCHEMA_VERSION: i64 = 44;

/// The one Rust step of the list, v5: it creates the publish job table. That table's layout belongs to the
/// publish store (a `rightkit-job-queue` `JobTable`), so the app supplies it. It must create `publish_jobs` with
/// the same columns as before; later steps reference `publish_jobs (job_id)` and alter the table.
pub type JobTableStep = fn(&Connection) -> rusqlite::Result<()>;

/// Every step, in order.
pub(crate) fn migrations(publish_jobs: JobTableStep) -> Vec<Migration> {
    vec![
        Migration::sql(1, "channels-and-proofs", v01_v22::V1),
        Migration::sql(2, "briefs-and-calendar", v01_v22::V2),
        Migration::sql(3, "accounts", v01_v22::V3),
        Migration::sql(4, "manual-drafts", v01_v22::V4),
        Migration::code(5, "publish-jobs", publish_jobs),
        Migration::sql(6, "analytics", v01_v22::V6),
        Migration::sql(7, "tracked-links", v01_v22::V7),
        Migration::sql(8, "content-records", v01_v22::V8),
        Migration::sql(9, "spend-ledger", v01_v22::V9),
        Migration::sql(10, "optimise", v01_v22::V10),
        Migration::sql(11, "typed-briefs-and-variants", v01_v22::V11),
        Migration::sql(12, "reddit-reader", v01_v22::V12),
        Migration::sql(13, "optimise-calendar-entry", v01_v22::V13),
        Migration::sql(14, "metric-import", v01_v22::V14),
        Migration::sql(15, "hook-test", v01_v22::V15),
        Migration::sql(16, "research-digest", v01_v22::V16),
        Migration::sql(17, "proof-record-store", v01_v22::V17),
        Migration::sql(18, "contracts-io", v01_v22::V18),
        Migration::sql(19, "text-gate", v01_v22::V19),
        Migration::sql(20, "dispatch-attempts", v01_v22::V20),
        Migration::sql(21, "channel-memory-document", v01_v22::V21),
        Migration::sql(22, "dispatch-engine-identity", v01_v22::V22),
        Migration::sql(23, "delivery-envelope-per-deliverable", v23_v44::V23),
        Migration::sql(24, "publish-state-alias", v23_v44::V24),
        Migration::sql(25, "dispatch-awaiting-approval", v23_v44::V25),
        Migration::sql(26, "publish-quota", v23_v44::V26),
        Migration::sql(27, "inbox", v23_v44::V27),
        Migration::sql(28, "analytics-window-24h", v23_v44::V28),
        Migration::sql(29, "analytics-lineage", v23_v44::V29),
        Migration::sql(30, "content-primary-metric", v23_v44::V30),
        Migration::sql(31, "spend-app-tables", v23_v44::V31),
        Migration::sql(32, "calendar-first-comment-settings", v23_v44::V32),
        Migration::sql(33, "deletion-requests", v23_v44::V33),
        Migration::sql(34, "digest-slot-reservations", v23_v44::V34),
        Migration::sql(35, "proof-semantics", v23_v44::V35),
        Migration::sql(36, "dm-automation", v23_v44::V36),
        Migration::sql(37, "spend-cost-model", v23_v44::V37),
        Migration::sql(38, "acquisition-chain", v23_v44::V38),
        Migration::sql(39, "review-devices", v23_v44::V39),
        Migration::sql(40, "calendar-failure-resolutions", v23_v44::V40),
        Migration::sql(41, "acquisition-stages", v23_v44::V41),
        Migration::sql(42, "channel-memory-author-widen", v23_v44::V42),
        Migration::sql(43, "caption-signatures-account-sets", v23_v44::V43),
        Migration::sql(44, "engagement-triggers", v23_v44::V44),
    ]
}
