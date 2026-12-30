//! The circle inside a Cloudflare Durable Object.
//!
//! The list is read from the D1 database of the owner's sync Worker (`rightkit-vault-sync-worker`),
//! bound read-only here as `CIRCLE_DB`: same Cloudflare account, no credential. The chain is verified
//! here, so that database is where the list is found and not what is trusted. The highest entry seen
//! and the statements are kept in the Durable Object's own storage.
//!
//! | Name | Meaning |
//! | --- | --- |
//! | `CIRCLE_ROOT` | The first device of the account. Unset or empty: no circle |
//! | `CIRCLE_ACCOUNT` | The account id |
//! | `CIRCLE_APP` | The sync app id the roster is stored under |
//! | `CIRCLE_DB` | D1 binding to the sync Worker's database |
//! | `CIRCLE_MAX_AGE_SECONDS` | How old a read list may be, 900 unless set |

use std::cell::{Cell, RefCell};

use rightkit_vault_sync::{DeviceId, RosterEntry};
use serde::Deserialize;
use worker::wasm_bindgen::JsValue;
use worker::{console_log, Env, Result, SqlStorage, SqlStorageValue};

use crate::{Circle, EndpointStatement, Error, Pin};

/// A list read longer ago than this is read again before it answers.
const REFRESH_MS: i64 = 20_000;
/// The least time between two reads, however many devices ask about ones the list does not hold.
const MIN_REFRESH_MS: i64 = 5_000;
const DEFAULT_MAX_AGE_SECONDS: i64 = 900;
/// Entries a list may hold.
const MAX_ENTRIES: usize = 4096;
pub const MAX_STATEMENT_BYTES: usize = 1024;

/// What the deployment says about the circle.
#[derive(Clone, Debug)]
pub struct Setup {
    account: String,
    root: DeviceId,
    app: String,
    max_age_ms: i64,
}

impl Setup {
    /// `Ok(None)` when no circle is set. A circle that is set and incomplete is an error, never a
    /// silent return to another way of admitting devices.
    pub fn from_env(env: &Env) -> std::result::Result<Option<Setup>, &'static str> {
        let var = |name| env.var(name).map(|v| v.to_string()).unwrap_or_default();
        let root = var("CIRCLE_ROOT");
        if root.is_empty() {
            return Ok(None);
        }
        let root = DeviceId::parse(&root).map_err(|_| "CIRCLE_ROOT is not a device id")?;
        let (account, app) = (var("CIRCLE_ACCOUNT"), var("CIRCLE_APP"));
        if account.is_empty() || app.is_empty() {
            return Err("CIRCLE_ACCOUNT and CIRCLE_APP are needed with CIRCLE_ROOT");
        }
        if env.d1("CIRCLE_DB").is_err() {
            return Err("the CIRCLE_DB D1 binding is needed with CIRCLE_ROOT");
        }
        let age = match var("CIRCLE_MAX_AGE_SECONDS").trim() {
            "" => DEFAULT_MAX_AGE_SECONDS,
            text => text
                .parse::<i64>()
                .ok()
                .filter(|seconds| (1..=86_400).contains(seconds))
                .ok_or("CIRCLE_MAX_AGE_SECONDS is not between 1 and 86400")?,
        };
        Ok(Some(Setup {
            account,
            root,
            app,
            max_age_ms: age * 1000,
        }))
    }
}

#[derive(Deserialize)]
struct Row {
    entry: String,
}

#[derive(Deserialize)]
struct PinRow {
    seq: i64,
    hash: String,
}

#[derive(Deserialize)]
struct Kept {
    statement: String,
}

/// One owner's circle in one Durable Object.
pub struct Host {
    setup: Setup,
    env: Env,
    circle: RefCell<Circle>,
    read: Cell<i64>,
}

impl Host {
    pub fn new(setup: Setup, env: Env, sql: &SqlStorage) -> Result<Host> {
        sql.exec("CREATE TABLE IF NOT EXISTS circle_pin (root TEXT PRIMARY KEY, seq INTEGER NOT NULL, hash TEXT NOT NULL)", None)?;
        sql.exec("CREATE TABLE IF NOT EXISTS circle_endpoint (root TEXT NOT NULL, device TEXT NOT NULL, statement TEXT NOT NULL, PRIMARY KEY (root, device))", None)?;
        let pins: Vec<PinRow> = sql
            .exec(
                "SELECT seq, hash FROM circle_pin WHERE root = ?",
                Some(vec![setup.root.as_str().into()]),
            )?
            .to_array()?;
        let pin = pins.first().and_then(|row| {
            let mut hash = [0; 32];
            hex::decode_to_slice(&row.hash, &mut hash).ok()?;
            Some(Pin {
                seq: u64::try_from(row.seq).ok()?,
                hash,
            })
        });
        let circle = Circle::new(&setup.account, setup.root.clone(), setup.max_age_ms, pin);
        Ok(Host {
            setup,
            env,
            circle: RefCell::new(circle),
            read: Cell::new(0),
        })
    }

