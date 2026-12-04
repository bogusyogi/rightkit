//! The one place that decides who may act for a subject. Authority comes from the authenticated context and the
//! stored records, never from a field a model supplied. Deny wins. A caller with no standing is answered
//! [`Refusal::NotFound`]; a typed reason is given only to a caller who already has standing.

use crate::context::AuthContext;
use crate::ids::DelegationId;
use crate::records::{
    DelegatedOp, Delegation, DelegationStatus, EmergencyAccess, PeoplePolicy, PeopleState, Person,
    PersonKind, PersonState, Principal,
};
use crate::refusal::{Denial, Refusal};
use crate::surface::{Exposure, Verb};
use rightkit_profile::{Area, Switches};

/// Switches that are all on, for protective verbs (revoke, contest) that a switch must never block.
const PROTECT: Switches = Switches {
    health: true,
    money: true,
};

/// How strictly a check applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Using authority: switches and the contested freeze apply.
    Use,
    /// Taking protection away from exposure (revoke, contest): neither a switch nor a freeze blocks it.
    Protect,
}

/// What a call needs: a domain and an operation in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Need {
    pub(crate) area: Area,
    pub(crate) op: DelegatedOp,
}

/// What authority let a call through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Authority {
    SelfSubject,
    Delegate(DelegationId),
    Emergency,
}

fn denied(denial: Denial) -> Refusal {
    Refusal::Denied(denial)
}

impl Delegation {
    /// Whether this delegation lets its delegate do `op` in `area` now. A contested delegation still answers here; the
    /// caller applies the freeze across all of a subject's delegations.
    pub(crate) fn permits(
        &self,
        now_ms: i64,
        area: Area,
        op: DelegatedOp,
        switches: Switches,
    ) -> Result<(), Denial> {
        if !matches!(
            self.status,
            DelegationStatus::Active | DelegationStatus::Contested
        ) {
            return Err(Denial::DelegationRequired);
        }
        if now_ms < self.effective_from_ms
            || now_ms >= self.expires_at_ms
            || now_ms >= self.review_by_ms
        {
            return Err(Denial::DelegationRequired);
        }
        if !self.domains.contains(&area) || !self.operations.contains(&op) {
            return Err(Denial::DelegationRequired);
        }
        if !switches.allows(area.floor()) {
            return Err(Denial::SwitchOff);
        }
        Ok(())
    }

    /// Whether this is a live guardian delegation: verified legal authority, active, inside its dates.
    pub(crate) fn is_live_guardian(&self, now_ms: i64) -> bool {
        self.kind == crate::records::DelegationKind::LegalGuardian
            && self.status == DelegationStatus::Active
            && now_ms >= self.effective_from_ms
            && now_ms < self.expires_at_ms
            && now_ms < self.review_by_ms
    }
}

impl EmergencyAccess {
    pub(crate) fn permits(
        &self,
        now_ms: i64,
        area: Area,
        switches: Switches,
        enabled: bool,
    ) -> Result<(), Denial> {
        if !enabled {
            return Err(Denial::SwitchOff);
        }
        if !self.active || now_ms < self.effective_from_ms || now_ms >= self.expires_at_ms {
            return Err(Denial::DelegationRequired);
        }
        if !self.domains.contains(&area) {
            return Err(Denial::DelegationRequired);
        }
        if !switches.allows(area.floor()) {
            return Err(Denial::SwitchOff);
        }
        Ok(())
    }
}

