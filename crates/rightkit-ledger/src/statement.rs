//! Statement import: CSV or OFX text becomes staged entries, and staged entries are published together.
//!
//! Staging reads only the columns or tags it needs. A raw account number is passed once to the host's
//! [`HandleMinter`] and never stored; every entry carries an opaque [`AccountHandle`]. Amounts are parsed to
//! minor units with integer arithmetic and are never rounded: a value with more fractional digits than the
//! currency has is refused. Publishing is all or nothing and returns what to write: new posted transactions,
//! pending entries to hold, pending entries now replaced by posted ones, and exact totals.
//!
//! Retries do not duplicate. An entry's [`EntryKey`] is the statement's own transaction id when it has one,
//! else the account, date, amount, normalised description and its position among identical entries in the
//! file, so importing the same file twice publishes nothing the second time. A pending entry is replaced by
//! the posted entry with the same key, or with the same account, amount and normalised description posted
//! within [`PENDING_WINDOW_DAYS`] of it. Pending entries are held apart and are never a [`Transaction`], so
//! no total counts one.
//!
//! The raw file is not held here: [`SourceDisposition`] tells the host to keep it encrypted in the ledger
//! partition or delete it after publish.

use crate::access::AuthContext;
use crate::action::{authorise_action, Action};
use crate::joint::CoOwnerAuthority;
use crate::meta::{Book, Interval, Meta, Provenance, Retention, Scope, Status, Verification};
use crate::record::Transaction;
use crate::text::{
    redacted_debug, AccountHandle, Currency, EvidenceId, IsoDate, Money, SourceId, Text,
};
use crate::FlowError;
use rightkit_profile::Switches;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// The largest statement accepted, in bytes.
pub const MAX_STATEMENT_BYTES: usize = 8_000_000;
/// The most entries one statement may hold.
pub const MAX_ENTRIES: usize = 50_000;
/// How many days after a pending entry its posted entry may appear and still replace it.
pub const PENDING_WINDOW_DAYS: i64 = 10;

/// What happens to the file the statement came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceDisposition {
    /// Keep it, encrypted, in the ledger partition.
    StoreEncryptedInPartition,
    /// Delete it once the entries are published.
    DeleteAfterPublish,
}

/// Turns a raw account number into an opaque handle. The host implements it over the Membrane's keyed
/// partition, so the same number always gives the same handle for that person and the handle reveals nothing.
/// The number is passed by reference for the call only.
pub trait HandleMinter {
    fn mint(&self, raw_account: &str) -> Result<AccountHandle, FlowError>;
}

/// Who owns the account the statement is for.
#[derive(Clone, PartialEq, Eq)]
pub enum Ownership {
    Sole,
    /// A joint account: a recorded co-owner authority must cover it on the import date.
    Joint(Vec<CoOwnerAuthority>),
}

redacted_debug!(Ownership);

/// What the host supplies about one statement.
#[derive(Clone, PartialEq, Eq)]
pub struct ImportParams {
    pub book: Book,
    /// The currency of a CSV statement, and of an OFX one that does not state its own.
    pub currency: Currency,
    /// Decimal places of the currency's minor unit, 0 to 4.
    pub minor_digits: u8,
    /// The account a CSV statement is for. An OFX statement may leave it `None` and have it minted from its
    /// own account id.
    pub account: Option<AccountHandle>,
    pub source: SourceId,
    pub source_revision: u64,
    pub evidence: EvidenceId,
    /// The date of the import, recorded as each entry's as-of date.
    pub imported_on: IsoDate,
    pub retention: Retention,
    pub ownership: Ownership,
    pub source_file: SourceDisposition,
}

redacted_debug!(ImportParams);

/// The date layout of a CSV column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateFormat {
    /// `YYYY-MM-DD`
    Iso,
    /// `DD/MM/YYYY` (also with `-` or `.`)
    DayMonthYear,
    /// `MM/DD/YYYY` (also with `-` or `.`)
    MonthDayYear,
}

/// Which character is the decimal mark in a CSV amount.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecimalMark {
    Dot,
    Comma,
}

/// Where the amount is in a CSV row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmountColumns {
    /// One column; a minus sign or parentheses mean money out.
    Signed(usize),
    /// Two columns, each a positive number or empty; the debit column is money out.
    DebitCredit { debit: usize, credit: usize },
}

/// Which CSV columns are read. Every other column, including any that holds an account number, is never read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CsvLayout {
    pub delimiter: char,
    pub has_header: bool,
    pub date: usize,
    pub description: usize,
    pub amount: AmountColumns,
    /// A column whose value `pending` (any case) marks a pending entry; any other value is posted.
    pub status: Option<usize>,
    /// A column holding the bank's own transaction id.
    pub external_id: Option<usize>,
    pub date_format: DateFormat,
    pub decimal: DecimalMark,
}

