//! Calculated views: cash flow, budget variance, bills due, liabilities, account totals and subscriptions.
//! All arithmetic is exact integer arithmetic in minor units; a sum never mixes currencies, and every output
//! carries its [`Coverage`] (how many records, how old the oldest and newest as-of dates are) so a reader
//! knows what a total rests on.
//!
//! Each function authorises like a read of its scope. Records of another subject, another namespace or an
//! ungranted book are dropped, and so are records entered in error. A model caller receives the calculated
//! output only: no account handle, person id, source or statement, and no merchant or payee (a subscription
//! is labelled by its category instead). Whether a model may be sent the output at all is the egress gate's
//! decision elsewhere. Nothing here moves money or advises on it.

use crate::access::{authorise, AuthContext, Visibility};
use crate::meta::Status;
use crate::port::{is_visible, Record};
use crate::record::{Account, Bill, BillState, Budget, Liability, Transaction};
use crate::statement::{add_total, CurrencyTotal};
use crate::text::{redacted_debug, IsoDate, Money, Text};
use crate::FlowError;
use rightkit_profile::Switches;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a calculation rests on.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub records: u32,
    pub oldest_as_of: IsoDate,
    pub newest_as_of: IsoDate,
}

redacted_debug!(Coverage);

fn coverage<'a>(dates: impl Iterator<Item = &'a IsoDate>) -> Result<Coverage, FlowError> {
    let mut records: u32 = 0;
    let mut oldest: Option<&IsoDate> = None;
    let mut newest: Option<&IsoDate> = None;
    for date in dates {
        records = records.saturating_add(1);
        if oldest.is_none_or(|d| date < d) {
            oldest = Some(date);
        }
        if newest.is_none_or(|d| date > d) {
            newest = Some(date);
        }
    }
    match (oldest, newest) {
        (Some(oldest), Some(newest)) => Ok(Coverage {
            records,
            oldest_as_of: oldest.clone(),
            newest_as_of: newest.clone(),
        }),
        _ => Err(FlowError::NoData),
    }
}

fn visible<'a, R: Record>(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    records: &'a [R],
) -> Result<(Vec<&'a R>, Visibility), FlowError> {
    let visibility = authorise(ctx, R::SCOPE, switches, now_ms)?;
    let kept = records
        .iter()
        .filter(|r| is_visible(ctx, *r, visibility) && r.meta().status != Status::EnteredInError)
        .collect();
    Ok((kept, visibility))
}

/// Money in and out over a window, per currency. `outflow` is negative.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CashFlow {
    pub from: IsoDate,
    pub to: IsoDate,
    pub inflow: Vec<CurrencyTotal>,
    pub outflow: Vec<CurrencyTotal>,
    pub net: Vec<CurrencyTotal>,
    pub coverage: Coverage,
}

redacted_debug!(CashFlow);

/// Cash flow of the transactions posted from `from` to `to`, both inclusive.
pub fn cash_flow(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    transactions: &[Transaction],
    from: &IsoDate,
    to: &IsoDate,
) -> Result<CashFlow, FlowError> {
    if to < from {
        return Err(FlowError::BadWindow);
    }
    let (kept, _) = visible(ctx, switches, now_ms, transactions)?;
    let in_window: Vec<&Transaction> = kept
        .into_iter()
        .filter(|t| t.posted_on >= *from && t.posted_on <= *to)
        .collect();
    let (mut inflow, mut outflow, mut net) = (Vec::new(), Vec::new(), Vec::new());
    for transaction in &in_window {
        add_total(&mut net, transaction.amount)?;
        if transaction.amount.minor >= 0 {
            add_total(&mut inflow, transaction.amount)?;
        } else {
            add_total(&mut outflow, transaction.amount)?;
        }
    }
    Ok(CashFlow {
        from: from.clone(),
        to: to.clone(),
        inflow,
        outflow,
        net,
        coverage: coverage(in_window.iter().map(|t| &t.as_of))?,
    })
}

/// One budget line.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetLine {
    pub label: Text,
    pub limit: Money,
    pub spent: Option<Money>,
    /// `limit - spent`; negative when over. `None` when the source gave no spend or a different currency.
    pub remaining: Option<Money>,
}

redacted_debug!(BudgetLine);

/// Budget variance.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetReport {
    pub lines: Vec<BudgetLine>,
    pub coverage: Coverage,
}

redacted_debug!(BudgetReport);

/// Limit, spend and remaining for each budget the context may read. A shared (household) budget gives its
/// agreed lines; the private transactions behind it are in another scope and another book.
pub fn budget_variance(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    budgets: &[Budget],
) -> Result<BudgetReport, FlowError> {
    let (kept, _) = visible(ctx, switches, now_ms, budgets)?;
    let lines = kept
        .iter()
        .map(|b| BudgetLine {
            label: b.label.clone(),
            limit: b.limit,
            spent: b.spent,
            remaining: b.spent.and_then(|spent| b.limit.checked_sub(spent)),
        })
        .collect();
    Ok(BudgetReport {
        lines,
        coverage: coverage(kept.iter().map(|b| &b.as_of))?,
    })
}

/// A bill that is due or overdue.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DueBill {
    pub label: Text,
    /// Left out unless the person is reading on their own surface.
    pub payee: Option<Text>,
    pub amount: Money,
    pub due_on: IsoDate,
    pub state: BillState,
    /// Whole days from today to the due date; negative when overdue.
    pub days_until: i64,
}

redacted_debug!(DueBill);

/// Bills due soon.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DueReport {
    pub bills: Vec<DueBill>,
    pub coverage: Coverage,
}

redacted_debug!(DueReport);

