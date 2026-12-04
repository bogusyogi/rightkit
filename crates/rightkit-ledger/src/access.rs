//! Who may read what. The host builds an [`AuthContext`] from the authenticated transport; nothing in it
//! comes from a model's arguments. [`authorise`] decides at the context level and deny wins.

use crate::meta::{Book, Scope};
use crate::text::{ActorId, AgentId, Namespace, PersonId, Purpose};
use crate::LedgerError;
use rightkit_profile::{Area, Switches};
use serde::{Deserialize, Serialize};

/// Who is calling, as the transport knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Caller {
    /// The person, on their own signed-in surface.
    Human,
    /// A model tool call.
    Model,
    /// Host code acting for a human request.
    Internal,
}

/// Where the answer goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Destination {
    /// Shown to the person on a device they hold.
    OnDevice,
    /// Sent to a model route (local or cloud). The answer is minimised whatever the caller is.
    ModelRoute,
}

/// How a verb may be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exposure {
    HumanOnly,
    ModelTool,
    Internal,
}

/// The operations of the ledger port. All are reads: no pay, transfer, trade, write, share or export verb exists, and a read grant is not a payment mandate (C56).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verb {
    ReadAccounts,
    ReadTransactions,
    ReadBills,
    ReadBudgets,
    ReadLiabilities,
    ReadHoldings,
}

impl Verb {
    pub const ALL: [Verb; 6] = [
        Verb::ReadAccounts,
        Verb::ReadTransactions,
        Verb::ReadBills,
        Verb::ReadBudgets,
        Verb::ReadLiabilities,
        Verb::ReadHoldings,
    ];

    /// The scope a verb reads.
    pub fn scope(self) -> Scope {
        match self {
            Verb::ReadAccounts => Scope::Accounts,
            Verb::ReadTransactions => Scope::Transactions,
            Verb::ReadBills => Scope::Bills,
            Verb::ReadBudgets => Scope::Budgets,
            Verb::ReadLiabilities => Scope::Liabilities,
            Verb::ReadHoldings => Scope::Holdings,
        }
    }

    /// A read is a model tool; a model caller receives minimised facts only (see [`Visibility`]).
    pub fn exposure(self) -> Exposure {
        Exposure::ModelTool
    }
}

/// The authentication context. The host fills every field from the authenticated transport and its grant
/// store; a person id, scope or purpose that arrived in a model's arguments is never copied in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthContext {
    pub actor: ActorId,
    pub agent: Option<AgentId>,
    pub caller: Caller,
    pub namespace: Namespace,
    /// The one subject person this context reads.
    pub subject: PersonId,
    /// Scopes granted.
    pub scopes: Vec<Scope>,
    /// The books granted. A record of another book is dropped.
    pub books: Vec<Book>,
    /// Scopes denied; a denial wins over a grant.
    pub denied: Vec<Scope>,
    pub purpose: Purpose,
    pub operation: Verb,
    pub destination: Destination,
    pub consent_active: bool,
    pub consent_revision: u64,
    pub grant_revision: u64,
    /// Unix milliseconds.
    pub expires_at_ms: i64,
}

/// What a caller sees of a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Full,
    Minimised,
}

/// Why [`authorise`] said no. For the host's content-free audit row only: it is never shown to a caller, who
/// receives [`LedgerError::NotFound`] for every variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Denial {
    Expired,
    ConsentInactive,
    OperationMismatch,
    ScopeNotGranted,
    ScopeDenied,
    VerbNotExposed,
    SwitchOff,
}

impl From<Denial> for LedgerError {
    fn from(_: Denial) -> LedgerError {
        LedgerError::NotFound
    }
}

/// Decide a read at the context level. `scope` is the scope of the records being read, `switches` come from
/// the host's settings (the profile's money switch), and `now_ms` is the host's clock.
pub fn authorise(
    ctx: &AuthContext,
    scope: Scope,
    switches: Switches,
    now_ms: i64,
) -> Result<Visibility, Denial> {
    if now_ms >= ctx.expires_at_ms {
        return Err(Denial::Expired);
    }
    if !ctx.consent_active {
        return Err(Denial::ConsentInactive);
    }
    if ctx.operation.scope() != scope {
        return Err(Denial::OperationMismatch);
    }
    if ctx.denied.contains(&scope) {
        return Err(Denial::ScopeDenied);
    }
    if !ctx.scopes.contains(&scope) {
        return Err(Denial::ScopeNotGranted);
    }
    if ctx.caller == Caller::Model && ctx.operation.exposure() == Exposure::HumanOnly {
        return Err(Denial::VerbNotExposed);
    }
    if !switches.allows(Area::Money.floor()) {
        return Err(Denial::SwitchOff);
    }
    if ctx.caller == Caller::Model || ctx.destination == Destination::ModelRoute {
        Ok(Visibility::Minimised)
    } else {
        Ok(Visibility::Full)
    }
}
