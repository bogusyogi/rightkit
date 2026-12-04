//! Health records (Prana DOM-1) and the read side of the health port.
//!
//! Typed records: medication, allergy, condition, lab result, observation and visit. Every record carries a
//! [`Meta`]: namespace, person id, domain scope, source id and revision, evidence id, effective interval,
//! status, provenance, verification and retention. Allergy, condition and medication values are a
//! [`Presence`]: unknown, none reported or reported. A clinician's order and the person's reported use are
//! separate fields. Nothing here diagnoses, prescribes or advises (C56): the types hold what a source said.
//!
//! Reads take an [`AuthContext`] the host builds from the authenticated transport, never a person id or a
//! scope from a model's arguments. [`select`] is the one place a read is decided: deny wins, and a refusal
//! for an unauthorised subject is the same [`HealthError::NotFound`] as a missing one. A model caller (or any
//! caller whose destination is a model route) gets [`Fact`]s, never the record.
//!
//! Boundaries. This crate keeps no store: values live only in the health partition the Membrane keys
//! separately (C57), and it opens no file or database. It reuses `rightkit-profile`'s [`Switches`] and the
//! Health area's sensitivity floor and keeps no second switch or fact store. It shares no type, key or index
//! with the ledger crate; a composite view of both is a separate named type with a composite-task grant that
//! neither crate defines. A household is not a superuser (C58): the context names one subject person, and
//! nothing here grants a role, an owner or an administrator any wider read.
//!
//! Beyond reads (DOM-2). [`Timeline`] and [`confirmed_medications`] (the medication list as the person
//! confirmed it) take full replies only; [`trend()`] computes a fixed, unit-bearing summary; [`PacketBuilder`]
//! prepares a visit packet that leaves only through a [`ShareGrant`]; [`Reminder`] is a responsibility whose
//! notification is generic while locked; [`urgent_care_guidance`] needs nothing and waits on nothing;
//! [`extract_lab_text`], [`bind_labs`] and [`enter_medication`] take intake from a file or the person;
//! [`erase()`] asks the Membrane's purge to remove a record and everything derived and returns a [`Tombstone`];
//! [`select_audited`] returns the content-free [`AuditRow`] for each read; and [`decide`] and
//! [`choose_route`] are the single egress gate to a model route, default deny. Every [`Action`] is human-only.
//!
//! Connected sources (DOM-4). [`Link`] binds a clinical source, reached through SMART on FHIR, to one namespace
//! and one subject person, read-only: [`read_only_scopes`] refuses any write, wildcard, user or system scope.
//! Secrets are [`VaultRef`]s; a [`Secret`] is read from the [`Vault`] at the moment of a call and dropped, and
//! a [`HostedDeclaration`] names any hosted component that holds one and what it can see. [`Link::plan_sync`]
//! decides a batch (the FHIR patient maps to the person only through the [`PatientRef`] the person recorded)
//! and [`publish_sync`] commits records, removals, cursor and revision together. [`Link::verify_webhook`]
//! checks a signature before anything else happens. [`Link::disconnect`] revokes locally and at the provider
//! and returns a [`PurgeOffer`]. Every [`ConnectAction`] is human-only or internal; none is a model tool.
//!
//! Privacy. No type derives `Debug` over a value: every record, id, date and quantity prints as a fixed
//! placeholder, and every error is a fixed string. Records implement `Serialize` for the partition; nothing
//! in this crate writes one to a log, a trace or a payload.

mod access;
mod action;
mod audit;
mod connect;
mod egress;
mod erase;
mod feed;
mod intake;
mod meta;
mod packet;
mod port;
mod record;
mod reminder;
mod text;
mod timeline;
mod trend;
mod webhook;

