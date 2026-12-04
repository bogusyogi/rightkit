//! Households (C58). A household is not a superuser: an owner adds and removes members and manages shared objects,
//! nothing more. Membership grants no read of another adult's records, no recovery of their keys and no delegation.
//! Every household call fails as not-found for a caller who is not a member, whether or not the household exists.

use crate::context::AuthContext;
use crate::ids::{HouseholdId, PersonId};
use crate::records::{
    Household, HouseholdPower, HouseholdRole, InviteAcceptance, Membership, PeopleState,
    PersonState, ShareDestination, ShareStatus,
};
use crate::refusal::{Denial, Refusal};
use crate::surface::Verb;

fn denied(denial: Denial) -> Refusal {
    Refusal::Denied(denial)
}

impl Household {
    fn owner_count(&self) -> usize {
        self.members
            .values()
            .filter(|m| m.role == HouseholdRole::Owner)
            .count()
    }
}

impl PeopleState {
    /// Checks that the actor, acting as themself, is a member of `household` whose role allows `power`.
    pub(crate) fn household_power(
        &self,
        ctx: &AuthContext,
        verb: Verb,
        now_ms: i64,
        household: &HouseholdId,
        power: HouseholdPower,
    ) -> Result<(), Refusal> {
        let principal = self.preflight_actor(ctx, verb, now_ms)?;
        let found = self.households.get(household).ok_or(Refusal::NotFound)?;
        if found.namespace != *ctx.namespace() || principal.person != *ctx.subject() {
            return Err(Refusal::NotFound);
        }
        let membership = found
            .members
            .get(&principal.person)
            .ok_or(Refusal::NotFound)?;
        if membership.role.can(power) {
            Ok(())
        } else {
            Err(denied(Denial::RoleRequired))
        }
    }

    /// Creates a household in the context's namespace, with the actor as its owner. The namespace must be new: a
    /// household shares no namespace with a person or another household.
    pub fn create_household(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        household: HouseholdId,
    ) -> Result<(), Refusal> {
        let principal = self.preflight_actor(ctx, Verb::CreateHousehold, now_ms)?;
        if principal.person != *ctx.subject() {
            return Err(Refusal::NotFound);
        }
        let owner = principal.person.clone();
        let namespace = ctx.namespace().clone();
        let taken = self.persons.values().any(|p| p.namespace == namespace)
            || self.households.values().any(|h| h.namespace == namespace)
            || self.households.contains_key(&household);
        if taken {
            return Err(denied(Denial::Invalid));
        }
        let mut members = std::collections::BTreeMap::new();
        members.insert(
            owner,
            Membership {
                role: HouseholdRole::Owner,
                joined_at_ms: now_ms,
            },
        );
        self.households.insert(
            household.clone(),
            Household {
                id: household,
                namespace,
                members,
            },
        );
        Ok(())
    }

    /// Adds a member who accepted on their own authenticated surface. Idempotent. An owner cannot add anyone who has
    /// not accepted, and adding grants the new member a plain member role.
    pub fn add_member(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        household: &HouseholdId,
        acceptance: &InviteAcceptance,
    ) -> Result<(), Refusal> {
        self.household_power(
            ctx,
            Verb::AddMember,
            now_ms,
            household,
            HouseholdPower::AddMember,
        )?;
        if acceptance.household != *household || acceptance.accepted_at_ms > now_ms {
            return Err(denied(Denial::Invalid));
        }
        let active = self
            .persons
            .get(&acceptance.person)
            .is_some_and(|p| p.state == PersonState::Active);
        if !active {
            return Err(denied(Denial::Invalid));
        }
        let found = self
            .households
            .get_mut(household)
            .ok_or(Refusal::NotFound)?;
        found
            .members
            .entry(acceptance.person.clone())
            .or_insert(Membership {
                role: HouseholdRole::Member,
                joined_at_ms: now_ms,
            });
        Ok(())
    }

    /// An owner removes a member. The last owner cannot be removed while others remain. The member's private profile
    /// and keys are untouched; shares that ran through this household stop.
    pub fn remove_member(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        household: &HouseholdId,
        member: &PersonId,
    ) -> Result<(), Refusal> {
        self.household_power(
            ctx,
            Verb::RemoveMember,
            now_ms,
            household,
            HouseholdPower::RemoveMember,
        )?;
        self.detach(household, member)
    }

    /// A member leaves. The last owner cannot leave while others remain.
    pub fn leave_household(
        &mut self,
        ctx: &AuthContext,
        now_ms: i64,
        household: &HouseholdId,
    ) -> Result<(), Refusal> {
        let principal = self.preflight_actor(ctx, Verb::LeaveHousehold, now_ms)?;
        if principal.person != *ctx.subject() {
            return Err(Refusal::NotFound);
        }
        let person = principal.person.clone();
        let found = self.households.get(household).ok_or(Refusal::NotFound)?;
        if found.namespace != *ctx.namespace() || !found.members.contains_key(&person) {
            return Err(Refusal::NotFound);
        }
        self.detach(household, &person)
    }

    /// Whether the actor may manage the household's shared objects. The host does the managing; this only decides.
    pub fn may_manage_shared_objects(
        &self,
        ctx: &AuthContext,
        now_ms: i64,
        household: &HouseholdId,
    ) -> Result<(), Refusal> {
        self.household_power(
            ctx,
            Verb::ManageSharedObject,
            now_ms,
            household,
            HouseholdPower::ManageSharedObjects,
        )
    }

    fn detach(&mut self, household: &HouseholdId, member: &PersonId) -> Result<(), Refusal> {
        let found = self
            .households
            .get_mut(household)
            .ok_or(Refusal::NotFound)?;
        let Some(membership) = found.members.get(member) else {
            return Ok(());
        };
        if membership.role == HouseholdRole::Owner
            && found.owner_count() == 1
            && found.members.len() > 1
        {
            return Err(denied(Denial::RoleRequired));
        }
        found.members.remove(member);
        let empty = found.members.is_empty();
        if empty {
            self.households.remove(household);
        }
        for share in self.shares.values_mut() {
            if share.household.as_ref() != Some(household)
                || share.destination != ShareDestination::HouseholdShared
            {
                continue;
            }
            if share.grantor == *member {
                if share.status != ShareStatus::Revoked {
                    share.status = ShareStatus::Revoked;
                    share.accepted.clear();
                    share.revision += 1;
                }
            } else {
                share.recipients.remove(member);
                share.accepted.remove(member);
            }
        }
        Ok(())
    }
}
