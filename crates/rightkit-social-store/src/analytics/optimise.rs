//! Calendar change proposals: `OptimiseStore` over `optimise_proposals` (schema v10 and v13), the published
//! jobs and the stored observations. The calendar commands an accepted remake calls are the host's
//! ([`CalendarHost`]).

use rightkit_db::rusqlite::{self, params, OptionalExtension, Row};
use rightkit_social_analytics::optimise::{self, Decision, NewProposal, Obs, OptimiseStore};
use rightkit_social_analytics::protocol::{OptimiseProposal, Scope};
use rightkit_social_publish::util::db_err;
use serde_json::Value;

use super::{AnalyticsSql, CalendarHost};
use crate::Fail;

const PROPOSAL_COLUMNS: &str = "venture, channel, account, proposal_id, kind, source_job_id, platform, metric, \
    window_name, observed_at, value, threshold, sample_size, decile_size, due_at, lineage_jobs_json, \
    lineage_pulls_json, state, revision, decision_note, decided_at, created_at, updated_at, calendar_entry_id";

const INSERT_PROPOSAL: &str = "
INSERT INTO optimise_proposals (venture, channel, account, proposal_id, kind, source_job_id, platform, metric,
    window_name, observed_at, value, threshold, sample_size, decile_size, due_at, lineage_jobs_json,
    lineage_pulls_json, state, revision, decision_note, decided_at, created_at, updated_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, 'proposed', 1, NULL, NULL, ?18, ?18)";

/// The decision row. The revision and `proposed` state are both compare-and-swap guards, so a racing decision
/// changes no row. `?10` is the calendar entry an accepted remake created (NULL for a dismissal).
const UPDATE_DECISION: &str = "
UPDATE optimise_proposals SET state = ?5, revision = ?6, decision_note = ?7, decided_at = ?8, updated_at = ?8,
    calendar_entry_id = ?10
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND proposal_id = ?4 AND revision = ?9 AND state = 'proposed'";

/// A proposal row without its lineage, which is JSON text, and the two lineage texts.
fn read_proposal_row(r: &Row<'_>) -> rusqlite::Result<(OptimiseProposal, String, String)> {
    let proposal = OptimiseProposal {
        scope: Scope {
            venture: r.get(0)?,
            channel: r.get(1)?,
            account: r.get(2)?,
        },
        proposal_id: r.get(3)?,
        kind: r.get(4)?,
        source_job_id: r.get(5)?,
        platform: r.get(6)?,
        metric: r.get(7)?,
        window: r.get(8)?,
        observed_at: r.get(9)?,
        value: r.get(10)?,
        threshold: r.get(11)?,
        sample_size: r.get(12)?,
        decile_size: r.get(13)?,
        due_at: r.get(14)?,
        lineage_job_ids: Vec::new(),
        lineage_pull_ids: Vec::new(),
        state: r.get(17)?,
        revision: r.get(18)?,
        decision_note: r.get(19)?,
        decided_at: r.get(20)?,
        calendar_entry_id: r.get(23)?,
        created_at: r.get(21)?,
        updated_at: r.get(22)?,
    };
    Ok((proposal, r.get(15)?, r.get(16)?))
}

fn hydrate(
    (mut proposal, jobs, pulls): (OptimiseProposal, String, String),
) -> Result<OptimiseProposal, Fail> {
    proposal.lineage_job_ids = serde_json::from_str(&jobs).map_err(db_err)?;
    proposal.lineage_pull_ids = serde_json::from_str(&pulls).map_err(db_err)?;
    Ok(proposal)
}

impl<H: CalendarHost + ?Sized> OptimiseStore for AnalyticsSql<'_, H> {
    fn published_jobs(&self, scope: &Scope) -> Result<Vec<optimise::PublishedJob>, Fail> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT job_id, platform, remote_json, updated_at FROM publish_jobs
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND status = 'complete'
                 ORDER BY job_id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![scope.venture, scope.channel, scope.account], |r| {
                Ok(optimise::PublishedJob {
                    job_id: r.get(0)?,
                    platform: r.get(1)?,
                    remote_json: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            })
            .map_err(db_err)?;
        rows.map(|row| row.map_err(db_err)).collect()
    }

    fn observations(&self, scope: &Scope, metric: &str, window: &str) -> Result<Vec<Obs>, Fail> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT job_id, observed_at, state, value, pull_id FROM metric_observations
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND metric = ?4 AND window_name = ?5
                 ORDER BY job_id ASC, observed_at ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, metric, window],
                |r| {
                    Ok(Obs {
                        job_id: r.get(0)?,
                        observed_at: r.get(1)?,
                        state: r.get(2)?,
                        value: r.get(3)?,
                        pull_id: r.get(4)?,
                    })
                },
            )
            .map_err(db_err)?;
        rows.map(|row| row.map_err(db_err)).collect()
    }

    fn load_proposal(
        &self,
        scope: &Scope,
        proposal_id: &str,
    ) -> Result<Option<OptimiseProposal>, Fail> {
        let sql = format!(
            "SELECT {PROPOSAL_COLUMNS} FROM optimise_proposals
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND proposal_id = ?4"
        );
        self.conn()
            .query_row(
                &sql,
                params![scope.venture, scope.channel, scope.account, proposal_id],
                read_proposal_row,
            )
            .optional()
            .map_err(db_err)?
            .map(hydrate)
            .transpose()
    }

    fn list_proposals(
        &self,
        scope: &Scope,
        state: Option<&str>,
    ) -> Result<Vec<OptimiseProposal>, Fail> {
        let sql = format!(
            "SELECT {PROPOSAL_COLUMNS} FROM optimise_proposals
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND (?4 IS NULL OR state = ?4)
             ORDER BY created_at ASC, proposal_id ASC"
        );
        let mut stmt = self.conn().prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, state],
                read_proposal_row,
            )
            .map_err(db_err)?;
        let mut proposals = Vec::new();
        for row in rows {
            proposals.push(hydrate(row.map_err(db_err)?)?);
        }
        Ok(proposals)
    }

    fn insert_proposal(&self, p: &NewProposal<'_>) -> Result<(), Fail> {
        self.conn()
            .execute(
                INSERT_PROPOSAL,
                params![
                    p.scope.venture,
                    p.scope.channel,
                    p.scope.account,
                    p.proposal_id,
                    p.kind,
                    p.source_job_id,
                    p.platform,
                    p.metric,
                    p.window,
                    p.observed_at,
                    p.value,
                    p.threshold,
                    p.sample_size,
                    p.decile_size,
                    p.due_at,
                    p.lineage_jobs_json,
                    p.lineage_pulls_json,
                    p.stamp
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn update_decision(&self, d: &Decision<'_>) -> Result<u64, Fail> {
        let n = self
            .conn()
            .execute(
                UPDATE_DECISION,
                params![
                    d.scope.venture,
                    d.scope.channel,
                    d.scope.account,
                    d.proposal_id,
                    d.state,
                    d.revision,
                    d.note,
                    d.stamp,
                    d.expected_revision,
                    d.calendar_entry_id
                ],
            )
            .map_err(db_err)?;
        Ok(n as u64)
    }

    fn calendar_get(&self, input: Value) -> Result<Value, Fail> {
        self.host.calendar_get(input)
    }

    fn brief_put(&self, input: Value) -> Result<Value, Fail> {
        self.host.brief_put(input)
    }

    fn calendar_put(&self, input: Value) -> Result<Value, Fail> {
        self.host.calendar_put(input)
    }

    fn placeholder_caption_prefix(&self) -> &str {
        self.host.placeholder_caption_prefix()
    }
}
