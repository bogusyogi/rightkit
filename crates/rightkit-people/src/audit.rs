//! Audit views. The host writes one content-free [`AuditRow`] per read and write; this module decides what a person
//! may see of them. A person sees only rows about themself: no other person's name, record count or the existence of
//! an item hidden from them. Rows carry ids, a verb, a purpose, a domain and an outcome, never a value.

use crate::context::AuthContext;
use crate::ids::{PersonId, PrincipalId, Purpose};
use crate::records::PeopleState;
use crate::refusal::Refusal;
use crate::surface::Verb;
use rightkit_profile::Area;

/// The most rows one view returns.
pub const MAX_AUDIT_VIEW: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditOutcome {
    Allowed,
    Refused,
}

/// One content-free audit row.
#[derive(Clone, PartialEq, Eq)]
pub struct AuditRow {
    pub at_ms: i64,
    pub subject: PersonId,
    pub actor: PrincipalId,
    pub agent: Option<PrincipalId>,
    pub verb: Verb,
    pub scope: Area,
    pub purpose: Purpose,
    pub outcome: AuditOutcome,
}

/// Who did it, as the subject sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditActor {
    /// The subject themself.
    You,
    /// Someone else acting for you, or on your records.
    Other,
}

/// One row of a person's own audit view: what was done, in which domain, why, when and with what result.
#[derive(Clone, PartialEq, Eq)]
pub struct AuditView {
    pub at_ms: i64,
    pub who: AuditActor,
    pub by_agent: bool,
    pub verb: Verb,
    pub scope: Area,
    pub purpose: Purpose,
    pub outcome: AuditOutcome,
}

crate::ids::redacted_debug!(AuditRow, AuditView);

impl AuditRow {
    /// The row for a call, built from its context. Holds no value and no argument of the call.
    pub fn from_context(ctx: &AuthContext, now_ms: i64, outcome: AuditOutcome) -> Self {
        Self {
            at_ms: now_ms,
            subject: ctx.subject().clone(),
            actor: ctx.actor().clone(),
            agent: ctx.agent().cloned(),
            verb: ctx.operation(),
            scope: ctx.scope(),
            purpose: ctx.purpose().clone(),
            outcome,
        }
    }
}

impl PeopleState {
    /// The requesting person's own audit view, oldest first, at most [`MAX_AUDIT_VIEW`] rows (the newest). A row about
    /// anyone else is dropped before anything is counted, so neither a name, a count nor an id of another person can
    /// be learned from it. Only the person themself may ask, not a delegate or a household owner.
    pub fn audit_view(
        &self,
        ctx: &AuthContext,
        now_ms: i64,
        rows: &[AuditRow],
    ) -> Result<Vec<AuditView>, Refusal> {
        let (principal, person) = self.preflight(ctx, Verb::ListAudit, now_ms)?;
        if principal.person != person.id {
            return Err(Refusal::NotFound);
        }
        let mut mine: Vec<AuditView> = rows
            .iter()
            .filter(|row| row.subject == person.id)
            .map(|row| AuditView {
                at_ms: row.at_ms,
                who: if self
                    .principals
                    .get(&row.actor)
                    .is_some_and(|p| p.person == person.id)
                {
                    AuditActor::You
                } else {
                    AuditActor::Other
                },
                by_agent: row.agent.is_some(),
                verb: row.verb,
                scope: row.scope,
                purpose: row.purpose.clone(),
                outcome: row.outcome,
            })
            .collect();
        mine.sort_by_key(|v| v.at_ms);
        let excess = mine.len().saturating_sub(MAX_AUDIT_VIEW);
        mine.drain(..excess);
        Ok(mine)
    }
}
