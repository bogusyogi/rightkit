//! What an account erase deletes from the channel store, and what it keeps by name. The application's
//! `DeletionStore::erase_rows` (rightkit-social-publish) calls [`erase_rows`] inside its transaction.
//!
//! An erase is for one platform account of a scope (venture, channel, account). Rows with a platform go with
//! that platform. Rows that belong to the whole scope go only with the scope's last stored account
//! ([`LAST_ACCOUNT`]), so erasing one platform never takes what another platform's account still uses.
//!
//! Every table of the store is deleted from here, or named in [`ERASE_KEPT`], or carries no scope. A test
//! holds a new table to that.

use std::collections::BTreeMap;

use rightkit_db::rusqlite::{params, Connection};
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::db_err;

use crate::Fail;

/// Scoped tables an erase leaves alone, each with the reason.
pub const ERASE_KEPT: &[(&str, &str)] = &[
    ("channels", "the scope itself"),
    ("briefs", "brief content: open decision"),
    ("typed_briefs", "brief content: open decision"),
    ("outgoing_briefs", "brief content: open decision"),
    ("delivery_envelopes", "delivery content: open decision"),
    (
        "dispatch_attempts",
        "delivery record of an outgoing brief: open decision",
    ),
    ("proofs", "proof content: open decision"),
    ("proof_review_epochs", "proof review record: open decision"),
    ("proof_claim_reviews", "proof review record: open decision"),
    ("proof_expired", "proof record: open decision"),
    ("proof_conflicts", "proof record: open decision"),
    ("proof_retired_claims", "proof claim text: open decision"),
    (
        "channel_memory_revisions",
        "memory: rightkit-social-publish's deletion contract keeps it",
    ),
    (
        "allowance_currencies",
        "spend setting of a venture and channel, not of an account",
    ),
    (
        "variance_acks",
        "spend record of a venture and channel, not of an account",
    ),
];

/// True when the erased platform has a stored account in this scope and no other platform does. A scope with
/// no account on the erased platform keeps its whole-scope rows.
const LAST_ACCOUNT: &str = "EXISTS (SELECT 1 FROM accounts WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4) AND NOT EXISTS (SELECT 1 FROM accounts WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform <> ?4)";

/// The publish jobs of the account on one platform. Binds `?1` venture, `?2` channel, `?3` account, `?4` platform.
const JOBS_OF: &str = "(SELECT job_id FROM publish_jobs WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4)";
/// The calendar entries of the account on one platform, with the same bindings.
const ENTRIES_OF: &str = "(SELECT entry_id FROM calendar_entries WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4)";
/// The tracked links of the account on one platform, with the same bindings.
const LINKS_OF: &str = "(SELECT link_id FROM tracked_links WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4)";

/// Another stored account of the same scope, on any other platform, with the same bindings. A row that belongs to the
/// whole scope rather than to one platform (a caption signature with no platform) goes only with the scope's last account.
const OTHER_ACCOUNTS: &str = "(SELECT 1 FROM accounts WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform <> ?4)";
/// Another stored account of the same scope on a direct-message platform (`DM_PLATFORMS`: instagram, facebook), with the
/// same bindings. The opt-out list and the pacing row of the DM automation belong to the scope and serve both platforms.
const OTHER_DM_ACCOUNTS: &str = "(SELECT 1 FROM accounts WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform <> ?4 AND platform IN ('instagram', 'facebook'))";

