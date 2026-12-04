//! The records. They hold ids, dates, revisions and switches: no person name, no account handle, no health value, no
//! amount. A person's display name and every profile value live in Membrane's partitions (see the crate docs); this
//! crate keeps only who may do what for whom. None derives `Debug` over its fields.

use crate::context::Destination;
use crate::custody::KeyRecord;
use crate::ids::{
    redacted_debug, DelegationId, EmergencyId, EvidenceId, FieldKey, HouseholdId, InviteId, KeyId,
    NamespaceId, PersonId, PolicyRef, PrincipalId, Purpose, ShareId, SourceId,
};
use crate::invite::Invite;
use crate::notice::{Notice, Purge};
use rightkit_profile::{Area, Switches};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// An adult enrols themself; a dependent exists only under verified authority (C59).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonKind {
    Adult,
    ManagedDependent,
}

/// Profile capture settings a new person starts with. Every one is off; the host enforces these values, and a
/// managed dependent's stay off until specific lawful authority is proven.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProfileDefaults {
    pub ambient_capture: bool,
    pub trading: bool,
    pub marketing_profiling: bool,
}

impl PersonKind {
    /// The defaults a profile of this kind starts with: no ambient capture, no trading, no marketing profiling.
    pub const fn profile_defaults(self) -> ProfileDefaults {
        ProfileDefaults {
            ambient_capture: false,
            trading: false,
            marketing_profiling: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonState {
    Active,
    Archived,
}

/// The registry row of a person: identity and namespace linkage, lifecycle and consent metadata only.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub id: PersonId,
    pub namespace: NamespaceId,
    pub kind: PersonKind,
    pub state: PersonState,
    pub created_at_ms: i64,
    pub consent_revision: u64,
}

/// An authenticated human principal, bound to one person.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Principal {
    pub id: PrincipalId,
    pub person: PersonId,
    pub revoked: bool,
}

/// What a household role may do. There is no variant for reading another adult's records, recovering their keys or a
/// household-wide recovery secret: no role can be given a power the type cannot express (C58).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HouseholdPower {
    AddMember,
    RemoveMember,
    ManageSharedObjects,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HouseholdRole {
    Owner,
    Member,
}

impl HouseholdRole {
    /// An owner adds and removes members and manages shared objects; a member does none of these. Neither reads a
    /// member's records, and neither implies a delegation.
    pub const fn can(self, power: HouseholdPower) -> bool {
        match (self, power) {
            (HouseholdRole::Owner, HouseholdPower::AddMember)
            | (HouseholdRole::Owner, HouseholdPower::RemoveMember)
            | (HouseholdRole::Owner, HouseholdPower::ManageSharedObjects) => true,
            (HouseholdRole::Member, _) => false,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Membership {
    pub role: HouseholdRole,
    pub joined_at_ms: i64,
}

/// A household: an explicit collaborative space with its own namespace for shared assets. It is not a superuser.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Household {
    pub id: HouseholdId,
    pub namespace: NamespaceId,
    pub members: BTreeMap<PersonId, Membership>,
}

/// The proof an invited adult accepted, built by the host from the recipient's own authenticated surface (the invite
/// challenge itself is PPL-2's).
pub struct InviteAcceptance {
    pub household: HouseholdId,
    pub person: PersonId,
    pub accepted_at_ms: i64,
}

/// A caregiver acts within what is listed; a legal guardian holds verified legal authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegationKind {
    Caregiver,
    LegalGuardian,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegatedOp {
    Read,
    Propose,
    Share,
    Effect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegationStatus {
    Active,
    /// Authority is disputed: new shares and effects are frozen until the delegation is revoked.
    Contested,
    Revoked,
    /// Handed over or withdrawn: no longer usable, kept as history.
    Frozen,
}

/// What a delegate may do for a subject. Household membership never implies one.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Delegation {
    pub id: DelegationId,
    pub subject: PersonId,
    pub delegate: PrincipalId,
    pub kind: DelegationKind,
    pub domains: BTreeSet<Area>,
    pub operations: BTreeSet<DelegatedOp>,
    pub evidence: EvidenceId,
    pub effective_from_ms: i64,
    pub expires_at_ms: i64,
    /// After this date the delegation is not used until it is verified again.
    pub review_by_ms: i64,
    /// Specific lawful authority for restricted records of a managed dependent; none by default.
    #[serde(default)]
    pub lawful_authority: Option<EvidenceId>,
    pub status: DelegationStatus,
    pub revision: u64,
}

/// Emergency access: a separate, narrow, expiring record. Off by default. Read only; never a master key.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmergencyAccess {
    pub id: EmergencyId,
    pub subject: PersonId,
    pub holder: PrincipalId,
    pub domains: BTreeSet<Area>,
    pub evidence: EvidenceId,
    pub legal_review: EvidenceId,
    pub effective_from_ms: i64,
    pub expires_at_ms: i64,
    pub active: bool,
    pub revision: u64,
}

/// A field a share names: an area and a registry selector. Never a value.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ShareField {
    pub area: Area,
    pub key: FieldKey,
}

/// Which way the shared data flows, relative to the grantor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// The grantor's data goes to the recipients.
    Outbound,
    /// The grantor asks the recipients for theirs.
    Inbound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareDestination {
    BrokeredView,
    DerivedRecord,
    HouseholdShared,
}

impl ShareDestination {
    pub const fn as_destination(self) -> Destination {
        match self {
            ShareDestination::BrokeredView => Destination::BrokeredView,
            ShareDestination::DerivedRecord => Destination::DerivedRecord,
            ShareDestination::HouseholdShared => Destination::HouseholdShared,
        }
    }
}

/// Whether a recipient may pass the shared fields on. Default denied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnwardSharing {
    Denied,
    Allowed,
}

