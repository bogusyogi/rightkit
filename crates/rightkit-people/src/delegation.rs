//! Delegation, managed dependents and emergency access. A delegation lists domains, operations, evidence, an effective
//! date, an expiry and a review date, and says caregiver or legal guardian. A contested delegation freezes new shares
//! and effects. Emergency access is a separate record, off by default. Household membership never implies any of it.
//! The verification of the evidence is the host's; this crate refuses a delegation that carries none, and refuses
//! anyone appointing themself over another person.

use crate::context::AuthContext;
use crate::ids::{DelegationId, EmergencyId, EvidenceId, NamespaceId, PersonId, PrincipalId};
use crate::records::{
    DelegatedOp, Delegation, DelegationKind, DelegationStatus, EmergencyAccess, PeoplePolicy,
    PeopleState, Person, PersonKind, PersonState,
};
use crate::refusal::{Denial, Refusal};
use crate::surface::Verb;
use rightkit_profile::Area;
use std::collections::BTreeSet;

fn denied(denial: Denial) -> Refusal {
    Refusal::Denied(denial)
}

/// A delegation as asked for. The subject is the context's subject, never a field here.
pub struct DelegationDraft {
    pub id: DelegationId,
    pub delegate: PrincipalId,
    pub kind: DelegationKind,
    pub domains: BTreeSet<Area>,
    pub operations: BTreeSet<DelegatedOp>,
    pub evidence: EvidenceId,
    pub effective_from_ms: i64,
    pub expires_at_ms: i64,
    pub review_by_ms: i64,
    /// Specific lawful authority for restricted (health, money) records of a managed dependent. Without it those
    /// records are refused to a guardian.
    pub lawful_authority: Option<EvidenceId>,
}

/// A managed dependent and the guardian delegation that goes with it.
pub struct ManagedDraft {
    pub person: PersonId,
    pub namespace: NamespaceId,
    pub delegation: DelegationDraft,
}

/// An emergency-access record as asked for. The subject is the context's subject.
pub struct EmergencyDraft {
    pub id: EmergencyId,
    pub holder: PrincipalId,
    pub domains: BTreeSet<Area>,
    pub evidence: EvidenceId,
    pub legal_review: EvidenceId,
    pub effective_from_ms: i64,
    pub expires_at_ms: i64,
}

fn check_draft(draft: &DelegationDraft, now_ms: i64) -> Result<(), Refusal> {
    let sound = !draft.domains.is_empty()
        && !draft.operations.is_empty()
        && draft.effective_from_ms < draft.expires_at_ms
        && draft.expires_at_ms > now_ms
        && draft.review_by_ms > draft.effective_from_ms
        && draft.review_by_ms <= draft.expires_at_ms;
    if sound {
        Ok(())
    } else {
        Err(denied(Denial::Invalid))
    }
}

impl PeopleState {
    fn live_delegate_principal(&self, id: &PrincipalId) -> Option<&PersonId> {
        self.principals
            .get(id)
            .filter(|p| !p.revoked)
            .map(|p| &p.person)
    }

    fn build_delegation(
        &self,
        subject: &PersonId,
        draft: DelegationDraft,
    ) -> Result<Delegation, Refusal> {
        let delegate_person = self
            .live_delegate_principal(&draft.delegate)
            .ok_or_else(|| denied(Denial::Invalid))?;
        if delegate_person == subject {
            return Err(denied(Denial::Invalid));
        }
        Ok(Delegation {
            id: draft.id,
            subject: subject.clone(),
            delegate: draft.delegate,
            kind: draft.kind,
            domains: draft.domains,
            operations: draft.operations,
            evidence: draft.evidence,
            effective_from_ms: draft.effective_from_ms,
            expires_at_ms: draft.expires_at_ms,
            review_by_ms: draft.review_by_ms,
            lawful_authority: draft.lawful_authority,
            status: DelegationStatus::Active,
            revision: 1,
        })
    }

    /// Whether `actor` holds any delegation record for `subject`, and whether one is a live guardian delegation.
    pub(crate) fn delegate_standing(
        &self,
        subject: &PersonId,
        actor: &PrincipalId,
        now_ms: i64,
    ) -> (bool, bool) {
        let mut standing = false;
        let mut guardian = false;
        for d in self
            .delegations
            .values()
            .filter(|d| d.subject == *subject && d.delegate == *actor)
        {
            standing = true;
            if d.is_live_guardian(now_ms) {
                guardian = true;
            }
        }
        (standing, guardian)
    }

