//! Share grants. A grant names fields, recipients, a purpose, an expiry, onward sharing, a direction, a destination
//! and the source lineage, and carries a revision. A recipient receives a [`SharedView`]: fields, purpose and expiry,
//! never a raw source handle, lineage or another recipient. Every call is for the context's subject only; a list or a
//! lookup never shows another person's grant, name, count or the existence of a hidden one.

use crate::authz::{Authority, Mode, Need};
use crate::context::AuthContext;
use crate::ids::{DelegationId, HouseholdId, PersonId, Purpose, ShareId};
use crate::records::{
    DelegatedOp, DelegationStatus, Direction, OnwardSharing, PeoplePolicy, PeopleState,
    RevocationEffects, ShareDestination, ShareField, ShareGrant, ShareSide, ShareStatus,
    ShareSummary, SharedView, SourceLineage,
};
use crate::refusal::{Denial, Refusal};
use crate::surface::Verb;
use rightkit_profile::Area;
use std::collections::BTreeSet;

/// The most recipients, fields and lineage entries one grant carries.
pub const MAX_RECIPIENTS: usize = 32;
pub const MAX_FIELDS: usize = 64;
pub const MAX_LINEAGE: usize = 64;

fn denied(denial: Denial) -> Refusal {
    Refusal::Denied(denial)
}

/// A share as asked for. The grantor is the context's subject, never a field here.
pub struct ShareDraft {
    pub id: ShareId,
    pub recipients: BTreeSet<PersonId>,
    pub fields: BTreeSet<ShareField>,
    pub purpose: Purpose,
    pub direction: Direction,
    pub destination: ShareDestination,
    /// Required for [`ShareDestination::HouseholdShared`], and only then.
    pub household: Option<HouseholdId>,
    pub onward: OnwardSharing,
    pub source_lineage: Vec<SourceLineage>,
    pub expires_at_ms: i64,
}

impl PeopleState {
    /// Proposes a share of the subject's fields. The actor must be the subject, or a delegate whose delegation lists
    /// every named domain with the share operation and is not frozen by a contest. A domain whose switch is off
    /// cannot be named. Recipients are not looked up here, so a proposal reveals nothing about who exists; each
    /// recipient accepts on their own surface.
    pub fn propose_share(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        policy: &PeoplePolicy,
        draft: ShareDraft,
    ) -> Result<ShareId, Refusal> {
        let mut areas: BTreeSet<Area> = draft.fields.iter().map(|f| f.area).collect();
        areas.insert(ctx.scope());
        let mut via: BTreeSet<DelegationId> = BTreeSet::new();
        for area in areas {
            let need = Need {
                area,
                op: DelegatedOp::Share,
            };
            let authority =
                self.authorize_subject(ctx, Verb::ProposeShare, now_ms, need, policy, Mode::Use)?;
            if let Authority::Delegate(id) = authority {
                via.insert(id);
            }
        }
        let grantor = ctx.subject().clone();
        let household_ok = match (draft.destination, draft.household.as_ref()) {
            (ShareDestination::HouseholdShared, Some(household)) => self
                .households
                .get(household)
                .is_some_and(|h| h.members.contains_key(&grantor)),
            (ShareDestination::HouseholdShared, None) => false,
            (_, Some(_)) => return Err(denied(Denial::Invalid)),
            (_, None) => true,
        };
        if !household_ok {
            return Err(Refusal::NotFound);
        }
        let sound = !draft.recipients.is_empty()
            && draft.recipients.len() <= MAX_RECIPIENTS
            && !draft.recipients.contains(&grantor)
            && !draft.fields.is_empty()
            && draft.fields.len() <= MAX_FIELDS
            && draft.source_lineage.len() <= MAX_LINEAGE
            && draft.expires_at_ms > now_ms;
        if !sound {
            return Err(denied(Denial::Invalid));
        }
        if let Some(existing) = self.shares.get(&draft.id) {
            return if existing.grantor == grantor && existing.status != ShareStatus::Revoked {
                Ok(draft.id)
            } else {
                Err(denied(Denial::Invalid))
            };
        }
        let id = draft.id.clone();
        self.shares.insert(
            id.clone(),
            ShareGrant {
                id: draft.id,
                grantor,
                recipients: draft.recipients,
                accepted: BTreeSet::new(),
                fields: draft.fields,
                purpose: draft.purpose,
                direction: draft.direction,
                destination: draft.destination,
                household: draft.household,
                onward: draft.onward,
                source_lineage: draft.source_lineage,
                via_delegations: via,
                created_at_ms: now_ms,
                expires_at_ms: draft.expires_at_ms,
                consent_revision: ctx.consent_revision(),
                revision: 1,
                status: ShareStatus::Proposed,
            },
        );
        Ok(id)
    }

    /// A named recipient accepts, as themself on their own authenticated surface. Nobody can accept for another
    /// person. A household share is accepted only by a household member. Idempotent.
    pub fn accept_share(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        id: &ShareId,
    ) -> Result<(), Refusal> {
        let principal = self.preflight_actor(ctx, Verb::AcceptShare, now_ms)?;
        if principal.person != *ctx.subject() {
            return Err(Refusal::NotFound);
        }
        let me = principal.person.clone();
        let found = self.shares.get(id).ok_or(Refusal::NotFound)?;
        if !found.recipients.contains(&me)
            || found.status == ShareStatus::Revoked
            || now_ms >= found.expires_at_ms
        {
            return Err(Refusal::NotFound);
        }
        if let Some(household) = found.household.as_ref() {
            let member = self
                .households
                .get(household)
                .is_some_and(|h| h.members.contains_key(&me));
            if !member {
                return Err(Refusal::NotFound);
            }
        }
        let found = self.shares.get_mut(id).ok_or(Refusal::NotFound)?;
        found.accepted.insert(me);
        found.status = ShareStatus::Active;
        Ok(())
    }