/// Where a share's data came from, for revocation and purge. Held by the grantor's side only.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceLineage {
    pub source: SourceId,
    pub revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareStatus {
    Proposed,
    Active,
    Revoked,
}

/// A grant of named fields to named recipients for a purpose until an expiry.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareGrant {
    pub id: ShareId,
    pub grantor: PersonId,
    pub recipients: BTreeSet<PersonId>,
    pub accepted: BTreeSet<PersonId>,
    pub fields: BTreeSet<ShareField>,
    pub purpose: Purpose,
    pub direction: Direction,
    pub destination: ShareDestination,
    pub household: Option<HouseholdId>,
    pub onward: OnwardSharing,
    pub source_lineage: Vec<SourceLineage>,
    /// Delegations the grantor's side acted under; the share stops being effective if one is revoked or frozen.
    pub via_delegations: BTreeSet<DelegationId>,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
    pub consent_revision: u64,
    pub revision: u64,
    pub status: ShareStatus,
}

/// What a recipient receives: the grant, the fields, the purpose and the expiry. No source handle, no lineage, no
/// grantor-side delegation, no other recipient.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedView {
    pub grant: ShareId,
    pub fields: Vec<ShareField>,
    pub purpose: Purpose,
    pub expires_at_ms: i64,
    pub revision: u64,
}

/// Which side of a share the requesting person is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareSide {
    Grantor,
    Recipient,
}

/// One row of a person's own share list.
#[derive(Clone, PartialEq, Eq)]
pub struct ShareSummary {
    pub grant: ShareId,
    pub side: ShareSide,
    pub accepted: bool,
    pub purpose: Purpose,
    pub direction: Direction,
    pub destination: ShareDestination,
    pub onward: OnwardSharing,
    pub fields: Vec<ShareField>,
    pub expires_at_ms: i64,
}

/// Everything the host must purge when a share is revoked: derived copies, summaries, caches, device leases and
/// pending effects for these recipients and lineage, with MEM-2 tombstones. Transmitted data cannot be recalled.
#[derive(Clone, PartialEq, Eq)]
pub struct RevocationEffects {
    pub grant: ShareId,
    pub destination: ShareDestination,
    pub recipients: Vec<PersonId>,
    pub lineage: Vec<SourceLineage>,
    /// Every class of thing the host must remove for these recipients and lineage.
    pub purge: &'static [Purge],
    /// What the screen must say.
    pub notices: &'static [Notice],
}

impl RevocationEffects {
    pub(crate) fn for_share(share: &ShareGrant) -> Self {
        Self {
            grant: share.id.clone(),
            destination: share.destination,
            recipients: share.recipients.iter().cloned().collect(),
            lineage: share.source_lineage.clone(),
            purge: Purge::ALL,
            notices: &[Notice::Unrecallable],
        }
    }
}

/// Dependents (C59): an age policy and a jurisdiction policy the owner supplies, and a switch. All off by default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DependentPolicy {
    pub enabled: bool,
    pub age_policy: Option<PolicyRef>,
    pub jurisdiction_policy: Option<PolicyRef>,
}

impl DependentPolicy {
    /// True only when the switch is on and both policies are supplied.
    pub fn is_ready(&self) -> bool {
        self.enabled && self.age_policy.is_some() && self.jurisdiction_policy.is_some()
    }
}

/// The host's settings this crate reads. Everything is off by default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeoplePolicy {
    /// rightkit-profile's health and money switches: a domain whose switch is off is unreachable here.
    pub profile: Switches,
    pub dependents: DependentPolicy,
    pub emergency_access: bool,
}

/// All the people-registry records. The host stores them; this crate keeps no file and no second fact store.
#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeopleState {
    pub persons: BTreeMap<PersonId, Person>,
    pub principals: BTreeMap<PrincipalId, Principal>,
    pub households: BTreeMap<HouseholdId, Household>,
    pub delegations: BTreeMap<DelegationId, Delegation>,
    pub emergencies: BTreeMap<EmergencyId, EmergencyAccess>,
    pub shares: BTreeMap<ShareId, ShareGrant>,
    #[serde(default)]
    pub invites: BTreeMap<InviteId, Invite>,
    #[serde(default)]
    pub keys: BTreeMap<KeyId, KeyRecord>,
}

redacted_debug!(
    Person,
    Principal,
    Membership,
    Household,
    InviteAcceptance,
    Delegation,
    EmergencyAccess,
    ShareField,
    SourceLineage,
    ShareGrant,
    SharedView,
    ShareSummary,
    RevocationEffects,
    PeopleState,
);