    /// Creates a managed dependent and its guardian delegation (C59). With the dependents switch off, or either
    /// policy missing, it returns DELEGATION_REQUIRED in code, whatever a screen hides. The new person's profile
    /// defaults to no ambient capture, trading or marketing profiling, which the host enforces; no such flag is here.
    pub fn create_managed(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        policy: &PeoplePolicy,
        draft: ManagedDraft,
    ) -> Result<PersonId, Refusal> {
        let principal = self.preflight_actor(ctx, Verb::CreateManaged, now_ms)?;
        if !policy.dependents.is_ready() {
            return Err(denied(Denial::DelegationRequired));
        }
        let guardian_person = principal.person.clone();
        let guardian_id = principal.id.clone();
        let adult = self
            .persons
            .get(&guardian_person)
            .is_some_and(|p| p.kind == PersonKind::Adult);
        if !adult || *ctx.subject() != draft.person {
            return Err(Refusal::NotFound);
        }
        let namespace_taken = self
            .persons
            .values()
            .any(|p| p.namespace == draft.namespace)
            || self
                .households
                .values()
                .any(|h| h.namespace == draft.namespace);
        if draft.delegation.delegate != guardian_id
            || self.persons.contains_key(&draft.person)
            || namespace_taken
            || self.delegations.contains_key(&draft.delegation.id)
        {
            return Err(denied(Denial::Invalid));
        }
        check_draft(&draft.delegation, now_ms)?;
        let delegation = self.build_delegation(&draft.person, draft.delegation)?;
        self.persons.insert(
            draft.person.clone(),
            Person {
                id: draft.person.clone(),
                namespace: draft.namespace,
                kind: PersonKind::ManagedDependent,
                state: PersonState::Active,
                created_at_ms: now_ms,
                consent_revision: ctx.consent_revision(),
            },
        );
        self.delegations.insert(delegation.id.clone(), delegation);
        Ok(draft.person)
    }

    /// Records a verified delegation. An adult appoints a caregiver for themself; for a managed dependent a live
    /// legal guardian adds another delegate while the dependents policy is ready. Nobody else can: a household owner,
    /// an agent and the would-be delegate over an adult all get not-found or DELEGATION_REQUIRED.
    pub fn verify_delegation(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        policy: &PeoplePolicy,
        draft: DelegationDraft,
    ) -> Result<DelegationId, Refusal> {
        let (principal, person) = self.preflight(ctx, Verb::VerifyDelegation, now_ms)?;
        let subject = person.id.clone();
        let kind = person.kind;
        let actor = principal.id.clone();
        let own = principal.person == subject;
        if own {
            if kind != PersonKind::Adult || draft.kind != DelegationKind::Caregiver {
                return Err(denied(Denial::DelegationRequired));
            }
        } else {
            let (standing, guardian) = self.delegate_standing(&subject, &actor, now_ms);
            if !standing {
                return Err(Refusal::NotFound);
            }
            if kind != PersonKind::ManagedDependent || !guardian || !policy.dependents.is_ready() {
                return Err(denied(Denial::DelegationRequired));
            }
        }
        check_draft(&draft, now_ms)?;
        if let Some(existing) = self.delegations.get(&draft.id) {
            return if existing.subject == subject && existing.delegate == draft.delegate {
                Ok(draft.id)
            } else {
                Err(denied(Denial::Invalid))
            };
        }
        let delegation = self.build_delegation(&subject, draft)?;
        let id = delegation.id.clone();
        self.delegations.insert(id.clone(), delegation);
        Ok(id)
    }

    /// Who may act on a delegation record: the subject (an adult), the delegate, or a live guardian of the subject.
    /// Not-found for everyone else.
    fn delegation_actor(
        &self,
        ctx: &AuthContext,
        verb: Verb,
        now_ms: i64,
        id: &DelegationId,
    ) -> Result<(), Refusal> {
        let (principal, person) = self.preflight(ctx, verb, now_ms)?;
        let found = self.delegations.get(id).ok_or(Refusal::NotFound)?;
        if found.subject != person.id {
            return Err(Refusal::NotFound);
        }
        let own = principal.person == person.id && person.kind == PersonKind::Adult;
        let (standing, guardian) = self.delegate_standing(&person.id, &principal.id, now_ms);
        if own || standing && (found.delegate == principal.id || guardian) {
            Ok(())
        } else if standing || principal.person == person.id {
            Err(denied(Denial::DelegationRequired))
        } else {
            Err(Refusal::NotFound)
        }
    }

    /// Revokes a delegation at once. In-flight effects are the host's to reconcile; none is claimed cancelled here.
    pub fn revoke_delegation(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        id: &DelegationId,
    ) -> Result<(), Refusal> {
        self.delegation_actor(ctx, Verb::RevokeDelegation, now_ms, id)?;
        let found = self.delegations.get_mut(id).ok_or(Refusal::NotFound)?;
        if found.status != DelegationStatus::Revoked {
            found.status = DelegationStatus::Revoked;
            found.revision += 1;
        }
        Ok(())
    }

