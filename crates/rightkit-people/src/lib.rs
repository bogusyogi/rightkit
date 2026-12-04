//! People and households (PPL-1): person, human principal, household, membership, delegation, emergency-access and
//! share-grant records, the authentication context every read and write takes, and the checks that decide them.
//!
//! Pure logic and plain values. No network, no model calls, no clock reads, no files: the host supplies the time and
//! the storage. The package name lives in `Cargo.toml` and nowhere else; [`NAME`] reads it back.
//!
//! Relation to `rightkit-profile`: this crate stores no profile value and no second fact store. It reuses that crate's
//! [`rightkit_profile::Area`] as the domain of a delegation, emergency record, scope and share field, its sensitivity
//! floor ([`rightkit_profile::Area::floor`]) and its [`rightkit_profile::Switches`]: a domain whose switch is off
//! cannot be delegated, shared or resolved here. Values live in Membrane's partitions (MEM-2): each sensitive domain
//! has its own key and its own index (C57), and a view of two domains is two separate views. This crate holds the
//! ids, dates, revisions and switches that say who may do what for whom, and nothing else.
//!
//! Privacy and authorisation rules the types carry:
//!
//! * Every call takes an [`AuthContext`] the host builds from the authenticated transport; it cannot be deserialised,
//!   so a person id or scope inside a model's arguments never becomes one. The subject of a call is the context's.
//! * Deny wins. A caller with no standing for a subject, record or grant gets [`Refusal::NotFound`], the same answer
//!   for missing, not-theirs and denied. A typed reason ([`Denial`]) reaches only a caller who already has standing.
//! * Every verb is marked human-only, model-tool or internal ([`Verb::exposure`]); none is a model tool, and a
//!   compile-time assertion refuses a human-only verb in a model-tool list.
//! * No record prints its fields in `Debug`; ids print as `(..)`; no error or refusal carries a value or an id; no
//!   record has a name, handle, amount or clinical field.
//! * A household is not a superuser ([`HouseholdRole::can`]); membership never implies a delegation.

mod authz;
pub mod context;
mod delegation;
mod household;
pub mod ids;
pub mod records;
pub mod refusal;
mod share;
pub mod surface;

pub use context::{AuthContext, ContextParts, Destination};
pub use delegation::{DelegationDraft, EmergencyDraft, ManagedDraft};
pub use ids::{
    DelegationId, EmergencyId, EvidenceId, FieldKey, HouseholdId, IdError, NamespaceId, PersonId,
    PolicyRef, PrincipalId, Purpose, ShareId, SourceId,
};
pub use records::{
    DelegatedOp, Delegation, DelegationKind, DelegationStatus, DependentPolicy, Direction,
    EmergencyAccess, Household, HouseholdPower, HouseholdRole, InviteAcceptance, Membership,
    OnwardSharing, PeoplePolicy, PeopleState, Person, PersonKind, PersonState, Principal,
    RevocationEffects, ShareDestination, ShareField, ShareGrant, ShareSide, ShareStatus,
    ShareSummary, SharedView, SourceLineage,
};
pub use refusal::{Denial, Refusal};
pub use share::{ShareDraft, MAX_FIELDS, MAX_LINEAGE, MAX_RECIPIENTS};
pub use surface::{model_tool_verbs, Exposure, Verb, MODEL_TOOL_VERBS};

/// The package name, from `Cargo.toml`.
pub const NAME: &str = env!("CARGO_PKG_NAME");
