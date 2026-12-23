//! The mandate journal: signed spending mandates kept in SQLite, and the payments made under them.

use std::fmt;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rightkit_approvals::mandate::{
    release_payment, reserve_payment, settle_payment, Mandate, MandateLedger, MandateStore,
    Payment, Period, Proposal, Verdict,
};
use rightkit_approvals::Refusal as ApprovalRefusal;
use rightkit_db::rusqlite::{self, params, OptionalExtension};
use rightkit_db::{DbOptions, MigrateOptions, Migration};
use serde_json::{json, Value};

use super::{new_id, BudgetError, Result};

const MANDATE_SCHEMA: &str =
    "CREATE TABLE IF NOT EXISTS mandates(id TEXT PRIMARY KEY, ledger TEXT NOT NULL);";

const MANDATE_MIGRATIONS: &[Migration] = &[Migration::sql(1, "mandates_v1", MANDATE_SCHEMA)];

pub const MANDATE_SIGNATURE_KIND: &str = "mandate";

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn mandate_storage(why: impl fmt::Display) -> ApprovalRefusal {
    ApprovalRefusal::new("storage", format!("the mandate journal failed: {why}"))
}

fn approval_error(refusal: ApprovalRefusal) -> BudgetError {
    BudgetError::new(refusal.code, refusal.message)
}

fn mandate_invalid(message: impl Into<String>) -> BudgetError {
    BudgetError::new("mandate_invalid", message)
}

pub struct Mandates {
    conn: Mutex<rusqlite::Connection>,
}

impl Mandates {
    pub fn open_at(path: &Path) -> Result<Mandates> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| BudgetError::new("storage", format!("state folder: {e}")))?;
        }
        let mut options = DbOptions::new(path);
        options.foreign_keys = true;
        let (conn, _) =
            options.open_writer_migrated(MANDATE_MIGRATIONS, &MigrateOptions::default())?;
        Ok(Mandates {
            conn: Mutex::new(conn),
        })
    }

    fn ledgers(&self) -> std::result::Result<Vec<MandateLedger>, ApprovalRefusal> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut statement = conn
            .prepare("SELECT ledger FROM mandates ORDER BY id")
            .map_err(mandate_storage)?;
        let rows: Vec<String> = statement
            .query_map([], |row| row.get(0))
            .map_err(mandate_storage)?
            .collect::<rusqlite::Result<_>>()
            .map_err(mandate_storage)?;
        rows.iter()
            .map(|text| serde_json::from_str(text).map_err(mandate_storage))
            .collect()
    }

    pub fn find(
        &self,
        action: &str,
        target: &str,
        currency: &str,
        now_ms: u64,
    ) -> std::result::Result<Option<String>, ApprovalRefusal> {
        Ok(self
            .ledgers()?
            .into_iter()
            .filter(|l| {
                let m = &l.mandate;
                m.action == action
                    && m.target == target
                    && m.currency == currency
                    && m.expires_ms >= now_ms
                    && m.signature.as_deref().is_some_and(|s| !s.trim().is_empty())
            })
            .max_by_key(|l| l.remaining_minor(now_ms))
            .map(|l| l.mandate.id))
    }
}

impl MandateStore for Mandates {
    fn insert(&self, ledger: &MandateLedger) -> std::result::Result<(), ApprovalRefusal> {
        let text = serde_json::to_string(ledger).map_err(mandate_storage)?;
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        match conn.execute(
            "INSERT INTO mandates(id, ledger) VALUES (?1, ?2)",
            params![ledger.mandate.id, text],
        ) {
            Ok(_) => Ok(()),
            Err(rusqlite::Error::SqliteFailure(failure, _))
                if failure.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Err(ApprovalRefusal::new(
                    "mandate_exists",
                    "a mandate with this id is already in the journal",
                ))
            }
            Err(error) => Err(mandate_storage(error)),
        }
    }

    fn get(&self, id: &str) -> std::result::Result<Option<MandateLedger>, ApprovalRefusal> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let text: Option<String> = conn
            .query_row(
                "SELECT ledger FROM mandates WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(mandate_storage)?;
        text.map(|t| serde_json::from_str(&t).map_err(mandate_storage))
            .transpose()
    }

    fn update(
        &self,
        id: &str,
        change: &mut dyn FnMut(&mut MandateLedger) -> bool,
    ) -> std::result::Result<bool, ApprovalRefusal> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(mandate_storage)?;
        let text: Option<String> = tx
            .query_row(
                "SELECT ledger FROM mandates WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(mandate_storage)?;
        let Some(text) = text else {
            return Ok(false);
        };
        let mut ledger: MandateLedger = serde_json::from_str(&text).map_err(mandate_storage)?;
        if change(&mut ledger) {
            let text = serde_json::to_string(&ledger).map_err(mandate_storage)?;
            tx.execute(
                "UPDATE mandates SET ledger = ?2 WHERE id = ?1",
                params![id, text],
            )
            .map_err(mandate_storage)?;
            tx.commit().map_err(mandate_storage)?;
        }
        Ok(true)
    }
}

pub struct Payable<'a> {
    pub action: &'a str,
    pub target: &'a str,
    pub currency: &'a str,
    pub amount_minor: u64,
    pub effect_key: &'a str,
    pub computer: &'a str,
}

