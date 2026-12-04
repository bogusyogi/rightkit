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
//! Privacy. No type derives `Debug` over a value: every record, id, date and quantity prints as a fixed
//! placeholder, and every error is a fixed string. Records implement `Serialize` for the partition; nothing
//! in this crate writes one to a log, a trace or a payload.

mod access;
mod meta;
mod port;
mod record;
mod text;

pub use access::{authorise, AuthContext, Caller, Denial, Destination, Exposure, Verb, Visibility};
pub use meta::{
    Interval, Meta, Provenance, Retention, RetentionClass, Scope, Status, Verification,
};
pub use port::{is_visible, select, Fact, HealthRead, Record, Reply};
pub use record::{
    Allergy, AllergyDetail, ClinicianOrder, Condition, ConditionDetail, LabResult, Medication,
    MedicationDetail, Observation, Presence, PresenceKind, ReportedUse, Severity, TakingState,
    Visit, VisitKind,
};
pub use rightkit_profile::{Area, Sensitivity, Switches};
pub use text::{
    ActorId, AgentId, EvidenceId, IsoDate, Namespace, PersonId, Purpose, Quantity, SourceId, Text,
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
