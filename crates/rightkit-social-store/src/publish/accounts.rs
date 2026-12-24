//! The accounts table and the deletion requests.
use std::collections::BTreeMap;

use rightkit_db::rusqlite::{self, params, OptionalExtension, Row};
use rightkit_social_publish::accounts::{AccountFields, AccountStore, PendingJob};
use rightkit_social_publish::deletion::{DeletionStore, NewRequest, StoredRequest};
use rightkit_social_publish::protocol::{AccountReadiness, AccountRecord, Scope};
use rightkit_social_publish::util::db_err;

use super::{jobs, PublishStore};
use crate::Fail;

/// Column list shared by every account read. Index 14 is `paused` (an integer 0 or 1).
const ACCOUNT_COLUMNS: &str = "venture, channel, account, platform, handle, display_name, account_kind, login_route, \
    connection_state, token_expires_at, sandbox_mechanics, review_submission, audience_visible, quota_cooldown_until, \
    paused, paused_reason, paused_at, revision, updated_at";

const IMPORT_ACCOUNT: &str = "
INSERT INTO accounts (venture, channel, account, platform, handle, display_name, account_kind, login_route,
    connection_state, token_expires_at, sandbox_mechanics, review_submission, audience_visible,
    quota_cooldown_until, paused, paused_reason, paused_at, revision, updated_at)
VALUES (?1, ?2, ?3, ?4, ?5, '', 'unknown', NULL, 'not_connected', NULL, 'not_started', 'not_started',
    'not_started', NULL, 0, NULL, NULL, 1, ?6)
ON CONFLICT (venture, channel, account, platform) DO NOTHING";

const INSERT_ACCOUNT: &str = "
INSERT INTO accounts (venture, channel, account, platform, handle, display_name, account_kind, login_route,
    connection_state, token_expires_at, sandbox_mechanics, review_submission, audience_visible,
    quota_cooldown_until, paused, paused_reason, paused_at, revision, updated_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 0, NULL, NULL, 1, ?15)";

const UPDATE_ACCOUNT: &str = "
UPDATE accounts SET handle = ?5, display_name = ?6, account_kind = ?7, login_route = ?8,
    connection_state = ?9, token_expires_at = ?10, sandbox_mechanics = ?11, review_submission = ?12,
    audience_visible = ?13, quota_cooldown_until = ?14, revision = ?15, updated_at = ?16
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4 AND revision = ?17";

const PAUSE_ACCOUNT: &str = "
UPDATE accounts SET paused = 1, paused_reason = ?5, paused_at = ?6, revision = ?7, updated_at = ?6
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4 AND revision = ?8";

const RESUME_ACCOUNT: &str = "
UPDATE accounts SET paused = 0, paused_reason = NULL, paused_at = NULL, revision = ?5, updated_at = ?6
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4 AND revision = ?7";

const DISCONNECT_ACCOUNT: &str = "
UPDATE accounts SET connection_state = 'not_connected', token_expires_at = NULL, revision = ?5, updated_at = ?6
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4 AND revision = ?7";

/// The jobs a disconnect looks at: not yet finished and not waiting on a person.
const PENDING_JOBS: &str = "
SELECT job_id, status, inflight, remote_json FROM publish_jobs
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4 AND status IN ('queued', 'running', 'waiting')
ORDER BY created_at, job_id";

fn read_account(r: &Row<'_>) -> rusqlite::Result<AccountRecord> {
    Ok(AccountRecord {
        scope: Scope {
            venture: r.get(0)?,
            channel: r.get(1)?,
            account: r.get(2)?,
        },
        platform: r.get(3)?,
        handle: r.get(4)?,
        display_name: r.get(5)?,
        account_kind: r.get(6)?,
        login_route: r.get(7)?,
        connection_state: r.get(8)?,
        token_expires_at: r.get(9)?,
        sandbox_mechanics: r.get(10)?,
        review_submission: r.get(11)?,
        audience_visible: r.get(12)?,
        quota_cooldown_until: r.get(13)?,
        paused: r.get::<_, i64>(14)? != 0,
        paused_reason: r.get(15)?,
        paused_at: r.get(16)?,
        revision: r.get(17)?,
        updated_at: r.get(18)?,
        readiness: AccountReadiness {
            can_publish: false,
            blockers: Vec::new(),
        },
    })
}

