//! `HookTestStore` over `hook_test_sets` and `hook_test_openings`; it reads `publish_jobs` and
//! `metric_observations`.

use rightkit_content_plan::hook_test::{HookObs, HookTestStore, OpeningDecision};
use rightkit_content_plan::protocol::{HookTestOpening, HookTestSet, Scope};
use rightkit_db::rusqlite::{params, OptionalExtension};
use rightkit_social_publish::util::db_err;

use super::ContentPlanStore;
use crate::Fail;

impl HookTestStore for ContentPlanStore<'_> {
    fn load_set(&self, scope: &Scope, set_id: &str) -> Result<Option<HookTestSet>, Fail> {
        let head = self
            .conn()
            .query_row(
                "SELECT set_id, brief_ref, body, metric, window_name, state, winner_opening, revision, decided_at,
                        created_at, updated_at
                 FROM hook_test_sets WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND set_id = ?4",
                params![scope.venture, scope.channel, scope.account, set_id],
                |r| {
                    Ok(HookTestSet {
                        scope: scope.clone(),
                        set_id: r.get(0)?,
                        brief_ref: r.get(1)?,
                        body: r.get(2)?,
                        metric: r.get(3)?,
                        window: r.get(4)?,
                        state: r.get(5)?,
                        winner_opening: r.get(6)?,
                        revision: r.get(7)?,
                        decided_at: r.get(8)?,
                        created_at: r.get(9)?,
                        updated_at: r.get(10)?,
                        openings: Vec::new(),
                    })
                },
            )
            .optional()
            .map_err(db_err)?;
        let Some(mut set) = head else {
            return Ok(None);
        };
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT opening_index, text, job_id, bound_at, role, value, observed_at, pull_id, published_at
                 FROM hook_test_openings WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND set_id = ?4
                 ORDER BY opening_index ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, set_id],
                |r| {
                    Ok(HookTestOpening {
                        opening_index: r.get(0)?,
                        text: r.get(1)?,
                        job_id: r.get(2)?,
                        bound_at: r.get(3)?,
                        role: r.get(4)?,
                        value: r.get(5)?,
                        observed_at: r.get(6)?,
                        pull_id: r.get(7)?,
                        published_at: r.get(8)?,
                    })
                },
            )
            .map_err(db_err)?;
        for row in rows {
            set.openings.push(row.map_err(db_err)?);
        }
        Ok(Some(set))
    }

    fn job_row(&self, scope: &Scope, job_id: &str) -> Result<Option<(String, String)>, Fail> {
        self.conn()
            .query_row(
                "SELECT status, updated_at FROM publish_jobs
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND job_id = ?4",
                params![scope.venture, scope.channel, scope.account, job_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(db_err)
            .map(|row| row.map(|(status, at)| (self.host.job_state(&status).to_string(), at)))
    }

    fn observations(
        &self,
        scope: &Scope,
        job_id: &str,
        metric: &str,
        window: &str,
    ) -> Result<Vec<HookObs>, Fail> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT observed_at, state, value, pull_id FROM metric_observations
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND job_id = ?4 AND metric = ?5 AND window_name = ?6
                 ORDER BY observed_at ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    job_id,
                    metric,
                    window
                ],
                |r| {
                    Ok(HookObs {
                        observed_at: r.get(0)?,
                        state: r.get(1)?,
                        value: r.get(2)?,
                        pull_id: r.get(3)?,
                    })
                },
            )
            .map_err(db_err)?;
        rows.map(|row| row.map_err(db_err)).collect()
    }

    fn insert_set(&self, set: &HookTestSet) -> Result<(), Fail> {
        self.conn()
            .execute(
                "INSERT INTO hook_test_sets (venture, channel, account, set_id, brief_ref, body, opening_count, metric,
                     window_name, state, winner_opening, revision, decided_at, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'open', NULL, 1, NULL, ?10, ?10)",
                params![
                    set.scope.venture,
                    set.scope.channel,
                    set.scope.account,
                    set.set_id,
                    set.brief_ref,
                    set.body,
                    set.openings.len() as i64,
                    set.metric,
                    set.window,
                    set.created_at
                ],
            )
            .map_err(db_err)?;
        for opening in &set.openings {
            self.conn()
                .execute(
                    "INSERT INTO hook_test_openings (venture, channel, account, set_id, opening_index, text)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        set.scope.venture,
                        set.scope.channel,
                        set.scope.account,
                        set.set_id,
                        opening.opening_index,
                        opening.text
                    ],
                )
                .map_err(db_err)?;
        }
        Ok(())
    }

    fn job_bound(&self, scope: &Scope, job_id: &str) -> Result<bool, Fail> {
        let taken: i64 = self
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM hook_test_openings
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND job_id = ?4",
                params![scope.venture, scope.channel, scope.account, job_id],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        Ok(taken > 0)
    }

    fn bind_opening(
        &self,
        scope: &Scope,
        set_id: &str,
        opening_index: i64,
        job_id: &str,
        bound_at: &str,
    ) -> Result<bool, Fail> {
        let changed = self
            .conn()
            .execute(
                "UPDATE hook_test_openings SET job_id = ?5, bound_at = ?6
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND set_id = ?4
                   AND opening_index = ?7 AND job_id IS NULL",
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    set_id,
                    job_id,
                    bound_at,
                    opening_index
                ],
            )
            .map_err(db_err)?;
        Ok(changed == 1)
    }

    fn bump_set(
        &self,
        scope: &Scope,
        set_id: &str,
        new_revision: i64,
        updated_at: &str,
        expected_revision: i64,
    ) -> Result<bool, Fail> {
        let changed = self
            .conn()
            .execute(
                "UPDATE hook_test_sets SET revision = ?5, updated_at = ?6
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND set_id = ?4
                   AND state = 'open' AND revision = ?7",
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    set_id,
                    new_revision,
                    updated_at,
                    expected_revision
                ],
            )
            .map_err(db_err)?;
        Ok(changed == 1)
    }

    fn decide_opening(&self, d: &OpeningDecision<'_>) -> Result<bool, Fail> {
        let changed = self
            .conn()
            .execute(
                "UPDATE hook_test_openings SET role = ?5, value = ?6, observed_at = ?7, pull_id = ?8, published_at = ?9
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND set_id = ?4
                   AND opening_index = ?10 AND role IS NULL",
                params![
                    d.scope.venture,
                    d.scope.channel,
                    d.scope.account,
                    d.set_id,
                    d.role,
                    d.value,
                    d.observed_at,
                    d.pull_id,
                    d.published_at,
                    d.opening_index
                ],
            )
            .map_err(db_err)?;
        Ok(changed == 1)
    }

    fn decide_set(
        &self,
        scope: &Scope,
        set_id: &str,
        winner: i64,
        stamp: &str,
        new_revision: i64,
        expected_revision: i64,
    ) -> Result<bool, Fail> {
        let changed = self
            .conn()
            .execute(
                "UPDATE hook_test_sets SET state = 'decided', winner_opening = ?5, decided_at = ?6, updated_at = ?6,
                     revision = ?7
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND set_id = ?4
                   AND state = 'open' AND revision = ?8",
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    set_id,
                    winner,
                    stamp,
                    new_revision,
                    expected_revision
                ],
            )
            .map_err(db_err)?;
        Ok(changed == 1)
    }

    fn set_ids(&self, scope: &Scope, state: Option<&str>) -> Result<Vec<String>, Fail> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT set_id FROM hook_test_sets
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND (?4 IS NULL OR state = ?4)
                 ORDER BY created_at ASC, set_id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, state],
                |r| r.get::<_, String>(0),
            )
            .map_err(db_err)?;
        rows.map(|row| row.map_err(db_err)).collect()
    }
}
