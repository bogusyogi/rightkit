//! Invites. An invite is a short-lived, single-use challenge bound to the verified recipient and accepted on the
//! recipient's own authenticated surface. The host holds the secret and stores only a one-way [`Commitment`] here.
//! Accepting does not join the owner's circle and creates no key: it records that this person said yes, and an owner
//! then adds them as a plain member. Every failure answers [`Refusal::NotFound`], so a caller cannot tell a wrong
//! challenge from a missing, expired, used, withdrawn or someone else's.

use crate::context::AuthContext;
use crate::ids::{Commitment, HouseholdId, InviteId, PersonId, RecipientBinding};
use crate::records::{HouseholdRole, InviteAcceptance, PeopleState, PersonKind};
use crate::refusal::{Denial, Refusal};
use crate::surface::Verb;
use serde::{Deserialize, Serialize};

/// The longest an invite lives, in milliseconds (24 hours).
pub const MAX_INVITE_LIFETIME_MS: i64 = 86_400_000;
/// Wrong commitments for the right recipient before the invite is burned.
pub const MAX_FAILED_ATTEMPTS: u8 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InviteState {
    Pending,
    Accepted,
    Joined,
    Withdrawn,
    Burned,
}

/// A stored invite: ids, a commitment and dates. No address, name or secret.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Invite {
    pub id: InviteId,
    pub household: HouseholdId,
    pub inviter: PersonId,
    pub recipient: RecipientBinding,
    pub commitment: Commitment,
    pub issued_at_ms: i64,
    pub expires_at_ms: i64,
    pub failed_attempts: u8,
    pub accepted_by: Option<PersonId>,
    pub state: InviteState,
}

/// An invite as asked for. The inviter is the context's subject, never a field here.
pub struct InviteDraft {
    pub id: InviteId,
    pub household: HouseholdId,
    pub recipient: RecipientBinding,
    pub commitment: Commitment,
    pub expires_at_ms: i64,
}

/// What the recipient's own surface presented: the verified recipient it authenticated, and the commitment the host
/// recomputed from what the recipient entered.
pub struct Presented {
    pub recipient: RecipientBinding,
    pub commitment: Commitment,
}

crate::ids::redacted_debug!(Invite, InviteDraft, Presented);

fn denied(denial: Denial) -> Refusal {
    Refusal::Denied(denial)
}

impl PeopleState {
    /// An owner of the household issues an invite. The invite lives at most [`MAX_INVITE_LIFETIME_MS`].
    pub fn invite(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        draft: InviteDraft,
    ) -> Result<InviteId, Refusal> {
        self.household_power(
            ctx,
            Verb::Invite,
            now_ms,
            &draft.household,
            crate::records::HouseholdPower::AddMember,
        )?;
        let sound = draft.expires_at_ms > now_ms
            && draft.expires_at_ms - now_ms <= MAX_INVITE_LIFETIME_MS
            && !self.invites.contains_key(&draft.id);
        if !sound {
            return Err(denied(Denial::Invalid));
        }
        let id = draft.id.clone();
        self.invites.insert(
            id.clone(),
            Invite {
                id: draft.id,
                household: draft.household,
                inviter: ctx.subject().clone(),
                recipient: draft.recipient,
                commitment: draft.commitment,
                issued_at_ms: now_ms,
                expires_at_ms: draft.expires_at_ms,
                failed_attempts: 0,
                accepted_by: None,
                state: InviteState::Pending,
            },
        );
        Ok(id)
    }

    /// The invited adult accepts, as themself, on their own authenticated surface. Single use: a second accept fails.
    /// The verified recipient must match the one the invite was bound to, and the commitment must match in constant
    /// time. Five wrong commitments from the bound recipient burn the invite; a wrong recipient changes nothing.
    pub fn accept_invite(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        id: &InviteId,
        presented: &Presented,
    ) -> Result<InviteAcceptance, Refusal> {
        let principal = self.preflight_actor(ctx, Verb::Accept, now_ms)?;
        let me = principal.person.clone();
        let adult = self
            .persons
            .get(&me)
            .is_some_and(|p| p.kind == PersonKind::Adult);
        if me != *ctx.subject() || !adult {
            return Err(Refusal::NotFound);
        }
        let invite = self.invites.get(id).ok_or(Refusal::NotFound)?;
        let live = invite.state == InviteState::Pending
            && now_ms >= invite.issued_at_ms
            && now_ms < invite.expires_at_ms
            && invite.inviter != me;
        if !live || invite.recipient != presented.recipient {
            return Err(Refusal::NotFound);
        }
        let inviter_owns = self
            .households
            .get(&invite.household)
            .and_then(|h| h.members.get(&invite.inviter))
            .is_some_and(|m| m.role == HouseholdRole::Owner);
        let household = invite.household.clone();
        let matched = invite.commitment.matches(&presented.commitment);
        let invite = self.invites.get_mut(id).ok_or(Refusal::NotFound)?;
        if !matched {
            invite.failed_attempts = invite.failed_attempts.saturating_add(1);
            if invite.failed_attempts >= MAX_FAILED_ATTEMPTS {
                invite.state = InviteState::Burned;
            }
            return Err(Refusal::NotFound);
        }
        if !inviter_owns {
            return Err(Refusal::NotFound);
        }
        invite.state = InviteState::Accepted;
        invite.accepted_by = Some(me.clone());
        Ok(InviteAcceptance {
            household,
            person: me,
            accepted_at_ms: now_ms,
        })
    }

    /// An owner adds the person who accepted this invite as a plain member. Uses the owner's own context for
    /// [`Verb::AddMember`]; the recipient's keys are not touched and no circle is joined.
    pub fn join_invited(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        id: &InviteId,
    ) -> Result<(), Refusal> {
        let invite = self.invites.get(id).ok_or(Refusal::NotFound)?;
        let (household, accepted_by, state) = (
            invite.household.clone(),
            invite.accepted_by.clone(),
            invite.state,
        );
        let person = match (state, accepted_by) {
            (InviteState::Accepted, Some(person)) => person,
            _ => return Err(Refusal::NotFound),
        };
        let acceptance = InviteAcceptance {
            household: household.clone(),
            person,
            accepted_at_ms: invite.issued_at_ms,
        };
        self.add_member(ctx, now_ms, &household, &acceptance)?;
        if let Some(invite) = self.invites.get_mut(id) {
            invite.state = InviteState::Joined;
        }
        Ok(())
    }

    /// An owner withdraws a pending or accepted invite.
    pub fn withdraw_invite(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        id: &InviteId,
    ) -> Result<(), Refusal> {
        let household = self
            .invites
            .get(id)
            .map(|i| i.household.clone())
            .ok_or(Refusal::NotFound)?;
        self.household_power(
            ctx,
            Verb::WithdrawInvite,
            now_ms,
            &household,
            crate::records::HouseholdPower::AddMember,
        )?;
        if let Some(invite) = self.invites.get_mut(id) {
            if matches!(invite.state, InviteState::Pending | InviteState::Accepted) {
                invite.state = InviteState::Withdrawn;
            }
        }
        Ok(())
    }
}
