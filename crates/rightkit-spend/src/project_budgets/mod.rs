//! Per-project spend budgets the owner approves, with short-lived allowances a tool draws on and
//! reports against. The app names the ledger actor and route, the seal key's place in the OS
//! credential store and the words its messages use ([`ProjectBudgets`]), and owns the database
//! path, the on/off setting and how the owner is asked.

use std::fmt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rightkit_db::rusqlite::{self, params, OptionalExtension, Transaction};
use rightkit_db::{DbError, DbOptions, MigrateOptions, Migration};
use serde_json::{json, Value};

use crate::{Allowance as SpendAllowance, Ledger, ReserveOptions, SpendError};

mod approval;
mod cli;
mod command_approval;
mod host;
mod mandates;

pub use cli::{engine_code, run, Cli};
pub use command_approval::{
    EngineApproval, Unapproved, APPROVE_COMMIT_METHOD, APPROVE_OUTCOME_METHOD,
    APPROVE_REQUEST_METHOD,
};
pub use host::{BudgetHost, SWITCH_DEFAULT};
pub use mandates::{Mandates, Payable, MANDATE_SIGNATURE_KIND};

pub const DEFAULT_TTL_SECONDS: i64 = 3600;
pub const MAX_TTL_SECONDS: i64 = 24 * 3600;

/// What the app supplies: the names kept in its ledger and seals, and the words in messages.
#[derive(Debug, Clone, Copy)]
pub struct ProjectBudgets {
    pub actor: &'static str,
    pub route: &'static str,
    pub seal_service: &'static str,
    pub seal_account: &'static str,
    pub seal_domain: &'static [u8],
    pub approval_tool: &'static str,
    /// The app's name as its error messages say it.
    pub product: &'static str,
    /// The budget command as the user types it.
    pub command: &'static str,
}

#[derive(Debug)]
pub struct BudgetError {
    pub code: &'static str,
    pub message: String,
}

impl BudgetError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for BudgetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

impl std::error::Error for BudgetError {}

impl From<rusqlite::Error> for BudgetError {
    fn from(error: rusqlite::Error) -> Self {
        Self::new("storage", format!("budget database: {error}"))
    }
}

impl From<SpendError> for BudgetError {
    fn from(error: SpendError) -> Self {
        Self::new("storage", format!("budget ledger: {error}"))
    }
}

impl From<DbError> for BudgetError {
    fn from(error: DbError) -> Self {
        Self::new("storage", format!("budget database: {error}"))
    }
}

type Result<T> = std::result::Result<T, BudgetError>;

pub fn parse_amount(text: &str, allow_zero: bool) -> Result<i64> {
    crate::parse_decimal_micro(text, allow_zero).ok_or_else(|| {
        BudgetError::new(
            "bad_amount",
            format!(
                "\"{text}\" is not an amount; use a decimal such as 25 or 25.50 (at most 6 decimals, at most {})",
                crate::MAX_WHOLE_UNITS
            ),
        )
    })
}

pub fn format_amount(micros: i64) -> String {
    crate::format_decimal_micro(micros)
}

fn valid_project(project: &str) -> Result<()> {
    if crate::valid_scope_id(project) {
        Ok(())
    } else {
        Err(BudgetError::new(
            "bad_project",
            "a project id is 1 to 64 letters, digits, '.', '_' or '-'",
        ))
    }
}

fn valid_currency(currency: &str) -> Result<String> {
    crate::normalize_currency(currency).ok_or_else(|| {
        BudgetError::new("bad_currency", "a currency is a 3-letter code such as USD")
    })
}