impl Mandates {
    /// Journals an unsigned mandate made from `fields` for `executor`.
    pub fn propose(&self, fields: &Value, executor: &str) -> Result<Value> {
        let text = |key: &str| -> Result<String> {
            fields[key]
                .as_str()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .ok_or_else(|| mandate_invalid(format!("{key} is required")))
        };
        let number = |key: &str| -> Result<u64> {
            fields[key]
                .as_u64()
                .ok_or_else(|| mandate_invalid(format!("{key} is a whole number")))
        };
        let period: Period = serde_json::from_value(fields["period"].clone())
            .map_err(|_| mandate_invalid("period is a rolling window or a fixed span"))?;
        let mandate = Mandate {
            id: new_id("man")?,
            words: text("words")?,
            action: text("action")?,
            target: text("target")?,
            currency: text("currency")?.to_ascii_uppercase(),
            per_act_minor: number("perActMinor")?,
            cumulative_minor: number("cumulativeMinor")?,
            period,
            executor: executor.to_string(),
            created_ms: now_ms(),
            expires_ms: number("expiresMs")?,
            revision: 1,
            signature: None,
        };
        let ledger = MandateLedger::new(mandate).map_err(approval_error)?;
        self.insert(&ledger).map_err(approval_error)?;
        let mandate = &ledger.mandate;
        Ok(json!({
            "id": mandate.id,
            "digest": mandate.digest(),
            "revision": mandate.revision,
            "executor": mandate.executor,
            "signatureKind": MANDATE_SIGNATURE_KIND,
            "preview": mandate.preview(),
            "signed": false,
        }))
    }

    /// Keeps the seal `seal` makes for the mandate. An already signed mandate is left as it is
    /// and `seal` is not called.
    pub fn sign(
        &self,
        id: &str,
        seal: impl FnOnce(&Mandate) -> std::result::Result<String, ApprovalRefusal>,
    ) -> Result<Value> {
        let ledger = self
            .get(id)
            .map_err(approval_error)?
            .ok_or_else(|| BudgetError::new("mandate_unknown", "no such mandate in this journal"))?;
        if ledger.mandate.signature.is_some() {
            return Ok(json!({"id": id, "signed": true}));
        }
        let seal = seal(&ledger.mandate).map_err(approval_error)?;
        let digest = ledger.mandate.digest();
        let mut applied = false;
        self.update(id, &mut |held| {
            applied = held.mandate.signature.is_none() && held.mandate.digest() == digest;
            if applied {
                held.mandate.signature = Some(seal.clone());
            }
            applied
        })
        .map_err(approval_error)?;
        if !applied {
            return Err(BudgetError::new(
                "mandate_changed",
                "the mandate is not the one that was signed; nothing was signed",
            ));
        }
        Ok(json!({"id": id, "signed": true}))
    }

    /// Reserves a payment under the best signed mandate that covers it. `signed` re-checks the
    /// mandate's seal.
    pub fn pay(
        &self,
        payable: &Payable<'_>,
        executor_reachable: bool,
        signed: &dyn Fn(&Mandate) -> std::result::Result<(), ApprovalRefusal>,
    ) -> Result<Value> {
        let now = now_ms();
        let currency = payable.currency.to_ascii_uppercase();
        let Some(id) = self
            .find(payable.action, payable.target, &currency, now)
            .map_err(approval_error)?
        else {
            return Ok(json!({"decision": "no_mandate"}));
        };
        let proposal = Proposal {
            action: payable.action.to_string(),
            target: payable.target.to_string(),
            currency,
            amount_minor: payable.amount_minor,
            computer: payable.computer.to_string(),
        };
        let payment = reserve_payment(
            self,
            &id,
            payable.effect_key,
            &proposal,
            executor_reachable,
            signed,
            now,
        )
        .map_err(approval_error)?;
        Ok(match payment {
            Payment::Reserved(reservation) => json!({
                "decision": "pay",
                "mandate": id,
                "effectKey": reservation.effect_key,
                "amountMinor": reservation.amount_minor,
            }),
            Payment::Refused(Verdict::Exceeds(why)) => json!({
                "decision": "flag",
                "mandate": id,
                "why": serde_json::to_value(why).unwrap_or(Value::Null),
            }),
            Payment::Refused(verdict) => json!({
                "decision": "refuse",
                "mandate": id,
                "why": serde_json::to_value(verdict).unwrap_or(Value::Null),
            }),
            Payment::Forward { executor } => json!({"decision": "forward", "executor": executor}),
            Payment::Wait { executor } => json!({"decision": "wait", "executor": executor}),
        })
    }

    pub fn settle(&self, id: &str, effect_key: &str, actual_minor: u64) -> Result<Value> {
        let done = settle_payment(self, id, effect_key, actual_minor).map_err(approval_error)?;
        Ok(json!({"mandate": id, "effectKey": done.effect_key, "amountMinor": done.amount_minor}))
    }

    pub fn release(&self, id: &str, effect_key: &str) -> Result<Value> {
        release_payment(self, id, effect_key).map_err(approval_error)?;
        Ok(json!({"mandate": id, "effectKey": effect_key, "released": true}))
    }
}
