//! The typed records, in minor units with currency. They hold what a statement or a provider said. Nothing
//! here moves money, trades or advises (C56): no record type, field or verb can start a payment, a transfer
//! or an order, and no account number, token or credential has a field.

use crate::meta::Meta;
use crate::text::{redacted_debug, AccountHandle, Currency, IsoDate, Money, Quantity, Text};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    Current,
    Savings,
    Card,
    Loan,
    Investment,
    Other,
}

redacted_debug!(AccountKind);

impl AccountKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AccountKind::Current => "current",
            AccountKind::Savings => "savings",
            AccountKind::Card => "card",
            AccountKind::Loan => "loan",
            AccountKind::Investment => "investment",
            AccountKind::Other => "other",
        }
    }
}

/// An account: an opaque handle and a label the person chose. No number, token or credential.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub meta: Meta,
    pub handle: AccountHandle,
    pub label: Text,
    pub kind: AccountKind,
    pub currency: Currency,
    #[serde(default)]
    pub balance: Option<Money>,
    pub as_of: IsoDate,
}

redacted_debug!(Account);

/// A posted transaction. The sign of `amount` is the direction: negative leaves the account.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transaction {
    pub meta: Meta,
    pub account: AccountHandle,
    pub amount: Money,
    pub posted_on: IsoDate,
    #[serde(default)]
    pub merchant: Option<Text>,
    #[serde(default)]
    pub category: Option<Text>,
    pub as_of: IsoDate,
}

redacted_debug!(Transaction);

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BillState {
    Upcoming,
    Paid,
    Overdue,
}

redacted_debug!(BillState);

impl BillState {
    pub fn as_str(self) -> &'static str {
        match self {
            BillState::Upcoming => "upcoming",
            BillState::Paid => "paid",
            BillState::Overdue => "overdue",
        }
    }
}

/// A bill as a source reports it. Paying it needs its own mandate; this record carries no way to pay.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bill {
    pub meta: Meta,
    pub label: Text,
    #[serde(default)]
    pub payee: Option<Text>,
    pub amount: Money,
    pub due_on: IsoDate,
    pub state: BillState,
    pub as_of: IsoDate,
}

redacted_debug!(Bill);

/// A budget line: its limit for the effective interval and what the source says is spent.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    pub meta: Meta,
    pub label: Text,
    pub limit: Money,
    #[serde(default)]
    pub spent: Option<Money>,
    pub as_of: IsoDate,
}

redacted_debug!(Budget);

/// What is owed: the balance as the source reports it, the rate in basis points, the minimum payment.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Liability {
    pub meta: Meta,
    pub label: Text,
    pub balance: Money,
    #[serde(default)]
    pub rate_basis_points: Option<u32>,
    #[serde(default)]
    pub minimum_payment: Option<Money>,
    pub as_of: IsoDate,
}

redacted_debug!(Liability);

/// A holding: how much of an instrument sits in an account and what the source values it at. Read-only; no
/// order, trade or rebalance exists.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Holding {
    pub meta: Meta,
    pub account: AccountHandle,
    pub instrument: Text,
    pub quantity: Quantity,
    #[serde(default)]
    pub value: Option<Money>,
    pub as_of: IsoDate,
}

redacted_debug!(Holding);
