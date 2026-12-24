//! Pacing rows, the send ledger and what the phase machine reads besides the job.
use rightkit_db::rusqlite::{params, OptionalExtension};
use rightkit_social_publish::accounts::{AccountFields, AccountStore};
use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::machine::{EntryGate, MachineStore};
use rightkit_social_publish::protocol::{PublishJob, Scope};
use rightkit_social_publish::quota::{AccountKey, PublishQuotaStore, QueuedJob, QuotaRow};
use rightkit_social_publish::util::db_err;
use serde_json::Value;

use super::PublishStore;
use crate::Fail;

const ROW_COLUMNS: &str =
    "opted_in, min_gap_secs, max_per_day, paused_until_secs, last_create_secs, \
    count_day, day_count, rate_limited_secs, rate_limited_until_secs, updated_at";

fn key_params(key: &AccountKey) -> (&str, &str, &str, &str, &str) {
    (
        &key.venture,
        &key.channel,
        &key.account,
        &key.platform,
        &key.remote_account,
    )
}

impl PublishQuotaStore for PublishStore {
    fn load_row(&self, key: &AccountKey) -> Result<Option<QuotaRow>, Fail> {
        let (v, c, a, p, ra) = key_params(key);
        self.conn
            .query_row(
                &format!(
                    "SELECT {ROW_COLUMNS} FROM publish_quota
                     WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4 AND remote_account = ?5"
                ),
                params![v, c, a, p, ra],
                |r| {
                    Ok(QuotaRow {
                        opted_in: r.get::<_, i64>(0)? != 0,
                        min_gap_secs: r.get(1)?,
                        max_per_day: r.get(2)?,
                        paused_until: r.get(3)?,
                        last_create: r.get(4)?,
                        count_day: r.get(5)?,
                        day_count: r.get(6)?,
                        rate_limited_at: r.get(7)?,
                        rate_limited_until: r.get(8)?,
                        updated_at: r.get(9)?,
                    })
                },
            )
            .optional()
            .map_err(db_err)
    }