impl PeopleState {
    /// Checks the parts of a call that need no subject: the verb matches the context, an agent never reaches a
    /// human-only or internal verb, the context has not expired, and the actor is a live principal of a live person.
    /// Every failure is [`Refusal::NotFound`]: none of them depends on any record about the subject.
    pub(crate) fn preflight_actor(
        &self,
        ctx: &AuthContext,
        verb: Verb,
        now_ms: i64,
    ) -> Result<&Principal, Refusal> {
        if ctx.operation() != verb {
            return Err(Refusal::NotFound);
        }
        if ctx.agent().is_some() && !matches!(verb.exposure(), Exposure::ModelTool) {
            return Err(Refusal::NotFound);
        }
        if now_ms >= ctx.expires_at_ms() {
            return Err(Refusal::NotFound);
        }
        let principal = match self.principals.get(ctx.actor()) {
            Some(principal) if !principal.revoked => principal,
            _ => return Err(Refusal::NotFound),
        };
        match self.persons.get(&principal.person) {
            Some(person) if person.state == PersonState::Active => Ok(principal),
            _ => Err(Refusal::NotFound),
        }
    }

    /// [`Self::preflight_actor`] plus the subject: it must exist in the context's namespace and be active.
    pub(crate) fn preflight(
        &self,
        ctx: &AuthContext,
        verb: Verb,
        now_ms: i64,
    ) -> Result<(&Principal, &Person), Refusal> {
        let principal = self.preflight_actor(ctx, verb, now_ms)?;
        match self.persons.get(ctx.subject()) {
            Some(person)
                if person.namespace == *ctx.namespace() && person.state == PersonState::Active =>
            {
                Ok((principal, person))
            }
            _ => Err(Refusal::NotFound),
        }
    }

    /// Whether the actor may do `op` in `area` for the context's subject: as the subject, as a delegate, or by
    /// emergency access (read only). Household membership is never consulted here.
    pub(crate) fn authorize_subject(
        &self,
        ctx: &AuthContext,
        verb: Verb,
        now_ms: i64,
        need: Need,
        policy: &PeoplePolicy,
        mode: Mode,
    ) -> Result<Authority, Refusal> {
        let Need { area, op } = need;
        let (principal, person) = self.preflight(ctx, verb, now_ms)?;
        let switches = match mode {
            Mode::Use => policy.profile,
            Mode::Protect => PROTECT,
        };
        if principal.person == person.id {
            if !switches.allows(area.floor()) {
                return Err(denied(Denial::SwitchOff));
            }
            return Ok(Authority::SelfSubject);
        }
        let frozen = mode == Mode::Use
            && matches!(op, DelegatedOp::Share | DelegatedOp::Effect)
            && self
                .delegations
                .values()
                .any(|d| d.subject == person.id && d.status == DelegationStatus::Contested);
        let dependents_ready =
            person.kind != PersonKind::ManagedDependent || policy.dependents.is_ready();
        let mut standing = false;
        let mut first: Option<Denial> = None;
        for d in self
            .delegations
            .values()
            .filter(|d| d.subject == person.id && d.delegate == principal.id)
        {
            standing = true;
            let restricted = person.kind == PersonKind::ManagedDependent
                && area.floor() != rightkit_profile::Sensitivity::Ordinary
                && d.lawful_authority.is_none();
            let verdict = if !dependents_ready || restricted {
                Err(Denial::DelegationRequired)
            } else if frozen {
                Err(Denial::Contested)
            } else {
                d.permits(now_ms, area, op, switches)
            };
            match verdict {
                Ok(()) => return Ok(Authority::Delegate(d.id.clone())),
                Err(reason) => {
                    if first.is_none() {
                        first = Some(reason);
                    }
                }
            }
        }
        for e in self
            .emergencies
            .values()
            .filter(|e| e.subject == person.id && e.holder == principal.id)
        {
            standing = true;
            let verdict = if matches!(op, DelegatedOp::Read) {
                e.permits(now_ms, area, switches, policy.emergency_access)
            } else {
                Err(Denial::DelegationRequired)
            };
            match verdict {
                Ok(()) => return Ok(Authority::Emergency),
                Err(reason) => {
                    if first.is_none() {
                        first = Some(reason);
                    }
                }
            }
        }
        if !standing {
            return Err(Refusal::NotFound);
        }
        Err(denied(first.unwrap_or(Denial::DelegationRequired)))
    }
}