/// The identity of an entry across imports. Values inside are the statement's own; the type prints nothing.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EntryKey {
    External {
        account: AccountHandle,
        id: String,
    },
    Content {
        account: AccountHandle,
        on: IsoDate,
        minor: i64,
        description: String,
        ordinal: u32,
    },
}

redacted_debug!(EntryKey);

/// A pending entry the host holds until its posted entry arrives.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingEntry {
    pub key: EntryKey,
    pub account: AccountHandle,
    pub amount: Money,
    pub on: IsoDate,
    description: String,
}

redacted_debug!(PendingEntry);

/// What the host already holds: the keys of published transactions and the pending entries.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Held {
    pub posted: Vec<EntryKey>,
    pub pending: Vec<PendingEntry>,
}

redacted_debug!(Held);

#[derive(Clone, PartialEq, Eq)]
struct Entry {
    key: EntryKey,
    amount: Money,
    on: IsoDate,
    merchant: Option<Text>,
    description: String,
    pending: bool,
}

/// A statement parsed and checked, not yet published.
#[derive(Clone, PartialEq, Eq)]
pub struct Staging {
    ctx_namespace: crate::text::Namespace,
    ctx_person: crate::text::PersonId,
    account: AccountHandle,
    entries: Vec<Entry>,
    closing: Option<(Money, IsoDate)>,
    params: ImportParams,
}

redacted_debug!(Staging);

/// A transaction to write, with the key the host stores beside it for later duplicate checks.
#[derive(Clone, PartialEq, Eq)]
pub struct PostedEntry {
    pub key: EntryKey,
    pub transaction: Transaction,
}

redacted_debug!(PostedEntry);

/// A total in one currency, in minor units.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrencyTotal {
    pub currency: Currency,
    pub minor: i64,
    pub count: u32,
}

redacted_debug!(CurrencyTotal);

/// What publishing a statement produces. The host writes all of it or none of it.
#[derive(Clone, PartialEq, Eq)]
pub struct Publication {
    /// New posted transactions.
    pub insert: Vec<PostedEntry>,
    /// Pending entries to hold.
    pub pending: Vec<PendingEntry>,
    /// Held pending entries that a posted entry replaced; drop them.
    pub replaced_pending: Vec<EntryKey>,
    /// Entries already published and skipped.
    pub duplicates_skipped: u32,
    /// Exact sums of the inserted transactions, per currency.
    pub inserted_total: Vec<CurrencyTotal>,
    /// The statement's closing balance and its date, when it states one.
    pub closing_balance: Option<(Money, IsoDate)>,
    pub source_file: SourceDisposition,
}

redacted_debug!(Publication);

fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalise(description: &str) -> String {
    clean(description)
        .to_lowercase()
        .split_whitespace()
        .filter(|word| *word != "pending")
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_amount(text: &str, mark: DecimalMark, minor_digits: u8) -> Result<i64, FlowError> {
    let mut body = text.trim();
    let mut negative = false;
    if let Some(inner) = body.strip_prefix('(').and_then(|b| b.strip_suffix(')')) {
        negative = true;
        body = inner.trim();
    }
    if let Some(rest) = body.strip_prefix('-') {
        negative = !negative;
        body = rest.trim_start();
    } else if let Some(rest) = body.strip_prefix('+') {
        body = rest.trim_start();
    }
    if let Some(rest) = body.strip_suffix('-') {
        negative = !negative;
        body = rest.trim_end();
    }
    let (decimal, group) = match mark {
        DecimalMark::Dot => ('.', ','),
        DecimalMark::Comma => (',', '.'),
    };
    let digits: String = body
        .chars()
        .filter(|c| *c != group && !c.is_whitespace() && *c != '\'')
        .collect();
    let (whole, fraction) = digits.split_once(decimal).unwrap_or((digits.as_str(), ""));
    let all_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if (whole.is_empty() && fraction.is_empty())
        || !all_digits(whole)
        || !all_digits(fraction)
        || fraction.len() > usize::from(minor_digits)
        || minor_digits > 4
    {
        return Err(FlowError::BadFile);
    }
    let padded = format!("{fraction:0<width$}", width = usize::from(minor_digits));
    let joined = format!("{}{}", if whole.is_empty() { "0" } else { whole }, padded);
    let magnitude: i64 = joined.parse().map_err(|_| FlowError::Overflow)?;
    Ok(if negative { -magnitude } else { magnitude })
}

fn parse_date(text: &str, format: DateFormat) -> Result<IsoDate, FlowError> {
    let text = text.trim();
    let iso = match format {
        DateFormat::Iso => text.to_owned(),
        DateFormat::DayMonthYear | DateFormat::MonthDayYear => {
            let parts: Vec<&str> = text.split(['/', '-', '.']).collect();
            let [first, second, year] = parts.as_slice() else {
                return Err(FlowError::BadFile);
            };
            let (day, month) = if format == DateFormat::DayMonthYear {
                (*first, *second)
            } else {
                (*second, *first)
            };
            format!("{year:0>4}-{month:0>2}-{day:0>2}")
        }
    };
    IsoDate::new(iso).map_err(|_| FlowError::BadFile)
}

fn split_csv(text: &str, delimiter: char) -> Result<Vec<Vec<String>>, FlowError> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cell.push('"');
                } else {
                    quoted = false;
                }
            } else {
                cell.push(c);
            }
        } else if c == '"' {
            quoted = true;
        } else if c == delimiter {
            row.push(std::mem::take(&mut cell));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut cell));
            rows.push(std::mem::take(&mut row));
            if rows.len() > MAX_ENTRIES + 1 {
                return Err(FlowError::TooLarge);
            }
        } else {
            cell.push(c);
        }
    }
    if quoted {
        return Err(FlowError::BadFile);
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows.retain(|r| r.iter().any(|c| !c.trim().is_empty()));
    Ok(rows)
}

