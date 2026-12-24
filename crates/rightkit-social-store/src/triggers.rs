//! `TriggerStore` of `rightkit-social-triggers` over `trigger_rules`, `trigger_proposals`, `trigger_rate`
//! (schema v44) and the open comments of `inbox_events`; and its read-only `PrivateReplyLedger` over
//! `dm_outcomes` and `dm_opt_outs`, which the DM automation owns and this module never writes.

use rightkit_db::rusqlite::{self, params, OptionalExtension, Row};
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{db_err, WriteTxn};
use rightkit_social_triggers::protocol::TriggerProposal;
use rightkit_social_triggers::store::{
    CommentRow, Decision, NewProposal, Outcome, PrivateReplyLedger, ProposalRow, RuleRow,
    TriggerStore,
};
use serde_json::Value;

use crate::tables::{StoreSql, Tables};
use crate::Fail;

const RULE_COLUMNS: &str =
    "venture, channel, account, rule_id, platform, trigger_kind, keyword, action_kind, action_text, \
    created_at, updated_at";
const PROPOSAL_COLUMNS: &str = "venture, channel, account, proposal_id, rule_id, platform, trigger_kind, \
    action_kind, subject_kind, subject_id, subject_time, text, evidence_json, state, decided_by, decided_at, \
    decision_reason, outcome_detail, created_at, updated_at";

/// `?7` and `?8` are the paging cursor (`received_at`, `event_id`) of the last row already read; both NULL
/// for the first page. The comparison follows the order of the rows.
const OPEN_COMMENTS: &str =
    "SELECT e.event_id, e.sender_id, e.recipient_id, e.text, e.event_time, e.received_at FROM inbox_events e \
     WHERE e.scope_venture = ?1 AND e.scope_channel = ?2 AND e.scope_account = ?3 AND e.platform = ?4 \
     AND e.kind = 'comment' AND e.state = 'open' \
     AND NOT EXISTS (SELECT 1 FROM trigger_proposals p WHERE p.venture = ?1 AND p.channel = ?2 \
     AND p.account = ?3 AND p.rule_id = ?5 AND p.subject_id = e.event_id) \
     AND (?7 IS NULL OR (e.received_at, e.event_id) < (?7, ?8)) \
     ORDER BY e.received_at DESC, e.event_id DESC LIMIT ?6";

fn read_rule(r: &Row<'_>) -> rusqlite::Result<RuleRow> {
    Ok(RuleRow {
        scope: Scope {
            venture: r.get(0)?,
            channel: r.get(1)?,
            account: r.get(2)?,
        },
        rule_id: r.get(3)?,
        platform: r.get(4)?,
        trigger_kind: r.get(5)?,
        keyword: r.get(6)?,
        action_kind: r.get(7)?,
        action_text: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
    })
}

fn read_proposal(r: &Row<'_>) -> rusqlite::Result<ProposalRow> {
    let evidence_json: String = r.get(12)?;
    let proposal = TriggerProposal {
        scope: Scope {
            venture: r.get(0)?,
            channel: r.get(1)?,
            account: r.get(2)?,
        },
        proposal_id: r.get(3)?,
        rule_id: r.get(4)?,
        platform: r.get(5)?,
        trigger_kind: r.get(6)?,
        action_kind: r.get(7)?,
        subject_kind: r.get(8)?,
        subject_id: r.get(9)?,
        subject_time: r.get(10)?,
        text: r.get(11)?,
        evidence: Value::Null,
        state: r.get(13)?,
        decided_by: r.get(14)?,
        decided_at: r.get(15)?,
        decision_reason: r.get(16)?,
        outcome_detail: r.get(17)?,
        created_at: r.get(18)?,
        updated_at: r.get(19)?,
    };
    Ok(ProposalRow {
        proposal,
        evidence_json,
    })
}