    fn store_row(&self, key: &AccountKey, row: &QuotaRow) -> Result<(), Fail> {
        let (v, c, a, p, ra) = key_params(key);
        self.conn
            .execute(
                "INSERT OR REPLACE INTO publish_quota
                    (venture, channel, account, platform, remote_account, opted_in, min_gap_secs, max_per_day,
                     paused_until_secs, last_create_secs, count_day, day_count, rate_limited_secs,
                     rate_limited_until_secs, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    v,
                    c,
                    a,
                    p,
                    ra,
                    i64::from(row.opted_in),
                    row.min_gap_secs,
                    row.max_per_day,
                    row.paused_until,
                    row.last_create,
                    row.count_day,
                    row.day_count,
                    row.rate_limited_at,
                    row.rate_limited_until,
                    row.updated_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn round_counted(&self, job_id: &str, round: i64) -> Result<bool, Fail> {
        let n: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM publish_quota_sends WHERE job_id = ?1 AND attempt_round = ?2",
                params![job_id, round],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        Ok(n > 0)
    }

    fn unknown_on_account(&self, key: &AccountKey, except_job: &str) -> Result<bool, Fail> {
        let (v, c, a, p, ra) = key_params(key);
        let n: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM publish_jobs
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4 AND remote_account = ?5
                   AND job_id <> ?6 AND (state = 'outcome_unknown' OR inflight IS NOT NULL)",
                params![v, c, a, p, ra, except_job],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        Ok(n > 0)
    }

    fn insert_send(
        &self,
        job_id: &str,
        round: i64,
        key: &AccountKey,
        utc_day: i64,
        sent_secs: i64,
    ) -> Result<bool, Fail> {
        let (v, c, a, p, ra) = key_params(key);
        let n = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO publish_quota_sends
                    (job_id, attempt_round, venture, channel, account, platform, remote_account, utc_day, sent_secs)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![job_id, round, v, c, a, p, ra, utc_day, sent_secs],
            )
            .map_err(db_err)?;
        Ok(n == 1)
    }

    fn send_day(&self, job_id: &str, round: i64) -> Result<Option<i64>, Fail> {
        self.conn
            .query_row(
                "SELECT utc_day FROM publish_quota_sends WHERE job_id = ?1 AND attempt_round = ?2",
                params![job_id, round],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)
    }

    fn delete_send(&self, job_id: &str, round: i64) -> Result<(), Fail> {
        self.conn
            .execute(
                "DELETE FROM publish_quota_sends WHERE job_id = ?1 AND attempt_round = ?2",
                params![job_id, round],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn newest_send(&self, key: &AccountKey) -> Result<Option<i64>, Fail> {
        let (v, c, a, p, ra) = key_params(key);
        self.conn
            .query_row(
                "SELECT MAX(sent_secs) FROM publish_quota_sends
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4 AND remote_account = ?5",
                params![v, c, a, p, ra],
                |r| r.get::<_, Option<i64>>(0),
            )
            .map_err(db_err)
    }

    fn rate_limited_until(&self, key: &AccountKey) -> Result<Option<i64>, Fail> {
        let (v, c, a, p, ra) = key_params(key);
        Ok(self
            .conn
            .query_row(
                "SELECT rate_limited_until_secs FROM publish_quota
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4 AND remote_account = ?5",
                params![v, c, a, p, ra],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()
            .map_err(db_err)?
            .flatten())
    }

    fn merge_rate_limited_until(&self, key: &AccountKey, secs: i64) -> Result<(), Fail> {
        let (v, c, a, p, ra) = key_params(key);
        self.conn
            .execute(
                "UPDATE publish_quota
                 SET rate_limited_until_secs = MAX(COALESCE(rate_limited_until_secs, ?6), ?6)
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4 AND remote_account = ?5",
                params![v, c, a, p, ra, secs],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn queued_jobs(&self, venture: &str, channel: &str) -> Result<Vec<QueuedJob>, Fail> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT job_id, account, platform, remote_account, entry_id, phase, state, next_attempt_at,
                        created_at, reconciles, inflight,
                        (SELECT e.timezone FROM calendar_entries e WHERE e.venture = publish_jobs.venture
                           AND e.channel = publish_jobs.channel AND e.account = publish_jobs.account
                           AND e.entry_id = publish_jobs.entry_id),
                        (SELECT e.local_time FROM calendar_entries e WHERE e.venture = publish_jobs.venture
                           AND e.channel = publish_jobs.channel AND e.account = publish_jobs.account
                           AND e.entry_id = publish_jobs.entry_id),
                        (SELECT e.scheduled_at FROM calendar_entries e WHERE e.venture = publish_jobs.venture
                           AND e.channel = publish_jobs.channel AND e.account = publish_jobs.account
                           AND e.entry_id = publish_jobs.entry_id)
                 FROM publish_jobs
                 WHERE venture = ?1 AND channel = ?2
                   AND state IN ('queued', 'running', 'waiting', 'outcome_unknown')
                 ORDER BY created_at, job_id",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![venture, channel], |r| {
                Ok(QueuedJob {
                    job_id: r.get(0)?,
                    account: r.get(1)?,
                    platform: r.get(2)?,
                    remote_account: r.get(3)?,
                    entry_id: r.get(4)?,
                    phase: r.get(5)?,
                    state: r.get(6)?,
                    next_attempt_at: r.get(7)?,
                    created_at: r.get(8)?,
                    reconciles: r.get(9)?,
                    inflight: r.get(10)?,
                    timezone: r.get(11)?,
                    local_time: r.get(12)?,
                    stored_at: r.get(13)?,
                })
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<QueuedJob>, _>>().map_err(db_err)
    }

    fn account_get(&self, input: Value) -> Result<Value, Fail> {
        rightkit_social_publish::accounts::account_get(self, input)
    }
}

impl MachineStore for PublishStore {
    fn entry_gate(&self, job: &PublishJob) -> Result<Option<EntryGate>, Fail> {
        self.conn
            .query_row(
                "SELECT revision, approval_state, approved_entry_revision FROM calendar_entries
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND entry_id = ?4",
                params![
                    job.scope.venture,
                    job.scope.channel,
                    job.scope.account,
                    job.entry_id
                ],
                |r| {
                    Ok(EntryGate {
                        revision: r.get(0)?,
                        approval_state: r.get(1)?,
                        approved_entry_revision: r.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(db_err)
    }

    fn account_paused(&self, scope: &Scope, platform: &str) -> Result<Option<bool>, Fail> {
        let paused: Option<i64> = self
            .conn
            .query_row(
                "SELECT paused FROM accounts WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4",
                params![scope.venture, scope.channel, scope.account, platform],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        Ok(paused.map(|p| p == 1))
    }

    fn remote_json_on_account(
        &self,
        platform: &str,
        remote_account: &str,
        except_job: &str,
    ) -> Result<Vec<String>, Fail> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT remote_json FROM publish_jobs WHERE platform = ?1 AND remote_account = ?2 AND job_id <> ?3",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![platform, remote_account, except_job], |r| {
                r.get::<_, String>(0)
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<String>, _>>().map_err(db_err)
    }

    /// `connected` or `unknown` becomes `reauth_required`, through the account's compare-and-swap write. A
    /// disconnected account stays `not_connected`: it cannot publish, and a person chose that.
    fn set_reauth_required(&self, scope: &Scope, platform: &str) -> Result<(), Fail> {
        let Some(account) = self.load_account(scope, platform)? else {
            return Ok(());
        };
        if matches!(
            account.connection_state.as_str(),
            "reauth_required" | "not_connected"
        ) {
            return Ok(());
        }
        // The trait passes no instant, so the account's `updated_at` is the wall clock.
        let stamp = time::format_instant(time::now_secs(None)?);
        let fields = AccountFields {
            handle: account.handle,
            display_name: account.display_name,
            account_kind: account.account_kind,
            login_route: account.login_route,
            connection_state: "reauth_required".to_string(),
            token_expires_at: account.token_expires_at,
            sandbox_mechanics: account.sandbox_mechanics,
            review_submission: account.review_submission,
            audience_visible: account.audience_visible,
            quota_cooldown_until: account.quota_cooldown_until,
        };
        let changed = self.update_account(
            scope,
            platform,
            &fields,
            account.revision + 1,
            &stamp,
            account.revision,
        )?;
        if changed == 0 {
            return Err((
                "revision_conflict",
                format!("the {platform} account changed while it was marked for reconnect"),
            ));
        }
        Ok(())
    }
}
