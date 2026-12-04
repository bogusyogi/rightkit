//! Finance records (Prana DOM-1) and the read side of the ledger port.
//!
//! Typed records: account, transaction, bill, budget, liability and holding, in minor units with a currency
//! (no floating point). Every record carries a [`Meta`]: namespace, person id, domain scope, book, source id
//! and revision, evidence id, effective interval, status, provenance, verification and retention. An account
//! is an opaque [`AccountHandle`] plus a label; no account number, token or credential has a field. No
//! transfer, payment or trade operation exists (C56): the port is read-only and a read grant is not a
//! mandate.
//!
//! Reads take an [`AuthContext`] the host builds from the authenticated transport, never a person id or a
//! scope from a model's arguments. [`select`] is the one place a read is decided: deny wins, a record of an
//! ungranted book is dropped, and a refusal for an unauthorised subject is the same [`LedgerError::NotFound`]
//! as a missing one. A model caller (or any caller whose destination is a model route) gets [`Fact`]s, never
//! a record, a statement or an account export.
//!
//! Boundaries. This crate keeps no store: values live only in the ledger partition the Membrane keys
//! separately (C57), and it opens no file or database. It reuses `rightkit-profile`'s [`Switches`] and the
//! Money area's sensitivity floor and keeps no second switch or fact store. It shares no type, key or index
//! with the health crate; a composite view of both is a separate named type with a composite-task grant that
//! neither crate defines. A household is not a superuser (C58): the context names one subject person.
//!
//! Privacy. No type derives `Debug` over a value: every record, id, date, amount and handle prints as a fixed
//! placeholder, and every error is a fixed string. Nothing in this crate writes a value to a log, a trace or
//! a payload.

mod access;
mod meta;
mod port;
mod record;
mod text;

pub use access::{authorise, AuthContext, Caller, Denial, Destination, Exposure, Verb, Visibility};
pub use meta::{
    Book, Interval, Meta, Provenance, Retention, RetentionClass, Scope, Status, Verification,
};
pub use port::{is_visible, select, Fact, LedgerRead, Record, Reply};
pub use record::{Account, AccountKind, Bill, BillState, Budget, Holding, Liability, Transaction};
pub use rightkit_profile::{Area, Sensitivity, Switches};
pub use text::{
    AccountHandle, ActorId, AgentId, Currency, EvidenceId, IsoDate, Money, Namespace, PersonId,
    Purpose, Quantity, SourceId, Text,
};

use std::fmt;

/// The package name, from `Cargo.toml`.
pub const NAME: &str = env!("CARGO_PKG_NAME");
/// The partition the Membrane keys for this domain. The health crate names a different one.
pub const PARTITION: &str = "ledger";
/// The index of that partition. No other crate's records are indexed here.
pub const INDEX: &str = "ledger.index";
/// Schema version of every record in this crate.
pub const SCHEMA_VERSION: u32 = 1;

/// Why a value or a read was refused. No variant carries a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerError {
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
    /// An account handle is not 8 to 64 characters of `a-z 0-9 -` with a letter.
    BadHandle,
    /// A currency is not three upper-case letters.
    BadCurrency,
    /// Missing, not yours, not granted, switched off, expired or revoked: one answer for all of them.
    NotFound,
}

impl fmt::Display for LedgerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LedgerError::BadId => {
                f.write_str("id is empty, too long, or has a disallowed character")
            }
            LedgerError::BadText => {
                f.write_str("text is empty, too long, or has a control character")
            }
            LedgerError::BadDate => f.write_str("not a YYYY-MM-DD date"),
            LedgerError::BadQuantity => f.write_str("quantity scale is above 9"),
            LedgerError::BadInterval => f.write_str("interval ends before it starts"),
            LedgerError::BadRetention => f.write_str("retention class needs a date"),
            LedgerError::BadHandle => f.write_str("not an opaque account handle"),
            LedgerError::BadCurrency => f.write_str("not a currency code"),
            LedgerError::NotFound => f.write_str("not found"),
        }
    }
}

impl std::error::Error for LedgerError {}