    async fn entries(&self) -> Result<Vec<RosterEntry>> {
        let rows = self
            .env
            .d1("CIRCLE_DB")?
            .prepare("SELECT entry FROM v2_roster WHERE app = ?1 AND account_id = ?2 ORDER BY seq LIMIT ?3")
            .bind(&[
                JsValue::from(self.setup.app.as_str()),
                JsValue::from(self.setup.account.as_str()),
                JsValue::from((MAX_ENTRIES + 1) as u32),
            ])?
            .all()
            .await?
            .results::<Row>()?;
        if rows.len() > MAX_ENTRIES {
            return Err(worker::Error::RustError("the list is too long".into()));
        }
        rows.iter()
            .map(|row| serde_json::from_str(&row.entry).map_err(Into::into))
            .collect()
    }

    /// Reads the list again when the last read is at least `older_than` ms old. A read that fails, or a
    /// list that does not verify, leaves the list held before, which ages out.
    async fn refresh(&self, sql: &SqlStorage, now: i64, older_than: i64) -> Result<()> {
        if now - self.read.get() < older_than {
            return Ok(());
        }
        self.read.set(now);
        let entries = match self.entries().await {
            Ok(entries) => entries,
            Err(error) => {
                console_log!("circle: the list could not be read: {error}");
                return Ok(());
            }
        };
        let taken = self.circle.borrow_mut().update(&entries, now);
        match taken {
            Ok(pin) => {
                sql.exec(
                    "INSERT OR REPLACE INTO circle_pin (root, seq, hash) VALUES (?, ?, ?)",
                    Some(vec![
                        self.setup.root.as_str().into(),
                        (pin.seq as i64).into(),
                        hex::encode(pin.hash).into(),
                    ]),
                )?;
                self.restore(sql)?;
            }
            Err(error) => console_log!("circle: {error}"),
        }
        Ok(())
    }

    /// Takes back the statements kept, each checked again against the list now held.
    fn restore(&self, sql: &SqlStorage) -> Result<()> {
        let kept: Vec<Kept> = sql
            .exec(
                "SELECT statement FROM circle_endpoint WHERE root = ?",
                Some(vec![self.setup.root.as_str().into()]),
            )?
            .to_array()?;
        let mut circle = self.circle.borrow_mut();
        for row in kept {
            if let Ok(statement) = serde_json::from_str::<EndpointStatement>(&row.statement) {
                // A removed device's statement is refused here, and that is the point.
                let _ = circle.bind(&statement);
            }
        }
        Ok(())
    }

    /// Is this endpoint an active device of the owner?
    pub async fn admits(&self, sql: &SqlStorage, endpoint: &str, now: i64) -> Result<bool> {
        let mut id = [0; 32];
        if hex::decode_to_slice(endpoint, &mut id).is_err() {
            return Ok(false);
        }
        self.refresh(sql, now, REFRESH_MS).await?;
        if self.circle.borrow().admit(&id, now).is_some() {
            return Ok(true);
        }
        self.refresh(sql, now, MIN_REFRESH_MS).await?;
        Ok(self.circle.borrow().admit(&id, now).is_some())
    }

    /// Takes a device's statement. `Err` says why it was refused.
    pub async fn bind(
        &self,
        sql: &SqlStorage,
        statement: &EndpointStatement,
        now: i64,
    ) -> Result<std::result::Result<(), Error>> {
        self.refresh(sql, now, REFRESH_MS).await?;
        let mut taken = self.circle.borrow_mut().bind(statement);
        if matches!(taken, Err(Error::NoList | Error::NotADevice)) {
            self.refresh(sql, now, MIN_REFRESH_MS).await?;
            taken = self.circle.borrow_mut().bind(statement);
        }
        if taken.is_ok() {
            sql.exec(
                "INSERT OR REPLACE INTO circle_endpoint (root, device, statement) VALUES (?, ?, ?)",
                Some(vec![
                    self.setup.root.as_str().into(),
                    statement.device.as_str().into(),
                    SqlStorageValue::from(serde_json::to_string(statement)?.as_str()),
                ]),
            )?;
        }
        Ok(taken)
    }
}