fn valid_report_id(id: &str) -> Result<()> {
    if crate::valid_report_id(id) {
        Ok(())
    } else {
        Err(BudgetError::new(
            "bad_report_id",
            "a report id is 1 to 128 visible characters without spaces",
        ))
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

fn new_id(prefix: &str) -> Result<String> {
    let mut bytes = [0u8; 8];
    rightkit_crypto::random_fill(&mut bytes)
        .map_err(|_| BudgetError::new("storage", "the system random source failed"))?;
    let hex = rightkit_fs::digest::hex(&bytes);
    Ok(format!("{prefix}_{hex}"))
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS budgets(
  id TEXT PRIMARY KEY,
  project TEXT NOT NULL,
  currency TEXT NOT NULL,
  limit_micros INTEGER NOT NULL CHECK(limit_micros > 0),
  spent_micros INTEGER NOT NULL DEFAULT 0 CHECK(spent_micros >= 0),
  created_at INTEGER NOT NULL,
  approved_at INTEGER
);
CREATE INDEX IF NOT EXISTS budgets_project ON budgets(project);
CREATE TABLE IF NOT EXISTS budget_seals(
  budget_id TEXT PRIMARY KEY REFERENCES budgets(id),
  seal TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS allowances(
  id TEXT PRIMARY KEY,
  budget_id TEXT NOT NULL REFERENCES budgets(id),
  amount_micros INTEGER NOT NULL CHECK(amount_micros > 0),
  spent_micros INTEGER NOT NULL DEFAULT 0 CHECK(spent_micros >= 0),
  issued_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  closed_at INTEGER,
  reservation_id TEXT
);
CREATE INDEX IF NOT EXISTS allowances_budget ON allowances(budget_id);
CREATE TABLE IF NOT EXISTS reports(
  report_id TEXT PRIMARY KEY,
  allowance_id TEXT NOT NULL REFERENCES allowances(id),
  spent_micros INTEGER NOT NULL CHECK(spent_micros >= 0),
  reported_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS audit(
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  at INTEGER NOT NULL,
  action TEXT NOT NULL,
  budget_id TEXT,
  allowance_id TEXT,
  detail TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS audit_no_update BEFORE UPDATE ON audit
  BEGIN SELECT RAISE(ABORT, 'audit is append-only'); END;
CREATE TRIGGER IF NOT EXISTS audit_no_delete BEFORE DELETE ON audit
  BEGIN SELECT RAISE(ABORT, 'audit is append-only'); END;
CREATE TRIGGER IF NOT EXISTS reports_no_update BEFORE UPDATE ON reports
  BEGIN SELECT RAISE(ABORT, 'reports are append-only'); END;
CREATE TRIGGER IF NOT EXISTS reports_no_delete BEFORE DELETE ON reports
  BEGIN SELECT RAISE(ABORT, 'reports are append-only'); END;
";

const MIGRATIONS: &[Migration] = &[Migration::sql(1, "budgets_v1", SCHEMA)];

struct Budget {
    id: String,
    project: String,
    currency: String,
    limit: i64,
    created_at: i64,
    approved_at: Option<i64>,
}

const BUDGET_COLUMNS: &str = "id, project, currency, limit_micros, created_at, approved_at";
/// The price version written with every reservation of a budget; one scheme exists.
const PRICE_VERSION: &str = "1";

fn budget_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Budget> {
    Ok(Budget {
        id: row.get(0)?,
        project: row.get(1)?,
        currency: row.get(2)?,
        limit: row.get(3)?,
        created_at: row.get(4)?,
        approved_at: row.get(5)?,
    })
}

fn ledger_allowance(ledger: &Ledger, budget: &Budget) -> Result<SpendAllowance> {
    ledger
        .allowance(&budget.project, &budget.id)?
        .ok_or_else(|| {
            BudgetError::new(
                "storage",
                format!("budget {} has no ledger allowance", budget.id),
            )
        })
}

fn partial_open(tx: &Transaction<'_>, budget_id: &str) -> Result<i64> {
    Ok(tx.query_row(
        "SELECT COALESCE(SUM(spent_micros), 0) FROM allowances WHERE budget_id = ?1 AND closed_at IS NULL",
        params![budget_id],
        |row| row.get(0),
    )?)
}

fn spent_of(ledger: &Ledger, tx: &Transaction<'_>, budget: &Budget) -> Result<i64> {
    let allowance = ledger_allowance(ledger, budget)?;
    Ok(allowance
        .committed_micro
        .saturating_add(partial_open(tx, &budget.id)?))
}

fn available(ledger: &Ledger, budget: &Budget) -> Result<i64> {
    let allowance = ledger_allowance(ledger, budget)?;
    Ok(budget
        .limit
        .saturating_sub(allowance.committed_micro)
        .saturating_sub(allowance.reserved_micro)
        .max(0))
}

fn close_in(
    ledger: &Ledger,
    tx: &Transaction<'_>,
    allowance_id: &str,
    reservation_id: &str,
    spent: i64,
    at: i64,
) -> Result<()> {
    ledger.commit_in(tx, reservation_id, spent)?;
    tx.execute(
        "UPDATE allowances SET closed_at = ?2 WHERE id = ?1 AND closed_at IS NULL",
        params![allowance_id, at],
    )?;
    Ok(())
}

fn audit(
    tx: &Transaction<'_>,
    at: i64,
    action: &str,
    budget_id: Option<&str>,
    allowance_id: Option<&str>,
    detail: &Value,
) -> Result<()> {
    tx.execute(
        "INSERT INTO audit(at, action, budget_id, allowance_id, detail) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![at, action, budget_id, allowance_id, detail.to_string()],
    )?;
    Ok(())
}

fn budget_json(ledger: &Ledger, tx: &Transaction<'_>, budget: &Budget) -> Result<Value> {
    let allowance = ledger_allowance(ledger, budget)?;
    let partial = partial_open(tx, &budget.id)?;
    let spent = allowance.committed_micro.saturating_add(partial);
    let held = allowance.reserved_micro.saturating_sub(partial).max(0);
    let free = available(ledger, budget)?;
    Ok(json!({
        "id": budget.id,
        "project": budget.project,
        "currency": budget.currency,
        "limit": format_amount(budget.limit),
        "spent": format_amount(spent),
        "reserved": format_amount(held),
        "available": format_amount(free),
        "approved": budget.approved_at.is_some(),
        "approvedAt": budget.approved_at,
        "createdAt": budget.created_at,
    }))
}

fn find_budget(tx: &Transaction<'_>, id: &str) -> Result<Budget> {
    tx.query_row(
        &format!("SELECT {BUDGET_COLUMNS} FROM budgets WHERE id = ?1"),
        params![id],
        budget_from_row,
    )
    .optional()?
    .ok_or_else(|| BudgetError::new("unknown_budget", format!("no budget {id}")))
}

fn seal_unavailable(why: impl fmt::Display) -> BudgetError {
    BudgetError::new(
        "seal_unavailable",
        format!("the budget seal key is not available in the OS credential store: {why}"),
    )
}

fn load_seal_key(config: &ProjectBudgets) -> Result<Vec<u8>> {
    let namespace = rightkit_credentials::Namespace::new(config.seal_service.to_string())
        .map_err(seal_unavailable)?;
    let store = rightkit_credentials::Store::open(rightkit_credentials::Config::new(namespace));
    if !store.is_durable() {
        return Err(seal_unavailable("the store is guarded or unavailable"));
    }
    let (secret, _created) = store
        .get_or_create_key(config.seal_account, 32)
        .map_err(seal_unavailable)?;
    Ok(secret.expose_bytes().to_vec())
}

fn seal_message(domain: &[u8], budget: &Budget, approved_at: i64) -> Vec<u8> {
    crate::length_prefixed_message(
        domain,
        &[
            budget.id.as_bytes(),
            budget.project.as_bytes(),
            budget.limit.to_string().as_bytes(),
            budget.currency.as_bytes(),
            approved_at.to_string().as_bytes(),
        ],
    )
}

fn seal_holds(tx: &Transaction<'_>, domain: &[u8], key: &[u8], budget: &Budget) -> Result<bool> {
    let Some(approved_at) = budget.approved_at else {
        return Ok(false);
    };
    let stored: Option<String> = tx
        .query_row(
            "SELECT seal FROM budget_seals WHERE budget_id = ?1",
            params![budget.id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(tag) = stored.as_deref().and_then(rightkit_fs::digest::unhex) else {
        return Ok(false);
    };
    Ok(rightkit_crypto::ct_eq(
        &rightkit_crypto::hmac_sha256(key, &seal_message(domain, budget, approved_at)),
        &tag,
    ))
}

/// What an owner approval of a budget commits to, under the app's approval tool name.
pub fn approval_bind(tool: &str, id: &str, project: &str, currency: &str, limit: &str) -> String {
    rightkit_approvals::bind_of(&[
        tool.as_bytes(),
        id.as_bytes(),
        project.as_bytes(),
        currency.as_bytes(),
        limit.as_bytes(),
    ])
}

const SUPPORTED_USER_VERSION: i64 = 1;

const STORE_TABLES: [&str; 5] = ["reports", "allowances", "budget_seals", "budgets", "audit"];

fn clear_store_without_rows(path: &Path) -> rusqlite::Result<bool> {
    let mut conn = rusqlite::Connection::open(path)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)?;
    // A newer build's store is refused untouched; only an older empty one is cleared.
    let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version >= SUPPORTED_USER_VERSION {
        return Ok(false);
    }
    let mut found = Vec::new();
    for table in STORE_TABLES {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [table],
            |row| row.get(0),
        )?;
        if !exists {
            continue;
        }
        let used: bool = tx.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM {table})"),
            [],
            |row| row.get(0),
        )?;
        if used {
            return Ok(false);
        }
        found.push(table);
    }
    for table in found {
        tx.execute_batch(&format!("DROP TABLE {table}"))?;
    }
    tx.pragma_update(None, "user_version", 0)?;
    tx.commit()?;
    Ok(true)
}

fn check(path: &Path) -> crate::StoreCheck {
    crate::check_store(
        path,
        "budgets",
        SUPPORTED_USER_VERSION,
        ("allowances", "reservation_id"),
    )
}

fn refuse_unsupported_store(path: &Path, product: &str) -> Result<()> {
    let checked = match check(path) {
        crate::StoreCheck::Unsupported(_) if clear_store_without_rows(path)? => check(path),
        checked => checked,
    };
    match checked {
        crate::StoreCheck::Supported => Ok(()),
        crate::StoreCheck::Unsupported(why) => Err(BudgetError::new(
            "store_unsupported",
            format!(
                "{} was written by another {product} build ({why}) and is not upgraded; it is left untouched. \
                 To start an empty budget store, move it aside (for example `mv \"{}\" \"{}.old\"`); \
                 its budgets, seals and audit are not carried over",
                path.display(),
                path.display(),
                path.display()
            ),
        )),
        crate::StoreCheck::Unreadable(error) => Err(BudgetError::new(
            "storage",
            format!(
                "{} could not be read as a budget store: {error}",
                path.display()
            ),
        )),
    }
}

pub struct Store {
    ledger: Ledger,
    key: Option<Vec<u8>>,
    config: ProjectBudgets,
}

impl Store {
    pub fn open_at(path: &Path, config: ProjectBudgets) -> Result<Store> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| BudgetError::new("storage", format!("state folder: {e}")))?;
        }
        refuse_unsupported_store(path, config.product)?;
        let mut options = DbOptions::new(path);
        options.foreign_keys = true;
        let (conn, _) = options.open_writer_migrated(MIGRATIONS, &MigrateOptions::default())?;
        let ledger = Ledger::attach(conn)?
            .with_overrun_gate(false)
            .with_actor(config.actor);
        Ok(Store {
            ledger,
            key: None,
            config,
        })
    }

    fn settle_expired(&mut self, at: i64) -> Result<()> {
        let due: Vec<(String, String, String, i64, i64)> = {
            let mut statement = self.ledger.connection().prepare(
                "SELECT id, budget_id, reservation_id, spent_micros, amount_micros FROM allowances \
                 WHERE closed_at IS NULL AND expires_at <= ?1 AND reservation_id IS NOT NULL \
                 ORDER BY issued_at, id",
            )?;
            let rows: Vec<(String, String, String, i64, i64)> = statement
                .query_map(params![at], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                })?
                .collect::<rusqlite::Result<_>>()?;
            rows
        };
        for (allowance_id, budget_id, reservation, spent, granted) in due {
            let tx = self.ledger.begin()?;
            // No final report: what was granted may have been spent. It stays booked as billed with an
            // unknown cost, unless the reports already passed it.
            let unknown = spent < granted;
            if unknown {
                self.ledger.commit_unknown_in(
                    &tx,
                    &reservation,
                    Some("allowance expired without a final report"),
                )?;
                tx.execute(
                    "UPDATE allowances SET closed_at = ?2 WHERE id = ?1 AND closed_at IS NULL",
                    params![allowance_id, at],
                )?;
            } else {
                close_in(&self.ledger, &tx, &allowance_id, &reservation, spent, at)?;
            }
            audit(
                &tx,
                at,
                "expire",
                Some(&budget_id),
                Some(&allowance_id),
                &json!({"spent": format_amount(spent), "unknown": unknown}),
            )?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn create(&mut self, project: &str, amount: &str, currency: &str) -> Result<Value> {
        valid_project(project)?;
        let currency = valid_currency(currency)?;
        let limit = parse_amount(amount, false)?;
        let id = new_id("bud")?;
        let at = now();
        let tx = self.ledger.begin()?;
        tx.execute(
            "INSERT INTO budgets(id, project, currency, limit_micros, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, project, currency, limit, at],
        )?;
        self.ledger
            .set_allowance_in(&tx, project, &id, limit, None)?;
        audit(
            &tx,
            at,
            "create",
            Some(&id),
            None,
            &json!({"project": project, "currency": currency, "limit": format_amount(limit)}),
        )?;
        let budget = find_budget(&tx, &id)?;
        let out = budget_json(&self.ledger, &tx, &budget)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn show(&mut self, id: &str) -> Result<Value> {
        let at = now();
        self.settle_expired(at)?;
        let tx = self.ledger.begin()?;
        let budget = find_budget(&tx, id)?;
        let out = budget_json(&self.ledger, &tx, &budget)?;
        tx.commit()?;
        Ok(out)
    }

    fn key(&mut self) -> Result<Vec<u8>> {
        if let Some(key) = &self.key {
            return Ok(key.clone());
        }
        let key = load_seal_key(&self.config)?;
        self.key = Some(key.clone());
        Ok(key)
    }

    pub fn approve(&mut self, id: &str, approver: &str, expected_bind: &str) -> Result<Value> {
        let key = self.key()?;
        let at = now();
        let tx = self.ledger.begin()?;
        let budget = find_budget(&tx, id)?;
        if budget.approved_at.is_none() {
            let bind = approval_bind(
                self.config.approval_tool,
                &budget.id,
                &budget.project,
                &budget.currency,
                &format_amount(budget.limit),
            );
            if bind != expected_bind {
                return Err(BudgetError::new(
                    "budget_changed",
                    "the budget is not the one the owner approved; nothing was approved",
                ));
            }
            let changed = tx.execute(
                "UPDATE budgets SET approved_at = ?2 WHERE id = ?1 AND approved_at IS NULL",
                params![id, at],
            )?;
            if changed == 1 {
                let tag = rightkit_crypto::hmac_sha256(
                    &key,
                    &seal_message(self.config.seal_domain, &budget, at),
                );
                tx.execute(
                    "INSERT OR REPLACE INTO budget_seals(budget_id, seal) VALUES (?1, ?2)",
                    params![id, rightkit_fs::digest::hex(&tag)],
                )?;
                audit(
                    &tx,
                    at,
                    "approve",
                    Some(id),
                    None,
                    &json!({"by": approver, "limit": format_amount(budget.limit)}),
                )?;
            }
        }
        let budget = find_budget(&tx, id)?;
        let out = budget_json(&self.ledger, &tx, &budget)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn list(&mut self) -> Result<Value> {
        let at = now();
        self.settle_expired(at)?;
        let tx = self.ledger.begin()?;
        let mut statement = tx.prepare(&format!(
            "SELECT {BUDGET_COLUMNS} FROM budgets ORDER BY created_at, id"
        ))?;
        let budgets: Vec<Budget> = statement
            .query_map([], budget_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        drop(statement);
        let rows = budgets
            .iter()
            .map(|budget| budget_json(&self.ledger, &tx, budget))
            .collect::<Result<Vec<_>>>()?;
        tx.commit()?;
        Ok(json!({ "budgets": rows }))
    }

    pub fn issue(
        &mut self,
        project: &str,
        amount: Option<&str>,
        ttl_seconds: Option<i64>,
    ) -> Result<Value> {
        valid_project(project)?;
        let wanted = amount.map(|a| parse_amount(a, false)).transpose()?;
        let ttl = ttl_seconds.unwrap_or(DEFAULT_TTL_SECONDS);
        if !(1..=MAX_TTL_SECONDS).contains(&ttl) {
            return Err(BudgetError::new(
                "bad_ttl",
                format!("an allowance lasts 1 to {MAX_TTL_SECONDS} seconds"),
            ));
        }
        let id = new_id("alw")?;
        let key = self.key()?;
        let at = now();
        self.settle_expired(at)?;
        let tx = self.ledger.begin()?;
        let mut statement = tx.prepare(&format!(
            "SELECT {BUDGET_COLUMNS} FROM budgets WHERE project = ?1 ORDER BY created_at, id"
        ))?;
        let budgets: Vec<Budget> = statement
            .query_map(params![project], budget_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        drop(statement);
        if budgets.is_empty() {
            return Err(BudgetError::new(
                "no_budget",
                format!(
                    "project {project} has no budget; `{} create` one",
                    self.config.command
                ),
            ));
        }
        let approved: Vec<&Budget> = budgets.iter().filter(|b| b.approved_at.is_some()).collect();
        if approved.is_empty() {
            return Err(BudgetError::new(
                "not_approved",
                format!("project {project} has no approved budget; the owner must approve one"),
            ));
        }
        let mut sealed: Vec<&Budget> = Vec::new();
        let mut broken: Vec<&str> = Vec::new();
        for budget in approved {
            if seal_holds(&tx, self.config.seal_domain, &key, budget)? {
                sealed.push(budget);
            } else {
                broken.push(&budget.id);
            }
        }
        if sealed.is_empty() {
            return Err(BudgetError::new(
                "seal_invalid",
                format!(
                    "budget {} failed its seal: the database was changed outside {}, so nothing is issued; create and approve a new budget",
                    broken.join(", "),
                    self.config.product
                ),
            ));
        }
        let approved = sealed;
        let mut chosen: Option<(&Budget, i64)> = None;
        let mut most = 0;
        for budget in approved {
            let free = available(&self.ledger, budget)?;
            most = most.max(free);
            let fits = match wanted {
                Some(w) => free >= w,
                None => free > 0,
            };
            if fits {
                chosen = Some((budget, wanted.unwrap_or(free)));
                break;
            }
        }
        let Some((budget, granted)) = chosen else {
            return Err(if most == 0 {
                BudgetError::new(
                    "exhausted",
                    format!("project {project} has no allowance left to issue"),
                )
            } else {
                BudgetError::new(
                    "over_budget",
                    format!(
                        "project {project} has only {} available",
                        format_amount(most)
                    ),
                )
            });
        };
        let expires = at.saturating_add(ttl);
        let options = ReserveOptions::default().currency(budget.currency.clone());
        let outcome = self.ledger.reserve_in(
            &tx,
            &budget.project,
            &id,
            &budget.id,
            self.config.route,
            PRICE_VERSION,
            granted,
            &options,
        )?;
        let reservation = outcome.reservation.reservation_id.clone();
        self.ledger.mark_in_flight_in(&tx, &reservation)?;
        tx.execute(
            "INSERT INTO allowances(id, budget_id, amount_micros, issued_at, expires_at, reservation_id) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, budget.id, granted, at, expires, reservation],
        )?;
        audit(
            &tx,
            at,
            "issue",
            Some(&budget.id),
            Some(&id),
            &json!({"project": project, "amount": format_amount(granted), "expiresAt": expires}),
        )?;
        let out = json!({
            "id": id,
            "project": budget.project,
            "budget": budget.id,
            "currency": budget.currency,
            "remaining": format_amount(granted),
            "remainingMicros": granted,
            "issuedAt": at,
            "expiresAt": expires,
        });
        tx.commit()?;
        Ok(out)
    }

    pub fn report(
        &mut self,
        allowance_id: &str,
        spent: &str,
        report_id: &str,
        final_report: bool,
    ) -> Result<Value> {
        let spent = parse_amount(spent, true)?;
        valid_report_id(report_id)?;
        let at = now();
        let tx = self.ledger.begin()?;
        let previous: Option<(String, i64)> = tx
            .query_row(
                "SELECT allowance_id, spent_micros FROM reports WHERE report_id = ?1",
                params![report_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let duplicate = match previous {
            Some((prior_allowance, prior_spent)) => {
                if prior_allowance != allowance_id || prior_spent != spent {
                    return Err(BudgetError::new(
                        "report_conflict",
                        format!(
                            "report {report_id} was already recorded for allowance {prior_allowance} with spend {}",
                            format_amount(prior_spent)
                        ),
                    ));
                }
                true
            }
            None => false,
        };
        let (budget_id, amount, allowance_spent, closed_at, reservation): (
            String,
            i64,
            i64,
            Option<i64>,
            Option<String>,
        ) = tx
            .query_row(
                "SELECT budget_id, amount_micros, spent_micros, closed_at, reservation_id FROM allowances WHERE id = ?1",
                params![allowance_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
            )
            .optional()?
            .ok_or_else(|| {
                BudgetError::new("unknown_allowance", format!("no allowance {allowance_id}"))
            })?;
        let budget = find_budget(&tx, &budget_id)?;
        let mut closed = closed_at;
        let mut allowance_now = allowance_spent;
        if !duplicate {
            let overflow = || BudgetError::new("bad_amount", "the spend overflows the totals");
            allowance_now = allowance_spent.checked_add(spent).ok_or_else(overflow)?;
            tx.execute(
                "INSERT INTO reports(report_id, allowance_id, spent_micros, reported_at) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![report_id, allowance_id, spent, at],
            )?;
            tx.execute(
                "UPDATE allowances SET spent_micros = ?2 WHERE id = ?1",
                params![allowance_id, allowance_now],
            )?;
        }
        if final_report && closed.is_none() {
            let reservation = reservation.clone().ok_or_else(|| {
                BudgetError::new(
                    "storage",
                    format!("allowance {allowance_id} has no ledger reservation"),
                )
            })?;
            close_in(
                &self.ledger,
                &tx,
                allowance_id,
                &reservation,
                allowance_now,
                at,
            )?;
            closed = Some(at);
            audit(
                &tx,
                at,
                if duplicate { "close" } else { "report" },
                Some(&budget_id),
                Some(allowance_id),
                &json!({"reportId": report_id, "duplicate": duplicate, "final": true}),
            )?;
        } else if !duplicate {
            audit(
                &tx,
                at,
                "report",
                Some(&budget_id),
                Some(allowance_id),
                &json!({
                    "reportId": report_id,
                    "spent": format_amount(spent),
                    "allowanceSpent": format_amount(allowance_now),
                    "final": false,
                }),
            )?;
        }
        let budget_spent = spent_of(&self.ledger, &tx, &budget)?;
        let out = json!({
            "reportId": report_id,
            "duplicate": duplicate,
            "allowance": allowance_id,
            "budget": budget.id,
            "project": budget.project,
            "currency": budget.currency,
            "spent": format_amount(spent),
            "allowanceSpent": format_amount(allowance_now),
            "allowanceRemaining": format_amount((amount - allowance_now).max(0)),
            "allowanceClosed": closed.is_some(),
            "budgetSpent": format_amount(budget_spent),
            "budgetRemaining": format_amount((budget.limit - budget_spent).max(0)),
            "overrun": allowance_now > amount || budget_spent > budget.limit,
        });
        tx.commit()?;
        Ok(out)
    }

    pub fn audit_log(&mut self, budget_id: Option<&str>, limit: usize) -> Result<Value> {
        let limit = i64::try_from(limit.clamp(1, 1000)).unwrap_or(1000);
        let tx = self.ledger.begin()?;
        let mut statement = tx.prepare(
            "SELECT seq, at, action, budget_id, allowance_id, detail FROM audit \
             WHERE (?1 IS NULL OR budget_id = ?1) ORDER BY seq DESC LIMIT ?2",
        )?;
        let rows: Vec<Value> = statement
            .query_map(params![budget_id, limit], |row| {
                let detail: String = row.get(5)?;
                Ok(json!({
                    "seq": row.get::<_, i64>(0)?,
                    "at": row.get::<_, i64>(1)?,
                    "action": row.get::<_, String>(2)?,
                    "budget": row.get::<_, Option<String>>(3)?,
                    "allowance": row.get::<_, Option<String>>(4)?,
                    "detail": serde_json::from_str::<Value>(&detail).unwrap_or(Value::Null),
                }))
            })?
            .collect::<rusqlite::Result<_>>()?;
        drop(statement);
        tx.commit()?;
        Ok(json!({ "audit": rows }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: ProjectBudgets = ProjectBudgets {
        actor: "host",
        route: "host.budget",
        seal_service: "host.budget-seal",
        seal_account: "budget-seal-v1",
        seal_domain: b"host.budget.seal.v1",
        approval_tool: "budget.approve",
        product: "Host",
        command: "host budget",
    };

    #[test]
    fn an_empty_store_from_a_newer_build_is_refused_and_left_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("budgets.sqlite3");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE budgets(id TEXT); PRAGMA user_version = 2;")
            .unwrap();
        match Store::open_at(&path, CONFIG) {
            Err(error) => assert_eq!(error.code, "store_unsupported"),
            Ok(_) => panic!("a newer build's store was opened"),
        }
        let conn = rusqlite::Connection::open(&path).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 2);
        let kept: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'budgets')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(kept);
    }

    #[test]
    fn a_created_budget_is_listed_audited_and_not_approved() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_at(&dir.path().join("budgets.sqlite3"), CONFIG).unwrap();
        let made = store.create("web", "25.50", "usd").unwrap();
        assert_eq!(made["limit"], "25.50");
        assert_eq!(made["currency"], "USD");
        assert_eq!(made["approved"], false);
        let listed = store.list().unwrap();
        assert_eq!(listed["budgets"][0]["id"], made["id"]);
        let log = store.audit_log(None, 10).unwrap();
        assert_eq!(log["audit"][0]["action"], "create");
    }

    #[test]
    fn an_allowance_that_expires_unreported_is_not_free_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_at(&dir.path().join("budgets.sqlite3"), CONFIG).unwrap();
        let made = store.create("web", "100", "USD").unwrap();
        let budget_id = made["id"].as_str().unwrap().to_string();
        let granted = parse_amount("10", false).unwrap();
        // As `issue` writes it; issuing itself needs an approval sealed in the OS credential store.
        let tx = store.ledger.begin().unwrap();
        let options = ReserveOptions::default().currency("USD".to_string());
        let reservation = store
            .ledger
            .reserve_in(
                &tx,
                "web",
                "alw_1",
                &budget_id,
                CONFIG.route,
                PRICE_VERSION,
                granted,
                &options,
            )
            .unwrap()
            .reservation
            .reservation_id;
        store.ledger.mark_in_flight_in(&tx, &reservation).unwrap();
        tx.execute(
            "INSERT INTO allowances(id, budget_id, amount_micros, issued_at, expires_at, reservation_id) \
             VALUES ('alw_1', ?1, ?2, 0, 1, ?3)",
            params![budget_id, granted, reservation],
        )
        .unwrap();
        tx.commit().unwrap();

        store.settle_expired(2).unwrap();

        let tx = store.ledger.begin().unwrap();
        let budget = find_budget(&tx, &budget_id).unwrap();
        assert_eq!(spent_of(&store.ledger, &tx, &budget).unwrap(), granted);
    }

    #[test]
    fn bad_input_is_refused_with_its_code() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_at(&dir.path().join("budgets.sqlite3"), CONFIG).unwrap();
        assert_eq!(
            store.create("a b", "1", "USD").unwrap_err().code,
            "bad_project"
        );
        assert_eq!(
            store.create("web", "0", "USD").unwrap_err().code,
            "bad_amount"
        );
        assert_eq!(
            store.create("web", "1", "US").unwrap_err().code,
            "bad_currency"
        );
        assert_eq!(store.show("bud_none").unwrap_err().code, "unknown_budget");
    }
}