struct Raw {
    amount: Money,
    on: IsoDate,
    description: String,
    pending: bool,
    external: Option<String>,
}

fn finish(
    ctx: &AuthContext,
    account: AccountHandle,
    raws: Vec<Raw>,
    closing: Option<(Money, IsoDate)>,
    params: &ImportParams,
) -> Result<Staging, FlowError> {
    if let Ownership::Joint(authorities) = &params.ownership {
        if !authorities
            .iter()
            .any(|a| a.covers(&account, &params.imported_on))
        {
            return Err(FlowError::JointAuthorityMissing);
        }
    }
    if raws.len() > MAX_ENTRIES {
        return Err(FlowError::TooLarge);
    }
    let mut seen: Vec<(IsoDate, i64, String, u32)> = Vec::new();
    let mut entries = Vec::with_capacity(raws.len());
    for raw in raws {
        let norm = normalise(&raw.description);
        let key = match raw.external {
            Some(id) => EntryKey::External {
                account: account.clone(),
                id,
            },
            None => {
                let at = seen
                    .iter()
                    .position(|(d, m, n, _)| *d == raw.on && *m == raw.amount.minor && *n == norm);
                let ordinal = match at {
                    Some(i) => {
                        seen[i].3 += 1;
                        seen[i].3
                    }
                    None => {
                        seen.push((raw.on.clone(), raw.amount.minor, norm.clone(), 0));
                        0
                    }
                };
                EntryKey::Content {
                    account: account.clone(),
                    on: raw.on.clone(),
                    minor: raw.amount.minor,
                    description: norm.clone(),
                    ordinal,
                }
            }
        };
        entries.push(Entry {
            key,
            amount: raw.amount,
            on: raw.on,
            merchant: Text::new(clean(&raw.description)).ok(),
            description: norm,
            pending: raw.pending,
        });
    }
    Ok(Staging {
        ctx_namespace: ctx.namespace.clone(),
        ctx_person: ctx.subject.clone(),
        account,
        entries,
        closing,
        params: params.clone(),
    })
}

fn check_context(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    params: &ImportParams,
    text: &str,
) -> Result<(), FlowError> {
    authorise_action(
        ctx,
        Action::ImportStatement,
        Scope::Transactions,
        switches,
        now_ms,
    )?;
    if !ctx.books.contains(&params.book) {
        return Err(FlowError::NotFound);
    }
    if text.len() > MAX_STATEMENT_BYTES {
        return Err(FlowError::TooLarge);
    }
    if params.minor_digits > 4 {
        return Err(FlowError::BadFile);
    }
    params.retention.validate()?;
    Ok(())
}

