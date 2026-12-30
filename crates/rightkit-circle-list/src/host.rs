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
use std::collections::BTreeSet;
use std::future::{poll_fn, Future};
use std::task::{Poll, Waker};

use rightkit_vault_sync::{DeviceId, RosterEntry};
use serde::Deserialize;
use worker::wasm_bindgen::JsValue;
use worker::{console_log, Env, Result, SqlStorage, SqlStorageValue};

use crate::{Circle, Device, EndpointStatement, Error, Pin};

/// A list read longer ago than this is read again before it answers.
const REFRESH_MS: i64 = 20_000;
/// The least time between two reads, however many devices ask about ones the list does not hold.
const MIN_REFRESH_MS: i64 = 5_000;
const DEFAULT_MAX_AGE_SECONDS: i64 = 900;
/// The longest one read of the list may take: a read that never settles would hold back every check.
const READ_MS: u64 = 10_000;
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
    read_at: i64,
}

#[derive(Deserialize)]
struct Kept {
    statement: String,
}

#[derive(Deserialize)]
struct Out {
    endpoint: String,
}

/// What `work` answers, or `None` when `timer` ends first.
async fn within<T>(work: impl Future<Output = T>, timer: impl Future<Output = ()>) -> Option<T> {
    let mut work = std::pin::pin!(work);
    let mut timer = std::pin::pin!(timer);
    poll_fn(|context| {
        if let Poll::Ready(value) = work.as_mut().poll(context) {
            return Poll::Ready(Some(value));
        }
        timer.as_mut().poll(context).map(|()| None)
    })
    .await
}

struct Reading<'a>(&'a Host);

impl<'a> Reading<'a> {
    fn start(host: &'a Host) -> Reading<'a> {
        host.reading.set(true);
        Reading(host)
    }
}

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        self.0.reading.set(false);
        for waker in self.0.waiting.borrow_mut().drain(..) {
            waker.wake();
        }
    }
}

/// One owner's circle in one Durable Object.
pub struct Host {
    setup: Setup,
    env: Env,
    circle: RefCell<Circle>,
    read: Cell<i64>,
    /// When a list was last read and taken, kept with the pin: by this object or one before it.
    taken: Cell<i64>,
    /// A read is under way; whoever else needs the list waits for it.
    reading: Cell<bool>,
    waiting: RefCell<Vec<Waker>>,
    /// The removed devices' endpoints as last known, for when no list can be read.
    out: RefCell<BTreeSet<String>>,
}