/// Unpaid bills due within `within_days` of `today`, overdue ones included, soonest first. Reading a bill
/// grants no payment: there is no pay operation in this crate.
pub fn bills_due(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    bills: &[Bill],
    today: &IsoDate,
    within_days: u32,
) -> Result<DueReport, FlowError> {
    let (kept, visibility) = visible(ctx, switches, now_ms, bills)?;
    let mut due: Vec<DueBill> = kept
        .iter()
        .filter(|b| b.state != BillState::Paid)
        .map(|b| DueBill {
            label: b.label.clone(),
            payee: if visibility == Visibility::Full {
                b.payee.clone()
            } else {
                None
            },
            amount: b.amount,
            due_on: b.due_on.clone(),
            state: b.state,
            days_until: b.due_on.day_number() - today.day_number(),
        })
        .filter(|d| d.days_until <= i64::from(within_days))
        .collect();
    due.sort_by(|a, b| a.due_on.cmp(&b.due_on));
    Ok(DueReport {
        bills: due,
        coverage: coverage(kept.iter().map(|b| &b.as_of))?,
    })
}

/// What is owed, per currency.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiabilityReport {
    pub owed: Vec<CurrencyTotal>,
    pub minimum_payments: Vec<CurrencyTotal>,
    pub coverage: Coverage,
}

redacted_debug!(LiabilityReport);

/// Total owed and total minimum payments across the liabilities the context may read.
pub fn liabilities(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    records: &[Liability],
) -> Result<LiabilityReport, FlowError> {
    let (kept, _) = visible(ctx, switches, now_ms, records)?;
    let (mut owed, mut minimum_payments) = (Vec::new(), Vec::new());
    for liability in &kept {
        add_total(&mut owed, liability.balance)?;
        if let Some(minimum) = liability.minimum_payment {
            add_total(&mut minimum_payments, minimum)?;
        }
    }
    Ok(LiabilityReport {
        owed,
        minimum_payments,
        coverage: coverage(kept.iter().map(|l| &l.as_of))?,
    })
}

/// Balances per currency.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountTotals {
    pub totals: Vec<CurrencyTotal>,
    /// Accounts the source gave no balance for; they are not in `totals`.
    pub without_balance: u32,
    pub coverage: Coverage,
}

redacted_debug!(AccountTotals);

/// Sum of the balances of the accounts the context may read.
pub fn account_totals(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    accounts: &[Account],
) -> Result<AccountTotals, FlowError> {
    let (kept, _) = visible(ctx, switches, now_ms, accounts)?;
    let mut totals = Vec::new();
    let mut without_balance: u32 = 0;
    for account in &kept {
        match account.balance {
            Some(balance) => add_total(&mut totals, balance)?,
            None => without_balance = without_balance.saturating_add(1),
        }
    }
    Ok(AccountTotals {
        totals,
        without_balance,
        coverage: coverage(kept.iter().map(|a| &a.as_of))?,
    })
}

/// How often a recurring charge repeats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cadence {
    Weekly,
    Monthly,
    Yearly,
}

/// A recurring charge found in the transactions.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    /// The merchant on the person's own surface; the category (if any) for a model.
    pub label: Option<String>,
    pub amount: Money,
    pub cadence: Cadence,
    pub occurrences: u32,
    pub last_on: IsoDate,
}

redacted_debug!(Subscription);

/// Recurring charges.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionReport {
    pub subscriptions: Vec<Subscription>,
    pub coverage: Coverage,
}

redacted_debug!(SubscriptionReport);

fn cadence_of(gaps: &[i64]) -> Option<Cadence> {
    let all = |low: i64, high: i64| gaps.iter().all(|g| (low..=high).contains(g));
    if all(6, 8) {
        Some(Cadence::Weekly)
    } else if all(26, 35) {
        Some(Cadence::Monthly)
    } else if all(360, 370) {
        Some(Cadence::Yearly)
    } else {
        None
    }
}

/// Charges with the same merchant and amount at least three times at a steady weekly, monthly or yearly gap.
/// A fixed rule over the recorded transactions: it names a pattern, it does not tell anyone to cancel.
pub fn subscriptions(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    transactions: &[Transaction],
) -> Result<SubscriptionReport, FlowError> {
    let (kept, visibility) = visible(ctx, switches, now_ms, transactions)?;
    let mut groups: BTreeMap<(String, i64, String), Vec<&Transaction>> = BTreeMap::new();
    for transaction in &kept {
        let (Some(merchant), true) = (&transaction.merchant, transaction.amount.minor < 0) else {
            continue;
        };
        let key = (
            merchant.as_str().to_lowercase(),
            transaction.amount.minor,
            transaction.amount.currency.as_string(),
        );
        groups.entry(key).or_default().push(transaction);
    }
    let mut found = Vec::new();
    for group in groups.values_mut() {
        group.sort_by(|a, b| a.posted_on.cmp(&b.posted_on));
        if group.len() < 3 {
            continue;
        }
        let gaps: Vec<i64> = group
            .windows(2)
            .map(|pair| pair[1].posted_on.day_number() - pair[0].posted_on.day_number())
            .collect();
        let (Some(cadence), Some(last)) = (cadence_of(&gaps), group.last()) else {
            continue;
        };
        let label = if visibility == Visibility::Full {
            last.merchant.as_ref().map(|m| m.as_str().to_owned())
        } else {
            last.category.as_ref().map(|c| c.as_str().to_owned())
        };
        found.push(Subscription {
            label,
            amount: last.amount,
            cadence,
            occurrences: u32::try_from(group.len()).unwrap_or(u32::MAX),
            last_on: last.posted_on.clone(),
        });
    }
    found.sort_by(|a, b| a.amount.minor.cmp(&b.amount.minor));
    Ok(SubscriptionReport {
        subscriptions: found,
        coverage: coverage(kept.iter().map(|t| &t.as_of))?,
    })
}