impl AccountStore for PublishStore {
    fn load_account(&self, scope: &Scope, platform: &str) -> Result<Option<AccountRecord>, Fail> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {ACCOUNT_COLUMNS} FROM accounts WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4"
                ),
                params![scope.venture, scope.channel, scope.account, platform],
                read_account,
            )
            .optional()
            .map_err(db_err)
    }

    fn list_accounts(
        &self,
        venture: Option<&str>,
        channel: Option<&str>,
        account: Option<&str>,
    ) -> Result<Vec<AccountRecord>, Fail> {
        let sql = format!(
            "SELECT {ACCOUNT_COLUMNS} FROM accounts
             WHERE (?1 IS NULL OR venture = ?1) AND (?2 IS NULL OR channel = ?2) AND (?3 IS NULL OR account = ?3)
             ORDER BY venture, platform, handle, channel, account"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params![venture, channel, account], read_account)
            .map_err(db_err)?;
        rows.collect::<Result<Vec<AccountRecord>, _>>()
            .map_err(db_err)
    }

    fn import_account(
        &self,
        scope: &Scope,
        platform: &str,
        handle: &str,
        stamp: &str,
    ) -> Result<u64, Fail> {
        let n = self
            .conn
            .execute(
                IMPORT_ACCOUNT,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    platform,
                    handle,
                    stamp
                ],
            )
            .map_err(db_err)?;
        Ok(n as u64)
    }

    fn insert_account(
        &self,
        scope: &Scope,
        platform: &str,
        f: &AccountFields,
        stamp: &str,
    ) -> Result<(), Fail> {
        self.conn
            .execute(
                INSERT_ACCOUNT,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    platform,
                    f.handle,
                    f.display_name,
                    f.account_kind,
                    f.login_route,
                    f.connection_state,
                    f.token_expires_at,
                    f.sandbox_mechanics,
                    f.review_submission,
                    f.audience_visible,
                    f.quota_cooldown_until,
                    stamp
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn update_account(
        &self,
        scope: &Scope,
        platform: &str,
        f: &AccountFields,
        revision: i64,
        stamp: &str,
        expected: i64,
    ) -> Result<u64, Fail> {
        let n = self
            .conn
            .execute(
                UPDATE_ACCOUNT,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    platform,
                    f.handle,
                    f.display_name,
                    f.account_kind,
                    f.login_route,
                    f.connection_state,
                    f.token_expires_at,
                    f.sandbox_mechanics,
                    f.review_submission,
                    f.audience_visible,
                    f.quota_cooldown_until,
                    revision,
                    stamp,
                    expected
                ],
            )
            .map_err(db_err)?;
        Ok(n as u64)
    }

    fn pause_account(
        &self,
        scope: &Scope,
        platform: &str,
        reason: &str,
        stamp: &str,
        revision: i64,
        expected: i64,
    ) -> Result<u64, Fail> {
        let n = self
            .conn
            .execute(
                PAUSE_ACCOUNT,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    platform,
                    reason,
                    stamp,
                    revision,
                    expected
                ],
            )
            .map_err(db_err)?;
        Ok(n as u64)
    }

    fn resume_account(
        &self,
        scope: &Scope,
        platform: &str,
        revision: i64,
        stamp: &str,
        expected: i64,
    ) -> Result<u64, Fail> {
        let n = self
            .conn
            .execute(
                RESUME_ACCOUNT,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    platform,
                    revision,
                    stamp,
                    expected
                ],
            )
            .map_err(db_err)?;
        Ok(n as u64)
    }

    fn disconnect_account(
        &self,
        scope: &Scope,
        platform: &str,
        revision: i64,
        stamp: &str,
        expected: i64,
    ) -> Result<u64, Fail> {
        let n = self
            .conn
            .execute(
                DISCONNECT_ACCOUNT,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    platform,
                    revision,
                    stamp,
                    expected
                ],
            )
            .map_err(db_err)?;
        Ok(n as u64)
    }

    fn pending_jobs(&self, scope: &Scope, platform: &str) -> Result<Vec<PendingJob>, Fail> {
        let mut stmt = self.conn.prepare(PENDING_JOBS).map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, platform],
                |r| {
                    Ok(PendingJob {
                        job_id: r.get(0)?,
                        state: r.get(1)?,
                        inflight: r.get(2)?,
                        remote_json: r.get(3)?,
                    })
                },
            )
            .map_err(db_err)?;
        rows.collect::<Result<Vec<PendingJob>, _>>().map_err(db_err)
    }

    fn cancel_job(&self, job_id: &str, code: &str, message: &str, stamp: &str) -> Result<(), Fail> {
        jobs::cancel_job(&self.conn, job_id, code, message, stamp)
    }
}

impl DeletionStore for PublishStore {
    fn load_request(&self, request_id: &str) -> Result<Option<StoredRequest>, Fail> {
        self.conn
            .query_row(
                "SELECT source, requester_ref, state, targets_json, confirmation_code, requested_at, completed_at
                 FROM deletion_requests WHERE request_id = ?1",
                params![request_id],
                |r| {
                    Ok(StoredRequest {
                        source: r.get(0)?,
                        requester_ref: r.get(1)?,
                        state: r.get(2)?,
                        targets_json: r.get(3)?,
                        confirmation_code: r.get(4)?,
                        requested_at: r.get(5)?,
                        completed_at: r.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(db_err)
    }

    fn request_id_by_code(&self, code: &str) -> Result<Option<String>, Fail> {
        self.conn
            .query_row(
                "SELECT request_id FROM deletion_requests WHERE confirmation_code = ?1",
                params![code],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)
    }

    fn insert_request(&self, request: &NewRequest<'_>) -> Result<(), Fail> {
        self.conn
            .execute(
                "INSERT INTO deletion_requests (request_id, source, requester_ref, state, targets_json, confirmation_code,
                    requested_at, completed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![
                    request.request_id,
                    request.source,
                    request.requester_ref,
                    request.state,
                    request.targets_json,
                    request.confirmation_code,
                    request.stamp
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn accounts_by_handle(
        &self,
        handle: &str,
        platforms: &[&str],
    ) -> Result<Vec<(Scope, String)>, Fail> {
        let list = platforms
            .iter()
            .map(|p| format!("'{p}'"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT venture, channel, account, platform FROM accounts WHERE handle = ?1 AND platform IN ({list})
             ORDER BY venture, channel, account, platform"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params![handle], |r| {
                Ok((
                    Scope {
                        venture: r.get(0)?,
                        channel: r.get(1)?,
                        account: r.get(2)?,
                    },
                    r.get::<_, String>(3)?,
                ))
            })
            .map_err(db_err)?;
        rows.collect::<Result<Vec<(Scope, String)>, _>>()
            .map_err(db_err)
    }

    fn erase_rows(&self, scope: &Scope, platform: &str) -> Result<BTreeMap<String, u64>, Fail> {
        self.conn
            .execute_batch("PRAGMA defer_foreign_keys = ON")
            .map_err(db_err)?;
        (self.host.erase_rows)(&self.conn, scope, platform)
    }
}