/// The statements of one erase, in an order that satisfies the foreign keys, each with a label for the count.
/// Every statement binds `?1` venture, `?2` channel, `?3` account and `?4` platform (a statement must use all four).
fn erase_steps() -> Vec<(&'static str, String)> {
    let scope = "venture = ?1 AND channel = ?2 AND account = ?3";
    let mut steps = vec![
        (
            "metric_observations",
            format!("DELETE FROM metric_observations WHERE {scope} AND job_id IN {JOBS_OF}"),
        ),
        // A pull row has no platform column and its `outcomes_json` names the remote post ids of every platform it read.
        // It goes once no observation references it (the erased platform's are gone above; the foreign key) and no outcome
        // names a job of another platform, and only when it names a job of the erased platform or the scope keeps no other
        // account. This runs before `publish_jobs` is deleted, which the job lookups need.
        (
            "analytics_pulls",
            format!(
                "DELETE FROM analytics_pulls WHERE {scope} \
                 AND NOT EXISTS (SELECT 1 FROM metric_observations m WHERE m.pull_id = analytics_pulls.pull_id) \
                 AND NOT EXISTS (SELECT 1 FROM publish_jobs j WHERE j.venture = ?1 AND j.channel = ?2 AND j.account = ?3 \
                   AND j.platform <> ?4 AND instr(analytics_pulls.outcomes_json, '\"' || j.job_id || '\"') > 0) \
                 AND (NOT EXISTS {OTHER_ACCOUNTS} OR EXISTS (SELECT 1 FROM publish_jobs j WHERE j.venture = ?1 \
                   AND j.channel = ?2 AND j.account = ?3 AND j.platform = ?4 \
                   AND instr(analytics_pulls.outcomes_json, '\"' || j.job_id || '\"') > 0))"
            ),
        ),
        (
            "metric_import_values",
            format!("DELETE FROM metric_import_values WHERE {scope} AND (platform = ?4 OR job_id IN {JOBS_OF})"),
        ),
        (
            "metric_imports",
            format!(
                "DELETE FROM metric_imports WHERE {scope} AND platform = ?4 AND import_id NOT IN \
                 (SELECT import_id FROM metric_import_values WHERE {scope})"
            ),
        ),
        (
            "publish_job_lineage",
            format!("DELETE FROM publish_job_lineage WHERE {scope} AND job_id IN {JOBS_OF}"),
        ),
        (
            "optimise_proposals",
            format!("DELETE FROM optimise_proposals WHERE {scope} AND (platform = ?4 OR source_job_id IN {JOBS_OF})"),
        ),
        (
            "hook_test_openings_unbound",
            format!(
                "UPDATE hook_test_openings SET job_id = NULL, bound_at = NULL, role = NULL, value = NULL, \
                 observed_at = NULL, pull_id = NULL, published_at = NULL WHERE {scope} AND job_id IN {JOBS_OF}"
            ),
        ),
        (
            "publish_quota_sends",
            format!("DELETE FROM publish_quota_sends WHERE {scope} AND platform = ?4"),
        ),
        (
            "publish_quota",
            format!("DELETE FROM publish_quota WHERE {scope} AND platform = ?4"),
        ),
        // Erase these exact queue rows in the same account transaction, even for jobs with fields
        // that fail typed decoding. JobTable::delete in rightkit-job-queue 0.6.0 decodes first, also
        // deletes artifact and deleting-mark rows, and omits the metadata count needed here.
        // Keep this scoped erase until the owner offers matching semantics (bogusyogi/rightkit#1080).
        (
            "publish_job_events",
            format!("DELETE FROM job_events WHERE job_id IN {JOBS_OF}"),
        ),
        (
            "publish_job_submissions",
            format!("DELETE FROM rk_job_submissions WHERE job_id IN {JOBS_OF}"),
        ),
        (
            "publish_job_meta",
            format!("DELETE FROM rk_job_meta WHERE job_id IN {JOBS_OF}"),
        ),
        (
            "publish_jobs",
            format!("DELETE FROM publish_jobs WHERE {scope} AND platform = ?4"),
        ),
        (
            "link_visits",
            format!("DELETE FROM link_visits WHERE {scope} AND link_id IN {LINKS_OF}"),
        ),
        (
            "tracked_links",
            format!("DELETE FROM tracked_links WHERE {scope} AND platform = ?4"),
        ),
        (
            "tracked_links_detached",
            format!("UPDATE tracked_links SET calendar_entry_id = NULL WHERE {scope} AND calendar_entry_id IN {ENTRIES_OF}"),
        ),
        (
            "digest_slot_reservations",
            format!("DELETE FROM digest_slot_reservations WHERE {scope} AND entry_id IN {ENTRIES_OF}"),
        ),
        (
            "digest_applications",
            format!("DELETE FROM digest_applications WHERE {scope} AND entry_id IN {ENTRIES_OF}"),
        ),
        (
            "calendar_failure_resolutions",
            format!("DELETE FROM calendar_failure_resolutions WHERE {scope} AND entry_id IN {ENTRIES_OF}"),
        ),
        (
            "content_occurrences",
            format!("DELETE FROM content_occurrences WHERE {scope} AND platform = ?4"),
        ),
        (
            "brief_variants",
            format!("DELETE FROM brief_variants WHERE {scope} AND platform = ?4"),
        ),
        (
            "manual_drafts",
            format!("DELETE FROM manual_drafts WHERE {scope} AND platform = ?4"),
        ),
        (
            "calendar_entries",
            format!("DELETE FROM calendar_entries WHERE {scope} AND platform = ?4"),
        ),
        (
            "inbox_events",
            "DELETE FROM inbox_events WHERE scope_venture = ?1 AND scope_channel = ?2 AND scope_account = ?3 AND platform = ?4"
                .to_string(),
        ),
        (
            "dm_outcomes",
            format!("DELETE FROM dm_outcomes WHERE {scope} AND platform = ?4"),
        ),
        (
            "dm_drafts",
            format!("DELETE FROM dm_drafts WHERE {scope} AND platform = ?4"),
        ),
        (
            "dm_rules",
            format!("DELETE FROM dm_rules WHERE {scope} AND platform = ?4"),
        ),
        // The opt-out list (third-party recipient ids) and the pacing row have no platform column: they go when the
        // platform erased is a DM platform and the scope has no other DM-platform account left to keep honouring them.
        (
            "dm_opt_outs",
            format!("DELETE FROM dm_opt_outs WHERE {scope} AND ?4 IN ('instagram', 'facebook') AND NOT EXISTS {OTHER_DM_ACCOUNTS}"),
        ),
        (
            "dm_rate",
            format!("DELETE FROM dm_rate WHERE {scope} AND ?4 IN ('instagram', 'facebook') AND NOT EXISTS {OTHER_DM_ACCOUNTS}"),
        ),
        (
            "trigger_proposals",
            format!("DELETE FROM trigger_proposals WHERE {scope} AND platform = ?4"),
        ),
        (
            "trigger_rules",
            format!("DELETE FROM trigger_rules WHERE {scope} AND platform = ?4"),
        ),
        (
            "caption_signatures",
            format!("DELETE FROM caption_signatures WHERE {scope} AND (platform = ?4 OR (platform IS NULL AND NOT EXISTS {OTHER_ACCOUNTS}))"),
        ),
        // An account set names its platforms in `platforms_json`: a set that names the erased platform goes.
        (
            "account_sets",
            format!("DELETE FROM account_sets WHERE {scope} AND instr(platforms_json, '\"' || ?4 || '\"') > 0"),
        ),
    ];
    steps.extend(whole_scope_steps(scope));
    steps.push((
        "accounts",
        format!("DELETE FROM accounts WHERE {scope} AND platform = ?4"),
    ));
    steps
}