pub use access::{authorise, AuthContext, Caller, Denial, Destination, Exposure, Verb, Visibility};
pub use action::{authorise_action, Action};
pub use audit::{select_audited, AuditOperation, AuditOutcome, AuditRow};
pub use connect::{
    authorise_connect, read_only_scopes, ConnectAction, ConnectAuditRow, ConnectError,
    ConnectOutcome, Credential, Cursor, Disconnected, ExternalId, HostedComponent,
    HostedDeclaration, HostedSees, Link, LinkRequest, LinkState, ProviderRevoke, PurgeOffer,
    PurgeSource, RevokeAccess, RevokeFailed, Secret, SecretKind, SourcePurgePlan, SourceTombstone,
    StepOutcome, Vault, VaultUnavailable,
};
pub use egress::{
    choose_route, decide, vector_index, EgressSwitch, EgressTerms, IndexQualification, Refusal,
    RouteKind, RouteUse,
};
pub use erase::{erase, ErasePlan, EraseTarget, Purge, PurgeFailed, Tombstone};
pub use feed::{
    publish_sync, CommitFailed, HeldRecords, Incoming, PatientRef, Removal, SyncBatch, SyncCommit,
    SyncCounts, SyncPlan, SyncReceipt, SyncStore, Upsert, MAX_BATCH_RECORDS,
};
pub use intake::{
    bind_labs, enter_medication, extract_lab_text, Binding, Bound, Extraction, LabBinding,
    LabCandidate, MedicationEntry, SourceDisposition, MAX_CANDIDATES, MAX_IMPORT_BYTES,
};
pub use meta::{
    Interval, Meta, Provenance, Retention, RetentionClass, Scope, Status, Verification,
};
pub use packet::{PacketBuilder, PacketItem, ShareGrant, VisitPacket};
pub use port::{is_visible, select, Fact, HealthRead, Record, Reply};
pub use record::{
    Allergy, AllergyDetail, ClinicianOrder, Condition, ConditionDetail, LabResult, Medication,
    MedicationDetail, Observation, Presence, PresenceKind, ReportedUse, Severity, TakingState,
    Visit, VisitKind,
};
pub use reminder::{
    urgent_care_guidance, Lock, Payload, Reminder, ReminderSpec, UrgentGuidance, GENERIC_BODY,
    GENERIC_TITLE,
};
pub use rightkit_profile::{Area, Sensitivity, Switches};
pub use text::{
    ActorId, AgentId, EvidenceId, IsoDate, Namespace, PersonId, ProviderId, Purpose, Quantity,
    RecipientId, SourceId, Text, VaultRef,
};
pub use timeline::{
    confirmed_medications, MedicationLine, MedicationList, Timeline, TimelineEntry,
};
pub use trend::{trend, Direction, Measured, Trend};
pub use webhook::{
    HmacSha256Scheme, VerifiedWebhook, WebhookDelivery, WebhookScheme, MAX_WEBHOOK_BYTES,
    MAX_WEBHOOK_SKEW_MS,
};

use std::fmt;

/// The package name, from `Cargo.toml`.
pub const NAME: &str = env!("CARGO_PKG_NAME");
/// The partition the Membrane keys for this domain. The ledger crate names a different one.
pub const PARTITION: &str = "health";
/// The index of that partition. No other crate's records are indexed here.
pub const INDEX: &str = "health.index";
/// Schema version of every record in this crate.
pub const SCHEMA_VERSION: u32 = 1;

/// Why a value or a read was refused. No variant carries a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthError {
    /// An id is empty, too long, or holds a character outside `a-z 0-9 . _ : -`.
    BadId,
    /// A text is empty, too long, or holds a control character.
    BadText,
    /// A date is not a real `YYYY-MM-DD` date.
    BadDate,
    /// A quantity has a scale above 9.
    BadQuantity,
    /// An effective interval ends before it starts.
    BadInterval,
    /// A retention class that needs a date has none.
    BadRetention,
    /// Missing, not yours, not granted, switched off, expired or revoked: one answer for all of them.
    NotFound,
}

impl fmt::Display for HealthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HealthError::BadId => {
                f.write_str("id is empty, too long, or has a disallowed character")
            }
            HealthError::BadText => {
                f.write_str("text is empty, too long, or has a control character")
            }
            HealthError::BadDate => f.write_str("not a YYYY-MM-DD date"),
            HealthError::BadQuantity => f.write_str("quantity scale is above 9"),
            HealthError::BadInterval => f.write_str("interval ends before it starts"),
            HealthError::BadRetention => f.write_str("retention class needs a date"),
            HealthError::NotFound => f.write_str("not found"),
        }
    }
}

impl std::error::Error for HealthError {}

/// Why a view, an intake or an action was refused. No variant carries a value. [`FlowError::NotFound`] is the
/// one answer for missing, not yours, not granted, not allowed for this caller, switched off, expired or
/// revoked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowError {
    /// The same refusal for every authorisation failure.
    NotFound,
    /// A value was malformed (see [`HealthError`]).
    Value(HealthError),
    /// A series mixes units; units are never converted.
    UnitMismatch,
    /// A calculation does not fit.
    Overflow,
    /// A trend needs at least two points.
    TooFewPoints,
    /// Nothing was selected for binding.
    NothingConfirmed,
    /// A selection names a candidate that does not exist.
    BadSelection,
    /// A share grant names no fields.
    EmptyGrant,
    /// The Membrane's purge did not complete.
    PurgeFailed,
    /// An import is larger than this crate reads.
    TooLarge,
}

impl From<HealthError> for FlowError {
    fn from(error: HealthError) -> FlowError {
        match error {
            HealthError::NotFound => FlowError::NotFound,
            other => FlowError::Value(other),
        }
    }
}

impl From<Denial> for FlowError {
    fn from(_: Denial) -> FlowError {
        FlowError::NotFound
    }
}

impl fmt::Display for FlowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FlowError::NotFound => f.write_str("not found"),
            FlowError::Value(error) => fmt::Display::fmt(error, f),
            FlowError::UnitMismatch => f.write_str("series mixes units"),
            FlowError::Overflow => f.write_str("calculation does not fit"),
            FlowError::TooFewPoints => f.write_str("a trend needs at least two points"),
            FlowError::NothingConfirmed => f.write_str("nothing was selected"),
            FlowError::BadSelection => f.write_str("selection is outside the candidates"),
            FlowError::EmptyGrant => f.write_str("share grant names no fields"),
            FlowError::PurgeFailed => f.write_str("purge did not complete"),
            FlowError::TooLarge => f.write_str("import is too large"),
        }
    }
}

impl std::error::Error for FlowError {}
