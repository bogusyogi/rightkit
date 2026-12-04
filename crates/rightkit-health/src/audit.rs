//! The audit row. Each read and each action produces one; the host writes it to the health partition. A row
//! holds ids, a scope, a count and a decision, never a value, so it can be shown to the person ("who accessed
//! what and why") without carrying the data itself.

use crate::access::{authorise, AuthContext, Caller, Destination, Verb};
use crate::action::Action;
use crate::meta::Scope;
use crate::port::{select, Record, Reply};
use crate::text::{ActorId, AgentId, Namespace, PersonId, Purpose};
use crate::{Denial, HealthError};
use rightkit_profile::Switches;
use serde::{Deserialize, Serialize};

/// What was attempted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditOperation {
    Read(Verb),
    Act(Action),
}

/// The decision. A refusal carries the host-side reason; the caller never sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditOutcome {
    Allowed,
    Refused(Denial),
}

/// One content-free audit row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditRow {
    pub actor: ActorId,
    pub agent: Option<AgentId>,
    pub caller: Caller,
    pub namespace: Namespace,
    pub subject: PersonId,
    pub scope: Scope,
    pub operation: AuditOperation,
    pub purpose: Purpose,
    pub destination: Destination,
    pub outcome: AuditOutcome,
    /// Records returned or affected; zero for a refusal.
    pub count: u32,
    pub consent_revision: u64,
    pub grant_revision: u64,
    pub at_ms: i64,
}

fn count_of(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

impl AuditRow {
    /// The row for a read.
    pub fn for_read(
        ctx: &AuthContext,
        scope: Scope,
        outcome: AuditOutcome,
        count: usize,
        at_ms: i64,
    ) -> AuditRow {
        AuditRow::build(
            ctx,
            scope,
            AuditOperation::Read(ctx.operation),
            outcome,
            count,
            at_ms,
        )
    }

    /// The row for an action.
    pub fn for_action(
        ctx: &AuthContext,
        action: Action,
        scope: Scope,
        outcome: AuditOutcome,
        count: usize,
        at_ms: i64,
    ) -> AuditRow {
        AuditRow::build(
            ctx,
            scope,
            AuditOperation::Act(action),
            outcome,
            count,
            at_ms,
        )
    }

    fn build(
        ctx: &AuthContext,
        scope: Scope,
        operation: AuditOperation,
        outcome: AuditOutcome,
        count: usize,
        at_ms: i64,
    ) -> AuditRow {
        AuditRow {
            actor: ctx.actor.clone(),
            agent: ctx.agent.clone(),
            caller: ctx.caller,
            namespace: ctx.namespace.clone(),
            subject: ctx.subject.clone(),
            scope,
            operation,
            purpose: ctx.purpose.clone(),
            destination: ctx.destination,
            outcome,
            count: count_of(count),
            consent_revision: ctx.consent_revision,
            grant_revision: ctx.grant_revision,
            at_ms,
        }
    }

    /// Whether `viewer` may see this row. A person sees rows about themselves only: no other person's name,
    /// record count or hidden item appears in their audit view.
    pub fn visible_to(&self, viewer: &PersonId) -> bool {
        self.subject == *viewer
    }
}

/// [`select`], and the audit row for it. The row is returned whether the read was allowed or refused.
pub fn select_audited<R: Record>(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    records: Vec<R>,
) -> (Result<Reply<R>, HealthError>, AuditRow) {
    let outcome = match authorise(ctx, R::SCOPE, switches, now_ms) {
        Ok(_) => AuditOutcome::Allowed,
        Err(denial) => AuditOutcome::Refused(denial),
    };
    let result = select(ctx, switches, now_ms, records);
    let count = match &result {
        Ok(Reply::Full(records)) => records.len(),
        Ok(Reply::Minimised(facts)) => facts.len(),
        Err(_) => 0,
    };
    let row = AuditRow::for_read(ctx, R::SCOPE, outcome, count, now_ms);
    (result, row)
}
