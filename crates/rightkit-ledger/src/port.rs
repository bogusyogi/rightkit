//! The read side of the ledger port and the one function that decides a read.

use crate::access::{authorise, AuthContext, Visibility};
use crate::meta::{Meta, Scope, Status};
use crate::record::{Account, Bill, Budget, Holding, Liability, Transaction};
use crate::text::{redacted_debug, IsoDate};
use crate::LedgerError;
use rightkit_profile::Switches;
use serde::{Deserialize, Serialize};
use std::fmt;

/// What a model receives of a record: its scope, a short label and detail, and the as-of date. Never a
/// statement, an account export, an account handle, a person id, a source, an evidence id or a revision. A
/// transaction's merchant and a payee are left out of the label; the category and the amount are not.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fact {
    pub scope: Scope,
    pub label: Option<String>,
    pub detail: Option<String>,
    pub as_of: Option<IsoDate>,
    pub status: Status,
}

redacted_debug!(Fact);

/// A record the port can read.
pub trait Record {
    const SCOPE: Scope;
    fn meta(&self) -> &Meta;
    /// The minimised form a model may receive.
    fn fact(&self) -> Fact;
}

impl Record for Account {
    const SCOPE: Scope = Scope::Accounts;
    fn meta(&self) -> &Meta {
        &self.meta
    }
    fn fact(&self) -> Fact {
        Fact {
            scope: Self::SCOPE,
            label: Some(self.label.as_str().to_owned()),
            detail: self.balance.map(|b| b.to_minor_string()),
            as_of: Some(self.as_of.clone()),
            status: self.meta.status,
        }
    }
}

impl Record for Transaction {
    const SCOPE: Scope = Scope::Transactions;
    fn meta(&self) -> &Meta {
        &self.meta
    }
    fn fact(&self) -> Fact {
        Fact {
            scope: Self::SCOPE,
            label: self.category.as_ref().map(|c| c.as_str().to_owned()),
            detail: Some(self.amount.to_minor_string()),
            as_of: Some(self.posted_on.clone()),
            status: self.meta.status,
        }
    }
}

impl Record for Bill {
    const SCOPE: Scope = Scope::Bills;
    fn meta(&self) -> &Meta {
        &self.meta
    }
    fn fact(&self) -> Fact {
        Fact {
            scope: Self::SCOPE,
            label: Some(self.label.as_str().to_owned()),
            detail: Some(format!(
                "{} {}",
                self.amount.to_minor_string(),
                self.state.as_str()
            )),
            as_of: Some(self.due_on.clone()),
            status: self.meta.status,
        }
    }
}

impl Record for Budget {
    const SCOPE: Scope = Scope::Budgets;
    fn meta(&self) -> &Meta {
        &self.meta
    }
    fn fact(&self) -> Fact {
        Fact {
            scope: Self::SCOPE,
            label: Some(self.label.as_str().to_owned()),
            detail: Some(self.limit.to_minor_string()),
            as_of: Some(self.as_of.clone()),
            status: self.meta.status,
        }
    }
}

impl Record for Liability {
    const SCOPE: Scope = Scope::Liabilities;
    fn meta(&self) -> &Meta {
        &self.meta
    }
    fn fact(&self) -> Fact {
        Fact {
            scope: Self::SCOPE,
            label: Some(self.label.as_str().to_owned()),
            detail: Some(self.balance.to_minor_string()),
            as_of: Some(self.as_of.clone()),
            status: self.meta.status,
        }
    }
}

impl Record for Holding {
    const SCOPE: Scope = Scope::Holdings;
    fn meta(&self) -> &Meta {
        &self.meta
    }
    fn fact(&self) -> Fact {
        Fact {
            scope: Self::SCOPE,
            label: Some(self.instrument.as_str().to_owned()),
            detail: Some(self.quantity.to_decimal_string()),
            as_of: Some(self.as_of.clone()),
            status: self.meta.status,
        }
    }
}

/// The answer to a read: full records for the person, minimised facts for a model.
pub enum Reply<R> {
    Full(Vec<R>),
    Minimised(Vec<Fact>),
}

impl<R> fmt::Debug for Reply<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Reply(..)")
    }
}

/// Whether `record` may be returned under `ctx`: same namespace and subject, a granted book, the scope the
/// record claims, well-formed, and (for a minimised answer) not entered in error. A record that fails is
/// dropped, so a record of another person is indistinguishable from one that does not exist.
pub fn is_visible<R: Record>(ctx: &AuthContext, record: &R, visibility: Visibility) -> bool {
    let meta = record.meta();
    meta.namespace == ctx.namespace
        && meta.person == ctx.subject
        && meta.scope == R::SCOPE
        && ctx.books.contains(&meta.book)
        && meta.validate().is_ok()
        && (visibility == Visibility::Full || meta.status != Status::EnteredInError)
}

/// Decide a read. Authorisation failure of any kind is [`LedgerError::NotFound`]; an authorised read of a
/// subject with no records is an empty reply, so a host that looks the subject up first returns the same
/// `NotFound` for a subject that does not exist. Records are loaded by the host from the ledger partition
/// for `ctx.namespace` and `ctx.subject` only. No health data is read here: a composite task is a separate
/// named type that neither crate defines.
pub fn select<R: Record>(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    records: Vec<R>,
) -> Result<Reply<R>, LedgerError> {
    let visibility = authorise(ctx, R::SCOPE, switches, now_ms)?;
    let visible: Vec<R> = records
        .into_iter()
        .filter(|record| is_visible(ctx, record, visibility))
        .collect();
    Ok(match visibility {
        Visibility::Full => Reply::Full(visible),
        Visibility::Minimised => Reply::Minimised(visible.iter().map(Record::fact).collect()),
    })
}

/// The read operations of the ledger port. The host implements each by loading the subject's records from
/// the ledger partition and returning [`select`]. No method takes a person id or a scope: the context names
/// the subject. There is no pay, transfer, trade, write, share or export method, and a read grant never
/// becomes one.
pub trait LedgerRead {
    fn accounts(&self, ctx: &AuthContext) -> Result<Reply<Account>, LedgerError>;
    fn transactions(&self, ctx: &AuthContext) -> Result<Reply<Transaction>, LedgerError>;
    fn bills(&self, ctx: &AuthContext) -> Result<Reply<Bill>, LedgerError>;
    fn budgets(&self, ctx: &AuthContext) -> Result<Reply<Budget>, LedgerError>;
    fn liabilities(&self, ctx: &AuthContext) -> Result<Reply<Liability>, LedgerError>;
    fn holdings(&self, ctx: &AuthContext) -> Result<Reply<Holding>, LedgerError>;
}