    /// Contests a delegation: new shares and effects freeze for the subject until it is revoked.
    pub fn contest_delegation(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        id: &DelegationId,
    ) -> Result<(), Refusal> {
        self.delegation_actor(ctx, Verb::ContestDelegation, now_ms, id)?;
        let found = self.delegations.get_mut(id).ok_or(Refusal::NotFound)?;
        match found.status {
            DelegationStatus::Active => {
                found.status = DelegationStatus::Contested;
                found.revision += 1;
                Ok(())
            }
            DelegationStatus::Contested => Ok(()),
            DelegationStatus::Revoked | DelegationStatus::Frozen => {
                Err(denied(Denial::DelegationRequired))
            }
        }
    }

    /// Hands control over (maturity, legal-authority change, withdrawal): every live delegation and emergency record
    /// for the subject freezes, so every share made under them stops. Returns the domains whose keys the host must
    /// rotate. Callable by the subject or a live legal guardian. No guardian retention is kept.
    pub fn transfer_control(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
    ) -> Result<Vec<Area>, Refusal> {
        let (principal, person) = self.preflight(ctx, Verb::TransferControl, now_ms)?;
        let subject = person.id.clone();
        let own = principal.person == subject;
        let (standing, guardian) = self.delegate_standing(&subject, &principal.id, now_ms);
        if !own && !standing {
            return Err(Refusal::NotFound);
        }
        if !own && !guardian {
            return Err(denied(Denial::DelegationRequired));
        }
        let mut domains: BTreeSet<Area> = BTreeSet::new();
        for d in self.delegations.values_mut() {
            if d.subject == subject
                && matches!(
                    d.status,
                    DelegationStatus::Active | DelegationStatus::Contested
                )
            {
                d.status = DelegationStatus::Frozen;
                d.revision += 1;
                domains.extend(d.domains.iter().copied());
            }
        }
        for e in self.emergencies.values_mut() {
            if e.subject == subject && e.active {
                e.active = false;
                e.revision += 1;
                domains.extend(e.domains.iter().copied());
            }
        }
        Ok(domains.into_iter().collect())
    }

    /// Records emergency access the subject granted ahead of time. Off by default (the policy switch), read only,
    /// narrow, expiring, with evidence and a legal-review reference. Only the subject can grant it, never a delegate.
    pub fn grant_emergency(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        policy: &PeoplePolicy,
        draft: EmergencyDraft,
    ) -> Result<EmergencyId, Refusal> {
        let (principal, person) = self.preflight(ctx, Verb::GrantEmergency, now_ms)?;
        if principal.person != person.id || person.kind != PersonKind::Adult {
            return Err(Refusal::NotFound);
        }
        let subject = person.id.clone();
        if !policy.emergency_access {
            return Err(denied(Denial::SwitchOff));
        }
        let holder_ok = self
            .live_delegate_principal(&draft.holder)
            .is_some_and(|holder_person| *holder_person != subject);
        let sound = holder_ok
            && !draft.domains.is_empty()
            && draft.effective_from_ms < draft.expires_at_ms
            && draft.expires_at_ms > now_ms;
        if !sound {
            return Err(denied(Denial::Invalid));
        }
        if let Some(existing) = self.emergencies.get(&draft.id) {
            return if existing.subject == subject && existing.holder == draft.holder {
                Ok(draft.id)
            } else {
                Err(denied(Denial::Invalid))
            };
        }
        let id = draft.id.clone();
        self.emergencies.insert(
            id.clone(),
            EmergencyAccess {
                id: draft.id,
                subject,
                holder: draft.holder,
                domains: draft.domains,
                evidence: draft.evidence,
                legal_review: draft.legal_review,
                effective_from_ms: draft.effective_from_ms,
                expires_at_ms: draft.expires_at_ms,
                active: true,
                revision: 1,
            },
        );
        Ok(id)
    }

    /// Ends emergency access at once. The subject or the holder may.
    pub fn revoke_emergency(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        id: &EmergencyId,
    ) -> Result<(), Refusal> {
        let (principal, person) = self.preflight(ctx, Verb::RevokeEmergency, now_ms)?;
        let found = self.emergencies.get(id).ok_or(Refusal::NotFound)?;
        if found.subject != person.id {
            return Err(Refusal::NotFound);
        }
        if !(principal.person == person.id || found.holder == principal.id) {
            return Err(Refusal::NotFound);
        }
        let found = self.emergencies.get_mut(id).ok_or(Refusal::NotFound)?;
        if found.active {
            found.active = false;
            found.revision += 1;
        }
        Ok(())
    }
}