/// Stage a CSV statement. Human-only. The account is `params.account`, which a CSV statement must have.
pub fn stage_csv(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    text: &str,
    layout: &CsvLayout,
    params: &ImportParams,
) -> Result<Staging, FlowError> {
    check_context(ctx, switches, now_ms, params, text)?;
    let account = params.account.clone().ok_or(FlowError::BadFile)?;
    let rows = split_csv(text, layout.delimiter)?;
    let mut raws = Vec::new();
    for (index, row) in rows.iter().enumerate().skip(usize::from(layout.has_header)) {
        let bad = || FlowError::BadRow(u32::try_from(index + 1).unwrap_or(u32::MAX));
        let cell = |column: usize| row.get(column).map(String::as_str).ok_or_else(bad);
        let on = parse_date(cell(layout.date)?, layout.date_format).map_err(|_| bad())?;
        let minor = match layout.amount {
            AmountColumns::Signed(column) => {
                parse_amount(cell(column)?, layout.decimal, params.minor_digits)
                    .map_err(|_| bad())?
            }
            AmountColumns::DebitCredit { debit, credit } => {
                let side = |column: usize| -> Result<i64, FlowError> {
                    let text = cell(column)?;
                    if text.trim().is_empty() {
                        Ok(0)
                    } else {
                        parse_amount(text, layout.decimal, params.minor_digits).map_err(|_| bad())
                    }
                };
                side(credit)?
                    .checked_sub(side(debit)?)
                    .ok_or(FlowError::Overflow)?
            }
        };
        let pending = match layout.status {
            Some(column) => cell(column)?.trim().eq_ignore_ascii_case("pending"),
            None => false,
        };
        let external = match layout.external_id {
            Some(column) => Some(clean(cell(column)?)).filter(|id| !id.is_empty()),
            None => None,
        };
        raws.push(Raw {
            amount: Money::new(minor, params.currency),
            on,
            description: cell(layout.description)?.to_owned(),
            pending,
            external,
        });
    }
    finish(ctx, account, raws, None, params)
}

fn upper_find(haystack_upper: &str, from: usize, needle: &str) -> Option<usize> {
    haystack_upper.get(from..)?.find(needle).map(|i| i + from)
}

fn leaf<'a>(
    original: &'a str,
    upper: &str,
    start: usize,
    end: usize,
    tag: &str,
) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let at = upper_find(&upper[..end], start, &open)? + open.len();
    let rest = original.get(at..end)?;
    let stop = rest.find(['<', '\n', '\r']).unwrap_or(rest.len());
    Some(rest[..stop].trim())
}

fn ofx_date(text: &str) -> Result<IsoDate, FlowError> {
    let day = text.get(..8).ok_or(FlowError::BadFile)?;
    if !day.bytes().all(|b| b.is_ascii_digit()) {
        return Err(FlowError::BadFile);
    }
    IsoDate::new(format!("{}-{}-{}", &day[0..4], &day[4..6], &day[6..8]))
        .map_err(|_| FlowError::BadFile)
}

/// Stage an OFX statement (SGML or XML). Human-only. An OFX transaction has no pending state, so every entry
/// is posted. The account id is passed to `minter` once and not kept.
pub fn stage_ofx(
    ctx: &AuthContext,
    switches: Switches,
    now_ms: i64,
    text: &str,
    params: &ImportParams,
    minter: &dyn HandleMinter,
) -> Result<Staging, FlowError> {
    check_context(ctx, switches, now_ms, params, text)?;
    let upper = text.to_ascii_uppercase();
    let account = match &params.account {
        Some(account) => account.clone(),
        None => {
            let raw = leaf(text, &upper, 0, text.len(), "ACCTID").ok_or(FlowError::BadFile)?;
            minter.mint(raw)?
        }
    };
    let currency = match leaf(text, &upper, 0, text.len(), "CURDEF") {
        Some(code) => Currency::new(code).map_err(|_| FlowError::BadFile)?,
        None => params.currency,
    };
    let mut raws = Vec::new();
    let mut cursor = 0;
    while let Some(open) = upper_find(&upper, cursor, "<STMTTRN>") {
        let body = open + "<STMTTRN>".len();
        let end = upper_find(&upper, body, "</STMTTRN>")
            .or_else(|| upper_find(&upper, body, "<STMTTRN>"))
            .unwrap_or(text.len());
        let bad = || FlowError::BadFile;
        let posted = leaf(text, &upper, body, end, "DTPOSTED").ok_or_else(bad)?;
        let on = ofx_date(posted)?;
        let amount = leaf(text, &upper, body, end, "TRNAMT").ok_or_else(bad)?;
        let minor = parse_amount(amount, DecimalMark::Dot, params.minor_digits)?;
        let description = leaf(text, &upper, body, end, "NAME")
            .or_else(|| leaf(text, &upper, body, end, "MEMO"))
            .unwrap_or("")
            .to_owned();
        let external = leaf(text, &upper, body, end, "FITID")
            .map(clean)
            .filter(|id| !id.is_empty());
        raws.push(Raw {
            amount: Money::new(minor, currency),
            on,
            description,
            pending: false,
            external,
        });
        cursor = end;
    }
    let closing = match (
        leaf(text, &upper, 0, text.len(), "BALAMT"),
        leaf(text, &upper, 0, text.len(), "DTASOF"),
    ) {
        (Some(amount), Some(as_of)) => {
            let minor = parse_amount(amount, DecimalMark::Dot, params.minor_digits)?;
            let on = ofx_date(as_of)?;
            Some((Money::new(minor, currency), on))
        }
        _ => None,
    };
    finish(ctx, account, raws, closing, params)
}