    /// The grantor (or a delegate who may share) revokes a grant. No switch and no contest blocks a revocation.
    /// Returns what the host must purge: derived copies, summaries, caches, device leases and pending effects for the
    /// recipients and lineage, with MEM-2 tombstones. Data already transmitted cannot be recalled; the screen says so.
    pub fn revoke_share(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        policy: &PeoplePolicy,
        id: &ShareId,
    ) -> Result<RevocationEffects, Refusal> {
        let found = self.shares.get(id).ok_or(Refusal::NotFound)?;
        if found.grantor != *ctx.subject() {
            return Err(Refusal::NotFound);
        }
        let need = Need {
            area: ctx.scope(),
            op: DelegatedOp::Share,
        };
        self.authorize_subject(ctx, Verb::RevokeShare, now_ms, need, policy, Mode::Protect)?;
        let found = self.shares.get_mut(id).ok_or(Refusal::NotFound)?;
        found.status = ShareStatus::Revoked;
        found.accepted.clear();
        found.revision += 1;
        Ok(RevocationEffects {
            grant: found.id.clone(),
            destination: found.destination,
            recipients: found.recipients.iter().cloned().collect(),
            lineage: found.source_lineage.clone(),
        })
    }

    /// The requesting person's own shares: granted by them, or naming them. Expired and revoked grants are left out.
    /// Never another person's grant, name or count.
    pub fn list_effective(
        &self,
        ctx: &AuthContext,
        now_ms: i64,
    ) -> Result<Vec<ShareSummary>, Refusal> {
        let (principal, person) = self.preflight(ctx, Verb::ListEffective, now_ms)?;
        if principal.person != person.id {
            return Err(Refusal::NotFound);
        }
        let mut rows = Vec::new();
        for share in self.shares.values() {
            if share.status == ShareStatus::Revoked || now_ms >= share.expires_at_ms {
                continue;
            }
            let side = if share.grantor == person.id {
                ShareSide::Grantor
            } else if share.recipients.contains(&person.id) {
                ShareSide::Recipient
            } else {
                continue;
            };
            rows.push(ShareSummary {
                grant: share.id.clone(),
                side,
                accepted: share.accepted.contains(&person.id),
                purpose: share.purpose.clone(),
                direction: share.direction,
                destination: share.destination,
                onward: share.onward,
                fields: share.fields.iter().cloned().collect(),
                expires_at_ms: share.expires_at_ms,
            });
        }
        Ok(rows)
    }

    /// Resolves the audience-bound view of a share for the viewer in the context. The viewer must be a named recipient
    /// (outbound) or the grantor (inbound), have accepted, and match the grant's destination, purpose, consent
    /// revision and revision. The result carries no source handle and no lineage. A viewer with no standing is told
    /// not-found; a former recipient is told why.
    pub fn resolve_shared_view(
        &self,
        ctx: &AuthContext,
        now_ms: i64,
        policy: &PeoplePolicy,
        id: &ShareId,
    ) -> Result<SharedView, Refusal> {
        let (principal, person) = self.preflight(ctx, Verb::ResolveSharedView, now_ms)?;
        if principal.person != person.id {
            return Err(Refusal::NotFound);
        }
        let share = self.shares.get(id).ok_or(Refusal::NotFound)?;
        let standing = match share.direction {
            Direction::Outbound => share.recipients.contains(&person.id),
            Direction::Inbound => share.grantor == person.id,
        };
        if !standing {
            return Err(Refusal::NotFound);
        }
        if share.status == ShareStatus::Revoked {
            return Err(denied(Denial::ConsentRevoked));
        }
        if now_ms >= share.expires_at_ms {
            return Err(denied(Denial::Expired));
        }
        let accepted = match share.direction {
            Direction::Outbound => share.accepted.contains(&person.id),
            Direction::Inbound => !share.accepted.is_empty(),
        };
        if !accepted || ctx.consent_revision() != share.consent_revision {
            return Err(denied(Denial::ConsentRevoked));
        }
        if ctx.grant_revision() != share.revision {
            return Err(denied(Denial::StaleRevision));
        }
        if ctx.destination() != share.destination.as_destination()
            || *ctx.purpose() != share.purpose
        {
            return Err(denied(Denial::DestinationDenied));
        }
        let grantor_live = self
            .persons
            .get(&share.grantor)
            .is_some_and(|p| p.state == crate::records::PersonState::Active);
        let delegations_live = share.via_delegations.iter().all(|d| {
            self.delegations.get(d).is_some_and(|d| {
                matches!(
                    d.status,
                    DelegationStatus::Active | DelegationStatus::Contested
                )
            })
        });
        let household_live = match share.household.as_ref() {
            Some(household) => self
                .households
                .get(household)
                .is_some_and(|h| h.members.contains_key(&person.id)),
            None => true,
        };
        if !grantor_live || !delegations_live || !household_live {
            return Err(denied(Denial::ConsentRevoked));
        }
        if share
            .fields
            .iter()
            .any(|f| !policy.profile.allows(f.area.floor()))
        {
            return Err(denied(Denial::SwitchOff));
        }
        Ok(SharedView {
            grant: share.id.clone(),
            fields: share.fields.iter().cloned().collect(),
            purpose: share.purpose.clone(),
            expires_at_ms: share.expires_at_ms,
            revision: share.revision,
        })
    }
}