impl Host {
    pub fn new(setup: Setup, env: Env, sql: &SqlStorage) -> Result<Host> {
        sql.exec("CREATE TABLE IF NOT EXISTS circle_pin (root TEXT PRIMARY KEY, seq INTEGER NOT NULL, hash TEXT NOT NULL, read_at INTEGER NOT NULL DEFAULT 0)", None)?;
        // A table made before the time was kept.
        if sql
            .exec("SELECT read_at FROM circle_pin LIMIT 0", None)
            .is_err()
        {
            sql.exec(
                "ALTER TABLE circle_pin ADD COLUMN read_at INTEGER NOT NULL DEFAULT 0",
                None,
            )?;
        }
        sql.exec("CREATE TABLE IF NOT EXISTS circle_endpoint (root TEXT NOT NULL, device TEXT NOT NULL, endpoint TEXT NOT NULL, statement TEXT NOT NULL, PRIMARY KEY (root, device, endpoint))", None)?;
        sql.exec("CREATE TABLE IF NOT EXISTS circle_removed (root TEXT NOT NULL, endpoint TEXT NOT NULL, PRIMARY KEY (root, endpoint))", None)?;
        let out: Vec<Out> = sql
            .exec(
                "SELECT endpoint FROM circle_removed WHERE root = ?",
                Some(vec![setup.root.as_str().into()]),
            )?
            .to_array()?;
        let pins: Vec<PinRow> = sql
            .exec(
                "SELECT seq, hash, read_at FROM circle_pin WHERE root = ?",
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
        let taken = pins.first().map_or(0, |row| row.read_at);
        let circle = Circle::new(&setup.account, setup.root.clone(), setup.max_age_ms, pin);
        Ok(Host {
            setup,
            env,
            circle: RefCell::new(circle),
            read: Cell::new(0),
            taken: Cell::new(taken),
            reading: Cell::new(false),
            waiting: RefCell::default(),
            out: RefCell::new(out.into_iter().map(|row| row.endpoint).collect()),
        })
    }

    /// The list as the sync Worker holds it, unchecked: for a reader that checks it itself.
    pub async fn entries(&self) -> Result<Vec<RosterEntry>> {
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
        if self.reading.get() {
            poll_fn(|context| {
                if !self.reading.get() {
                    return Poll::Ready(());
                }
                self.waiting.borrow_mut().push(context.waker().clone());
                Poll::Pending
            })
            .await;
            return Ok(());
        }
        if now - self.read.get() < older_than {
            return Ok(());
        }
        // Ended also when the request that reads is given up.
        let _reading = Reading::start(self);
        // Marked before it is done, so a list that cannot be read is not asked for again and again.
        self.read.set(now);
        let timer = worker::Delay::from(std::time::Duration::from_millis(READ_MS));
        let read = match within(self.entries(), timer).await {
            Some(read) => read,
            None => Err(worker::Error::RustError("no answer in time".into())),
        };
        let entries = match read {
            Ok(entries) => entries,
            Err(error) => {
                console_log!("circle: the list could not be read: {error}");
                return Ok(());
            }
        };
        let taken = self.circle.borrow_mut().update(&entries, now);
        match taken {
            Ok(pin) => {
                self.taken.set(now);
                sql.exec(
                    "INSERT OR REPLACE INTO circle_pin (root, seq, hash, read_at) VALUES (?, ?, ?, ?)",
                    Some(vec![
                        self.setup.root.as_str().into(),
                        (pin.seq as i64).into(),
                        hex::encode(pin.hash).into(),
                        now.into(),
                    ]),
                )?;
                self.restore(sql)?;
            }
            Err(error) => console_log!("circle: {error}"),
        }
        Ok(())
    }

    /// Has a list been read and taken since the object was made? Until then nothing is known: nobody new is
    /// admitted, and nobody already there is ended or revoked for it.
    pub fn has_list(&self) -> bool {
        self.circle.borrow().has_list()
    }

    /// No list has been read since the object woke, and one was taken no longer ago than a list may be old: what
    /// is already let in may stay a while. After that, and with no list ever taken, nothing does.
    pub fn unread_but_recent(&self, now: i64) -> bool {
        !self.has_list() && now <= self.taken.get().saturating_add(self.setup.max_age_ms)
    }

    /// [`Circle::device_of`] of the list held.
    pub fn device_of(&self, endpoint: &str) -> Option<DeviceId> {
        self.circle.borrow().device_of(endpoint)
    }

    /// [`Circle::is_removed_device`] of the list held.
    pub fn is_removed_device(&self, device: &str) -> bool {
        DeviceId::parse(device).is_ok_and(|device| self.circle.borrow().is_removed_device(&device))
    }

    /// Is `device` an active device of a list that can be vouched for?
    pub async fn has_device(&self, sql: &SqlStorage, device: &str, now: i64) -> Result<bool> {
        let devices = self.devices(sql, now, Some(device)).await?;
        Ok(devices.is_some_and(|devices| devices.iter().any(|d| d.id.as_str() == device)))
    }

    /// [`Circle::ever_sign_keys`] of the list held.
    pub fn ever_sign_keys(&self) -> Vec<[u8; 32]> {
        self.circle.borrow().ever_sign_keys()
    }

    /// Takes back the statements kept, each checked again against the list now held, the removed
    /// devices' with them.
    fn restore(&self, sql: &SqlStorage) -> Result<()> {
        let kept: Vec<Kept> = sql
            .exec(
                "SELECT statement FROM circle_endpoint WHERE root = ?",
                Some(vec![self.setup.root.as_str().into()]),
            )?
            .to_array()?;
        {
            let mut circle = self.circle.borrow_mut();
            for row in kept {
                if let Ok(statement) = serde_json::from_str::<EndpointStatement>(&row.statement) {
                    // One that no longer verifies is left out.
                    let _ = circle.restore(&statement);
                }
            }
        }
        self.keep_removed(sql)
    }

    fn keep_removed(&self, sql: &SqlStorage) -> Result<()> {
        let out = self.circle.borrow().removed_endpoints();
        if *self.out.borrow() == out {
            return Ok(());
        }
        let root = self.setup.root.as_str();
        sql.exec(
            "DELETE FROM circle_removed WHERE root = ?",
            Some(vec![root.into()]),
        )?;
        for endpoint in &out {
            sql.exec(
                "INSERT INTO circle_removed (root, endpoint) VALUES (?, ?)",
                Some(vec![root.into(), endpoint.as_str().into()]),
            )?;
        }
        *self.out.borrow_mut() = out;
        Ok(())
    }

    /// Did a removed device name this endpoint? A caller with its own access list refuses it. Ask
    /// [`Host::admits`] first, which reads the list.
    pub fn removed(&self, endpoint: &str) -> bool {
        let circle = self.circle.borrow();
        if circle.has_list() {
            circle.removed_endpoints().contains(endpoint)
        } else {
            self.out.borrow().contains(endpoint)
        }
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

    /// The owner's active devices, for a Worker that admits by something other than an iroh endpoint.
    /// `None` when the list cannot be vouched for. A `wanted` id that is not among them reads the list
    /// again, as [`Host::admits`] does for an endpoint.
    pub async fn devices(
        &self,
        sql: &SqlStorage,
        now: i64,
        wanted: Option<&str>,
    ) -> Result<Option<Vec<Device>>> {
        self.refresh(sql, now, REFRESH_MS).await?;
        let devices = self.circle.borrow().devices(now);
        let missing = match (&devices, wanted) {
            (None, _) => true,
            (Some(devices), Some(wanted)) => devices.iter().all(|d| d.id.as_str() != wanted),
            (Some(_), None) => false,
        };
        if !missing {
            return Ok(devices);
        }
        self.refresh(sql, now, MIN_REFRESH_MS).await?;
        Ok(self.circle.borrow().devices(now))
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
                "INSERT OR REPLACE INTO circle_endpoint (root, device, endpoint, statement) VALUES (?, ?, ?, ?)",
                Some(vec![
                    self.setup.root.as_str().into(),
                    statement.device.as_str().into(),
                    statement.endpoint.as_str().into(),
                    SqlStorageValue::from(serde_json::to_string(statement)?.as_str()),
                ]),
            )?;
            self.keep_removed(sql)?;
        }
        Ok(taken)
    }
}

#[cfg(test)]
mod tests {
    use std::future::{pending, ready, Future};
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use super::within;

    /// One poll settles everything here: nothing waits for anything real.
    fn poll<T>(work: impl Future<Output = T>) -> Poll<T> {
        pin!(work).poll(&mut Context::from_waker(Waker::noop()))
    }

    #[test]
    fn a_read_that_never_settles_is_given_up_when_the_timer_ends() {
        assert_eq!(poll(within(pending::<u8>(), ready(()))), Poll::Ready(None));
        assert_eq!(poll(within(ready(7), pending())), Poll::Ready(Some(7)));
        assert_eq!(poll(within(pending::<u8>(), pending())), Poll::Pending);
    }
}