pub(crate) fn add_total(totals: &mut Vec<CurrencyTotal>, money: Money) -> Result<(), FlowError> {
    match totals.iter_mut().find(|t| t.currency == money.currency) {
        Some(total) => {
            total.minor = total
                .minor
                .checked_add(money.minor)
                .ok_or(FlowError::Overflow)?;
            total.count = total.count.saturating_add(1);
        }
        None => totals.push(CurrencyTotal {
            currency: money.currency,
            minor: money.minor,
            count: 1,
        }),
    }
    Ok(())
}

struct Working {
    entry: PendingEntry,
    from_held: bool,
    consumed: bool,
}

impl Staging {
    /// The account every entry belongs to.
    pub fn account(&self) -> &AccountHandle {
        &self.account
    }

    /// How many entries were read, posted and pending together.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Publish all staged entries together against what the host already holds.
    pub fn publish(self, held: &Held) -> Result<Publication, FlowError> {
        let mut posted_keys: HashSet<EntryKey> = held.posted.iter().cloned().collect();
        let mut working: Vec<Working> = held
            .pending
            .iter()
            .map(|entry| Working {
                entry: entry.clone(),
                from_held: true,
                consumed: false,
            })
            .collect();
        for entry in self.entries.iter().filter(|e| e.pending) {
            if working.iter().any(|w| w.entry.key == entry.key) {
                continue;
            }
            working.push(Working {
                entry: PendingEntry {
                    key: entry.key.clone(),
                    account: self.account.clone(),
                    amount: entry.amount,
                    on: entry.on.clone(),
                    description: entry.description.clone(),
                },
                from_held: false,
                consumed: false,
            });
        }
        let mut insert = Vec::new();
        let mut replaced_pending = Vec::new();
        let mut duplicates_skipped: u32 = 0;
        let mut inserted_total: Vec<CurrencyTotal> = Vec::new();
        for entry in self.entries.iter().filter(|e| !e.pending) {
            if posted_keys.contains(&entry.key) {
                duplicates_skipped = duplicates_skipped.saturating_add(1);
                continue;
            }
            let matched = working.iter_mut().find(|w| {
                !w.consumed
                    && w.entry.account == self.account
                    && (w.entry.key == entry.key
                        || (w.entry.amount == entry.amount
                            && w.entry.description == entry.description
                            && {
                                let lag = entry.on.day_number() - w.entry.on.day_number();
                                (0..=PENDING_WINDOW_DAYS).contains(&lag)
                            }))
            });
            if let Some(found) = matched {
                found.consumed = true;
                if found.from_held {
                    replaced_pending.push(found.entry.key.clone());
                }
            }
            posted_keys.insert(entry.key.clone());
            add_total(&mut inserted_total, entry.amount)?;
            insert.push(PostedEntry {
                key: entry.key.clone(),
                transaction: self.transaction(entry)?,
            });
        }
        let pending = working
            .into_iter()
            .filter(|w| !w.from_held && !w.consumed)
            .map(|w| w.entry)
            .collect();
        Ok(Publication {
            insert,
            pending,
            replaced_pending,
            duplicates_skipped,
            inserted_total,
            closing_balance: self.closing,
            source_file: self.params.source_file,
        })
    }

    fn transaction(&self, entry: &Entry) -> Result<Transaction, FlowError> {
        let params = &self.params;
        Ok(Transaction {
            meta: Meta {
                namespace: self.ctx_namespace.clone(),
                person: self.ctx_person.clone(),
                scope: Scope::Transactions,
                book: params.book,
                source: params.source.clone(),
                source_revision: params.source_revision,
                evidence: params.evidence.clone(),
                effective: Interval {
                    from: Some(entry.on.clone()),
                    to: Some(entry.on.clone()),
                },
                status: Status::Active,
                provenance: Provenance::ImportedFile,
                verification: Verification::SourceVerified,
                retention: params.retention.clone(),
            },
            account: self.account.clone(),
            amount: entry.amount,
            posted_on: entry.on.clone(),
            merchant: entry.merchant.clone(),
            category: None,
            as_of: params.imported_on.clone(),
        })
    }
}