/// The rows that belong to the whole scope, children before parents. A parent that a row of another platform
/// still references stays, so the commit's foreign key check cannot fail the whole erase.
fn whole_scope_steps(scope: &str) -> Vec<(&'static str, String)> {
    let last = format!("{scope} AND {LAST_ACCOUNT}");
    let all = |table: &'static str| (table, format!("DELETE FROM {table} WHERE {last}"));
    let unused = |table: &'static str, key: &str, user: &str| {
        (
            table,
            format!(
                "DELETE FROM {table} WHERE {last} AND {key} NOT IN (SELECT {key} FROM {user} WHERE {scope})"
            ),
        )
    };
    vec![
        unused("campaigns", "campaign_id", "tracked_links"),
        unused(
            "content_primary_metrics",
            "content_id",
            "content_occurrences",
        ),
        unused("content_variants", "content_id", "content_occurrences"),
        unused("content_records", "content_id", "content_occurrences"),
        all("hook_test_openings"),
        all("hook_test_sets"),
        unused("research_digests", "digest_id", "digest_applications"),
        // A reserved slot whose calendar entry was never written.
        (
            "digest_slot_reservations_unwritten",
            format!(
                "DELETE FROM digest_slot_reservations WHERE {last} AND entry_id NOT IN \
                 (SELECT entry_id FROM calendar_entries WHERE {scope})"
            ),
        ),
        all("reddit_threads"),
        all("gate_records"),
        all("gate_policies"),
        all("trigger_rate"),
        all("review_device_accounts"),
        all("acquisition_playbooks"),
        all("acquisition_correlations"),
        all("acquisition_labels"),
        all("acquisition_transcripts"),
        all("acquisition_counters"),
        all("acquisition_items"),
        all("acquisition_stages"),
        // A media row is the only pointer to its downloaded file, which the retention prune removes. A row
        // whose file is still on disk stays, or the file could never be found again.
        (
            "acquisition_media",
            format!("DELETE FROM acquisition_media WHERE {last} AND deleted_at IS NOT NULL"),
        ),
        (
            "acquisition_catalogues",
            format!(
                "DELETE FROM acquisition_catalogues WHERE request_id IN \
                 (SELECT request_id FROM acquisition_requests WHERE {scope}) AND {LAST_ACCOUNT}"
            ),
        ),
        all("acquisition_requests"),
        (
            "acquisition_approvals",
            format!(
                "DELETE FROM acquisition_approvals WHERE {last} AND approval_id NOT IN \
                 (SELECT approval_id FROM acquisition_requests)"
            ),
        ),
    ]
}

/// Erases one account's rows on one platform and returns the row count per label. Run it inside one write
/// transaction: foreign key checks are deferred to its commit.
pub fn erase_rows(
    conn: &Connection,
    scope: &Scope,
    platform: &str,
) -> Result<BTreeMap<String, u64>, Fail> {
    conn.execute_batch("PRAGMA defer_foreign_keys = ON")
        .map_err(db_err)?;
    let mut counts = BTreeMap::new();
    for (label, sql) in erase_steps() {
        let n = conn
            .execute(
                &sql,
                params![scope.venture, scope.channel, scope.account, platform],
            )
            .map_err(db_err)?;
        counts.insert(label.to_string(), n as u64);
    }
    Ok(counts)
}

#[cfg(test)]
#[path = "erase_tests.rs"]
mod tests;
