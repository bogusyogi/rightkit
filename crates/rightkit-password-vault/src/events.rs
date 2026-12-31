//! What the owner did with the vault, without its content. An event is a kind, a time, whether it worked and an optional
//! count. The log is kept in the vault's local records; this crate does not stop a synced copy of the vault file from
//! carrying them. Events that happen while the vault is locked wait in a `Pending` queue until a flush can write them.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::{Error, Result, Vault};

/// The key in a vault's local records under which the log is kept.
const LOCAL_LOG: &str = "events";
const LOG_VERSION: u32 = 1;
/// Most events the log keeps. The oldest go first.
pub const MAX_EVENTS: usize = 1000;
/// Most events that wait while the vault is locked. The oldest go first and are counted.
pub const MAX_PENDING: usize = 100;
/// How long an event is kept, in seconds.
pub const RETENTION_SECS: u64 = 365 * 24 * 60 * 60;

/// What the owner did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Unlocked,
    UnlockFailed,
    Locked,
    LockFailed,
    DeviceAdded,
    DeviceRemoved,
    RecoveryStarted,
    RecoveryDone,
    PasswordChanged,
    RootRotated,
    SignedIn,
    Exported,
    Imported,
    CollectionRemoved,
    CollectionRestored,
    TrashPurged,
}

/// One thing the owner did. It holds no name and no content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub kind: EventKind,
    /// When it happened, in Unix seconds.
    pub at: u64,
    /// Whether it worked.
    pub ok: bool,
    /// How many items or devices it touched, where that means something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

/// The log as stored in the vault's local records.
#[derive(Serialize, Deserialize)]
struct Log {
    version: u32,
    events: Vec<Event>,
}

/// Events seen while the vault is locked, waiting for [`Pending::flush`]. Safe to share between threads.
#[derive(Debug, Default)]
pub struct Pending {
    state: Mutex<PendingState>,
}

#[derive(Debug, Default)]
struct PendingState {
    events: VecDeque<Event>,
    dropped: u64,
}

impl Pending {
    /// An empty queue.
    pub fn new() -> Pending {
        Pending::default()
    }

    /// Queues an event for the next flush. At most [`MAX_PENDING`] wait: the oldest is dropped and counted.
    pub fn record(&self, event: Event) {
        let mut state = self.guard();
        state.events.push_back(event);
        trim(&mut state);
    }

    /// How many queued events were dropped because the queue was full.
    pub fn dropped(&self) -> u64 {
        self.guard().dropped
    }

    /// Writes the queued events into the vault's log, oldest first, and returns how many were written. Pruned as
    /// [`record`] prunes, relative to `now`. Needs an unlocked vault. On failure the events stay queued.
    pub fn flush(&self, vault: &mut Vault, now: u64) -> Result<usize> {
        if !vault.is_unlocked() {
            return Err(Error::Locked);
        }
        let drained: Vec<Event> = self.guard().events.drain(..).collect();
        if drained.is_empty() {
            return Ok(0);
        }
        let written = drained.len();
        let stored = read_log(vault).and_then(|mut events| {
            events.extend(drained.iter().copied());
            write_log(vault, retain(events, now))
        });
        match stored {
            Ok(()) => Ok(written),
            Err(e) => {
                self.requeue(drained);
                Err(e)
            }
        }
    }

    /// Puts events back at the front of the queue, ahead of anything recorded since they were drained.
    fn requeue(&self, events: Vec<Event>) {
        let mut state = self.guard();
        for event in events.into_iter().rev() {
            state.events.push_front(event);
        }
        trim(&mut state);
    }

    fn guard(&self) -> MutexGuard<'_, PendingState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Drops the oldest queued events while the queue is over its limit, counting each one.
fn trim(state: &mut PendingState) {
    while state.events.len() > MAX_PENDING {
        state.events.pop_front();
        state.dropped = state.dropped.saturating_add(1);
    }
}

/// Appends an event to the vault's log and prunes the log: events more than 365 days before `now` are removed, and
/// so is everything beyond the newest 1000. An event dated after `now` is kept. Needs an unlocked vault.
pub fn record(vault: &mut Vault, event: Event, now: u64) -> Result<()> {
    let mut events = read_log(vault)?;
    events.push(event);
    write_log(vault, retain(events, now))
}

/// The events within 365 days of `now`, newest first. Needs an unlocked vault.
pub fn list(vault: &Vault, now: u64) -> Result<Vec<Event>> {
    let mut events: Vec<Event> = read_log(vault)?
        .into_iter()
        .filter(|e| e.at.saturating_add(RETENTION_SECS) >= now)
        .collect();
    events.reverse();
    Ok(events)
}

fn retain(mut events: Vec<Event>, now: u64) -> Vec<Event> {
    let oldest_kept = now.saturating_sub(RETENTION_SECS);
    events.retain(|e| e.at >= oldest_kept);
    if events.len() > MAX_EVENTS {
        let start = events.len() - MAX_EVENTS;
        events = events.split_off(start);
    }
    events
}

fn read_log(vault: &Vault) -> Result<Vec<Event>> {
    let Some(bytes) = vault.local_record(LOCAL_LOG)? else {
        return Ok(Vec::new());
    };
    let log: Log =
        serde_json::from_slice(bytes.as_slice()).map_err(|_| Error::Format("event log"))?;
    if log.version != LOG_VERSION {
        return Err(Error::Format("event log version"));
    }
    Ok(log.events)
}

fn write_log(vault: &mut Vault, events: Vec<Event>) -> Result<()> {
    let log = Log {
        version: LOG_VERSION,
        events,
    };
    let bytes = serde_json::to_vec(&log).map_err(|_| Error::Format("event log"))?;
    vault.set_local_record(LOCAL_LOG, Some(bytes.as_slice()))
}

#[cfg(test)]
#[path = "../tests/private/events.rs"]
mod tests;