impl<H: WriteTxn + StoreSql + ?Sized> TriggerStore for Tables<'_, H> {
    fn rule_rows(&self, scope: &Scope) -> Result<Vec<RuleRow>, Fail> {
        let mut stmt = self
            .0
            .sql()
            .prepare(&format!(
                "SELECT {RULE_COLUMNS} FROM trigger_rules WHERE venture = ?1 AND channel = ?2 AND account = ?3 \
             ORDER BY created_at, rule_id"
            ))
            .map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account],
                read_rule,
            )
            .map_err(db_err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_err)
    }

    fn rule_created_at(&self, scope: &Scope, rule_id: &str) -> Result<Option<String>, Fail> {
        self.0
            .sql()
            .query_row(
                "SELECT created_at FROM trigger_rules WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND rule_id = ?4",
                params![scope.venture, scope.channel, scope.account, rule_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)
    }

    fn rule_count(&self, scope: &Scope) -> Result<i64, Fail> {
        self.0
            .sql()
            .query_row(
                "SELECT COUNT(*) FROM trigger_rules WHERE venture = ?1 AND channel = ?2 AND account = ?3",
                params![scope.venture, scope.channel, scope.account],
                |r| r.get(0),
            )
            .map_err(db_err)
    }

    fn upsert_rule(&self, rule: &RuleRow) -> Result<(), Fail> {
        let scope = &rule.scope;
        self.0
            .sql()
            .execute(
                "INSERT INTO trigger_rules (venture, channel, account, rule_id, platform, trigger_kind, keyword, \
         action_kind, action_text, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10) \
         ON CONFLICT (venture, channel, account, rule_id) DO UPDATE SET platform = ?5, trigger_kind = ?6, \
         keyword = ?7, action_kind = ?8, action_text = ?9, updated_at = ?10",
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    rule.rule_id,
                    rule.platform,
                    rule.trigger_kind,
                    rule.keyword,
                    rule.action_kind,
                    rule.action_text,
                    rule.updated_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn delete_rule(&self, scope: &Scope, rule_id: &str) -> Result<bool, Fail> {
        let gone = self
            .0
            .sql()
            .execute(
                "DELETE FROM trigger_rules WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND rule_id = ?4",
                params![scope.venture, scope.channel, scope.account, rule_id],
            )
            .map_err(db_err)?;
        Ok(gone != 0)
    }

    fn put_rate(&self, scope: &Scope, per_hour: u32, stamp: &str) -> Result<(), Fail> {
        self.0
            .sql()
            .execute(
                "INSERT INTO trigger_rate (venture, channel, account, per_hour, updated_at) VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT (venture, channel, account) DO UPDATE SET per_hour = ?4, updated_at = ?5",
                params![scope.venture, scope.channel, scope.account, per_hour, stamp],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn rate(&self, scope: &Scope) -> Result<Option<i64>, Fail> {
        self.0
            .sql()
            .query_row(
                "SELECT per_hour FROM trigger_rate WHERE venture = ?1 AND channel = ?2 AND account = ?3",
                params![scope.venture, scope.channel, scope.account],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)
    }

    fn open_comments(
        &self,
        scope: &Scope,
        platform: &str,
        rule_id: &str,
        after: Option<(&str, &str)>,
        limit: i64,
    ) -> Result<Vec<CommentRow>, Fail> {
        let (after_at, after_id) = after.unzip();
        let mut stmt = self.0.sql().prepare(OPEN_COMMENTS).map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    platform,
                    rule_id,
                    limit,
                    after_at,
                    after_id
                ],
                |r| {
                    Ok(CommentRow {
                        event_id: r.get(0)?,
                        sender: r.get(1)?,
                        recipient: r.get(2)?,
                        text: r.get(3)?,
                        event_time: r.get(4)?,
                        received_at: r.get(5)?,
                    })
                },
            )
            .map_err(db_err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_err)
    }

    fn insert_proposal(&self, proposal: &NewProposal<'_>) -> Result<bool, Fail> {
        let scope = proposal.scope;
        let written = self
            .0
            .sql()
            .execute(
                "INSERT OR IGNORE INTO trigger_proposals (proposal_id, venture, channel, account, rule_id, platform, \
                     trigger_kind, action_kind, subject_kind, subject_id, subject_time, text, evidence_json, state, \
                     outcome_detail, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 'pending', '', ?14, ?14)",
                params![
                    proposal.proposal_id,
                    scope.venture,
                    scope.channel,
                    scope.account,
                    proposal.rule_id,
                    proposal.platform,
                    proposal.trigger_kind,
                    proposal.action_kind,
                    proposal.subject_kind,
                    proposal.subject_id,
                    proposal.subject_time,
                    proposal.text,
                    proposal.evidence_json,
                    proposal.stamp
                ],
            )
            .map_err(db_err)?;
        Ok(written == 1)
    }

    fn load_proposal(&self, scope: &Scope, proposal_id: &str) -> Result<Option<ProposalRow>, Fail> {
        self.0
            .sql()
            .query_row(
                &format!(
                    "SELECT {PROPOSAL_COLUMNS} FROM trigger_proposals \
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND proposal_id = ?4"
                ),
                params![scope.venture, scope.channel, scope.account, proposal_id],
                read_proposal,
            )
            .optional()
            .map_err(db_err)
    }

    fn list_proposals(
        &self,
        scope: &Scope,
        state: Option<&str>,
        limit: i64,
    ) -> Result<Vec<ProposalRow>, Fail> {
        let mut stmt = self
            .0
            .sql()
            .prepare(&format!(
                "SELECT {PROPOSAL_COLUMNS} FROM trigger_proposals \
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND (?4 IS NULL OR state = ?4) \
             ORDER BY created_at, proposal_id LIMIT ?5"
            ))
            .map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, state, limit],
                read_proposal,
            )
            .map_err(db_err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_err)
    }

    fn claims_since(&self, scope: &Scope, since: &str) -> Result<(i64, Option<String>), Fail> {
        self.0
            .sql()
            .query_row(
                "SELECT COUNT(*), MIN(claimed_at) FROM trigger_proposals WHERE venture = ?1 AND channel = ?2 \
                 AND account = ?3 AND claimed_at IS NOT NULL AND claimed_at > ?4",
                params![scope.venture, scope.channel, scope.account, since],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(db_err)
    }

    fn dm_claimed(
        &self,
        scope: &Scope,
        platform: &str,
        subject_id: &str,
        except_proposal_id: &str,
    ) -> Result<bool, Fail> {
        let claimed: i64 = self
            .0
            .sql()
            .query_row(
                "SELECT COUNT(*) FROM trigger_proposals WHERE venture = ?1 AND channel = ?2 AND account = ?3 \
                 AND platform = ?4 AND subject_id = ?5 AND proposal_id <> ?6 AND action_kind = 'dm' \
                 AND state IN ('approved', 'executed')",
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    platform,
                    subject_id,
                    except_proposal_id
                ],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        Ok(claimed > 0)
    }

    fn set_decision(&self, decision: &Decision<'_>) -> Result<usize, Fail> {
        let scope = decision.scope;
        self.0
            .sql()
            .execute(
                "UPDATE trigger_proposals SET state = ?5, decided_by = ?6, decided_at = ?7, decision_reason = ?8, \
             claimed_at = ?9, updated_at = ?7 \
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND proposal_id = ?4 AND state = 'pending'",
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    decision.proposal_id,
                    decision.state,
                    decision.by,
                    decision.stamp,
                    decision.reason,
                    decision.claimed_at
                ],
            )
            .map_err(db_err)
    }

    fn set_outcome(&self, outcome: &Outcome<'_>) -> Result<usize, Fail> {
        let scope = outcome.scope;
        self.0
            .sql()
            .execute(
                "UPDATE trigger_proposals SET state = ?5, outcome_detail = ?6, updated_at = ?7 \
         WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND proposal_id = ?4 AND state = 'approved'",
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    outcome.proposal_id,
                    outcome.state,
                    outcome.detail,
                    outcome.stamp
                ],
            )
            .map_err(db_err)
    }
}

impl<H: StoreSql + ?Sized> PrivateReplyLedger for Tables<'_, H> {
    /// `event_id` is the primary key of `dm_outcomes`, so there is at most one outcome.
    fn outcome_of(&self, event_id: &str) -> Result<Option<String>, Fail> {
        self.0
            .sql()
            .query_row(
                "SELECT outcome FROM dm_outcomes WHERE event_id = ?1",
                params![event_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)
    }

    fn opted_out(&self, scope: &Scope, sender: &str) -> Result<bool, Fail> {
        let opted: i64 = self
            .0
            .sql()
            .query_row(
                "SELECT COUNT(*) FROM dm_opt_outs WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND recipient_id = ?4",
                params![scope.venture, scope.channel, scope.account, sender],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        Ok(opted > 0)
    }
}
