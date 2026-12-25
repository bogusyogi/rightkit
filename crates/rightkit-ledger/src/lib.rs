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
//! Beyond reads (DOM-3). [`stage_csv`] and [`stage_ofx`] parse a statement to staged entries (account
//! numbers become an opaque handle through the host's [`HandleMinter`]; amounts are exact minor units) and
//! [`Staging::publish`] publishes them together, skipping what is already held and replacing a pending
//! entry with its posted one. [`cash_flow`], [`budget_variance`], [`bills_due`], [`liabilities`],
//! [`account_totals`] and [`subscriptions`] are fixed calculations that carry their [`Coverage`]. A joint
//! account needs a [`CoOwnerAuthority`]. [`erase()`] asks the Membrane's purge to remove a record and
//! everything derived, [`select_audited`] returns the content-free [`AuditRow`] for each read, and
//! [`decide`] and [`choose_route`] are the single egress gate to a model route, default deny. Every
//! [`Action`] is human-only, and none of them pays, transfers or trades.
//!
//! Connected sources (DOM-4). [`Link`] binds a bank-data provider to one namespace, one subject person, one
//! book and the accounts the person chose, read-only: [`read_only_scopes`] refuses every payment-initiation,
//! transfer, trade or unknown product at link time. Secrets are [`VaultRef`]s; a [`Secret`] is read from the
//! [`Vault`] at the moment of a call and dropped, and a [`HostedDeclaration`] names any hosted component that
//! holds one and what it can see. [`Link::plan_sync`] decides a batch without double counting (provider ids,
//! revisions, pending entries never published, overlap with a statement import) and [`publish_sync`] commits
//! records, removals, cursor and revision together. [`Link::verify_webhook`] checks a signature before anything
//! else happens. [`Link::disconnect`] revokes locally and at the provider and returns a [`PurgeOffer`]. Every
//! [`ConnectAction`] is human-only or internal; none is a model tool and none moves money.
//!
//! Privacy. No type derives `Debug` over a value: every record, id, date, amount and handle prints as a fixed
//! placeholder, and every error is a fixed string. Nothing in this crate writes a value to a log, a trace or
//! a payload.

mod access;
mod action;
mod audit;
mod connect;
mod egress;
mod erase;
mod feed;
mod joint;
mod meta;
mod port;
mod record;
mod report;
mod statement;
mod text;
// Health owns this file; ledger compiles it against its own connector and id types, so the two crates
// still share no type. Both are private, so the path never leaves the workspace.
#[path = "../../rightkit-health/src/webhook.rs"]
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
    publish_sync, CommitFailed, HeldRecords, Incoming, Removal, SyncBatch, SyncCommit, SyncCounts,
    SyncPlan, SyncReceipt, SyncStore, Syncable, Upsert, MAX_BATCH_RECORDS,
};
pub use joint::CoOwnerAuthority;
pub use meta::{
    Book, Interval, Meta, Provenance, Retention, RetentionClass, Scope, Status, Verification,
};
pub use port::{is_visible, select, Fact, LedgerRead, Record, Reply};
pub use record::{Account, AccountKind, Bill, BillState, Budget, Holding, Liability, Transaction};
pub use report::{
    account_totals, bills_due, budget_variance, cash_flow, liabilities, subscriptions,
    AccountTotals, BudgetLine, BudgetReport, Cadence, CashFlow, Coverage, DueBill, DueReport,
    LiabilityReport, Subscription, SubscriptionReport,
};
pub use rightkit_profile::{Area, Sensitivity, Switches};
pub use statement::{
    stage_csv, stage_ofx, AmountColumns, CsvLayout, CurrencyTotal, DateFormat, DecimalMark,
    EntryKey, HandleMinter, Held, ImportParams, Ownership, PendingEntry, PostedEntry, Publication,
    SourceDisposition, Staging, MAX_ENTRIES, MAX_STATEMENT_BYTES, PENDING_WINDOW_DAYS,
};
pub use text::{
    AccountHandle, ActorId, AgentId, Currency, EvidenceId, IsoDate, Money, Namespace, PersonId,
    ProviderId, Purpose, Quantity, SourceId, Text, VaultRef,
};
pub use webhook::{
    HmacSha256Scheme, VerifiedWebhook, WebhookDelivery, WebhookScheme, MAX_WEBHOOK_BYTES,
    MAX_WEBHOOK_SKEW_MS,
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

/// Why an import, a calculation or an action was refused. No variant carries a value. [`FlowError::NotFound`]
/// is the one answer for missing, not yours, not granted, not allowed for this caller, switched off, expired
/// or revoked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowError {
    /// The same refusal for every authorisation failure.
    NotFound,
    /// A value was malformed (see [`LedgerError`]).
    Value(LedgerError),
    /// A calculation does not fit.
    Overflow,
    /// A statement is larger than this crate reads.
    TooLarge,
    /// A statement is not in the shape the layout or the format says.
    BadFile,
    /// A statement row (counted from 1) could not be read.
    BadRow(u32),
    /// A joint account has no recorded co-owner authority covering the import date.
    JointAuthorityMissing,
    /// The Membrane's purge did not complete.
    PurgeFailed,
    /// A calculation had no records to rest on.
    NoData,
    /// A window ends before it starts.
    BadWindow,
}

impl From<LedgerError> for FlowError {
    fn from(error: LedgerError) -> FlowError {
        match error {
            LedgerError::NotFound => FlowError::NotFound,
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
            FlowError::Overflow => f.write_str("calculation does not fit"),
            FlowError::TooLarge => f.write_str("statement is too large"),
            FlowError::BadFile => f.write_str("statement is not in the expected shape"),
            FlowError::BadRow(row) => write!(f, "statement row {row} could not be read"),
            FlowError::JointAuthorityMissing => {
                f.write_str("a joint account needs a recorded co-owner authority")
            }
            FlowError::PurgeFailed => f.write_str("purge did not complete"),
            FlowError::NoData => f.write_str("no records to calculate from"),
            FlowError::BadWindow => f.write_str("window ends before it starts"),
        }
    }
}

impl std::error::Error for FlowError {}
