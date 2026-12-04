//! Leaving a household and handing a dependent over. Leaving keeps the person's private profile and keys: nothing here
//! touches either. A hand-over ends the guardian's access: their delegations freeze, their grants, sessions and caches
//! are named for the host to drop, the affected keys are marked for rotation and unshared data becomes inaccessible to
//! them. No guardian retention is kept, and a restricted record stays refused until specific lawful authority is proven
//! (see [`crate::Delegation::lawful_authority`]).

use crate::context::AuthContext;
use crate::ids::{DelegationId, HouseholdId, KeyId, PrincipalId};
use crate::notice::Notice;
use crate::records::{
    DelegationStatus, PeopleState, RevocationEffects, ShareDestination, ShareStatus,
};
use crate::refusal::Refusal;
use rightkit_profile::Area;
use std::collections::BTreeSet;

/// What the host must do after a hand-over.
pub struct HandoverEffects {
    /// Domains whose keys rotate.
    pub domains: Vec<Area>,
    /// Keys now marked for rotation; each is retired when its replacement is registered.
    pub keys: Vec<KeyId>,
    /// Delegations that froze.
    pub frozen_delegations: Vec<DelegationId>,
    /// The delegates whose sessions, grants and caches for this subject the host must drop.
    pub drop_access_for: Vec<PrincipalId>,
    /// What the screen must say.
    pub notices: &'static [Notice],
}

/// What the host must do after a person leaves a household.
pub struct LeaveEffects {
    /// The person's own household shares, now revoked: purge each. Recipients' side was removed from the rest.
    pub revoked: Vec<RevocationEffects>,
    /// What the screen must say.
    pub notices: &'static [Notice],
}

crate::ids::redacted_debug!(HandoverEffects, LeaveEffects);

impl PeopleState {
    /// Hands control over (maturity, change of legal authority, withdrawal). Callable by the subject or a live legal
    /// guardian ([`Self::transfer_control`] decides). Freezes every live delegation and emergency record for the
    /// subject, marks the keys of the affected domains for rotation and names whom the host must cut off.
    pub fn hand_over(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
    ) -> Result<HandoverEffects, Refusal> {
        let subject = ctx.subject().clone();
        let live: Vec<(DelegationId, PrincipalId)> = self
            .delegations
            .values()
            .filter(|d| {
                d.subject == subject
                    && matches!(
                        d.status,
                        DelegationStatus::Active | DelegationStatus::Contested
                    )
            })
            .map(|d| (d.id.clone(), d.delegate.clone()))
            .collect();
        let domains = self.transfer_control(ctx, now_ms)?;
        let keys = self.mark_rotating(&subject, &domains);
        let drop_access_for: BTreeSet<PrincipalId> = live.iter().map(|(_, p)| p.clone()).collect();
        Ok(HandoverEffects {
            domains,
            keys,
            frozen_delegations: live.into_iter().map(|(d, _)| d).collect(),
            drop_access_for: drop_access_for.into_iter().collect(),
            notices: &[Notice::Unrecallable, Notice::RecoveryPerPerson],
        })
    }

    /// A member leaves, keeping their private profile and keys. Their shares into the household are revoked and
    /// returned for purge; a share naming them as recipient loses them.
    pub fn leave_with_effects(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        household: &HouseholdId,
    ) -> Result<LeaveEffects, Refusal> {
        let member = ctx.subject().clone();
        let revoked: Vec<RevocationEffects> = self
            .shares
            .values()
            .filter(|s| {
                s.household.as_ref() == Some(household)
                    && s.destination == ShareDestination::HouseholdShared
                    && s.grantor == member
                    && s.status != ShareStatus::Revoked
            })
            .map(RevocationEffects::for_share)
            .collect();
        self.leave_household(ctx, now_ms, household)?;
        Ok(LeaveEffects {
            revoked,
            notices: &[Notice::Unrecallable],
        })
    }
}
