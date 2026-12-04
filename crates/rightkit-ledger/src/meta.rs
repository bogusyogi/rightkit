//! The envelope every ledger record carries.

use crate::text::{redacted_debug, EvidenceId, IsoDate, Namespace, PersonId, SourceId};
use crate::LedgerError;
use serde::{Deserialize, Serialize};
use std::fmt;

/// The domain scope of a record, one per record type. A grant names scopes; a read of one scope never
/// returns another's records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Accounts,
    Transactions,
    Bills,
    Budgets,
    Liabilities,
    Holdings,
}

impl Scope {
    pub const ALL: [Scope; 6] = [
        Scope::Accounts,
        Scope::Transactions,
        Scope::Bills,
        Scope::Budgets,
        Scope::Liabilities,
        Scope::Holdings,
    ];
}

/// Which ledger a record belongs to. Personal, household and business ledgers are separate: a grant names
/// the books it covers, and a read of one never returns another's records. A shared budget exposes agreed
/// totals and shared expenses by its own records, not the private transactions behind them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Book {
    Personal,
    Household,
    Business,
}

/// The state of a record. `EnteredInError` records are never shown to a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    Closed,
    EnteredInError,
}

/// How the record came to exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    /// The person typed or said it.
    PersonReported,
    /// A statement or a document from the institution itself.
    InstitutionDocument,
    /// A bank-data provider sent it.
    ProviderFeed,
    /// Read from a file the person supplied.
    ImportedFile,
}

/// How far the record has been checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verification {
    Unverified,
    /// The person confirmed it.
    PersonConfirmed,
    /// Matched to its statement or provider.
    SourceVerified,
}

/// The period the record is true for. Either end may be open.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Interval {
    #[serde(default)]
    pub from: Option<IsoDate>,
    #[serde(default)]
    pub to: Option<IsoDate>,
}

redacted_debug!(Interval);

impl Interval {
    pub fn validate(&self) -> Result<(), LedgerError> {
        match (&self.from, &self.to) {
            (Some(from), Some(to)) if to < from => Err(LedgerError::BadInterval),
            _ => Ok(()),
        }
    }
}

/// How long the record may be kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetentionClass {
    /// Kept until the person erases it.
    UntilErased,
    /// Kept until the `until` date, then purged.
    UntilDate,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Retention {
    pub class: RetentionClass,
    /// Required for `UntilDate`.
    #[serde(default)]
    pub until: Option<IsoDate>,
    /// When the person is next asked whether to keep it.
    #[serde(default)]
    pub review_on: Option<IsoDate>,
}

redacted_debug!(Retention);

impl Retention {
    pub fn validate(&self) -> Result<(), LedgerError> {
        match (self.class, &self.until) {
            (RetentionClass::UntilDate, None) => Err(LedgerError::BadRetention),
            _ => Ok(()),
        }
    }
}

/// The fields every record carries: where it lives, whose it is, what it rests on and how long it stays.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Meta {
    pub namespace: Namespace,
    pub person: PersonId,
    pub scope: Scope,
    pub book: Book,
    pub source: SourceId,
    /// The source's own revision of the record; a correction raises it and keeps the earlier history.
    pub source_revision: u64,
    pub evidence: EvidenceId,
    pub effective: Interval,
    pub status: Status,
    pub provenance: Provenance,
    pub verification: Verification,
    pub retention: Retention,
}

impl fmt::Debug for Meta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Meta { .. }")
    }
}

impl Meta {
    pub fn validate(&self) -> Result<(), LedgerError> {
        self.effective.validate()?;
        self.retention.validate()
    }
}
