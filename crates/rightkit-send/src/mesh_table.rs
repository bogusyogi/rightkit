//! The transfer rows of the host's own link: the newest are kept, only an open row changes, a
//! session that stops moving expires, and cancelled batches and seen ids are remembered. The host
//! words the end reasons, publishes changes and records finished rows.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::inbound::{Sessions, expire};
use crate::mesh_host::HostBase;
use crate::proto::random_hex;
use crate::{lock, now_ms};

/// What the table needs from its host.
pub trait TableHost: HostBase {
    /// A row changed (the row), or the list did (`null`).
    fn changed(&self, value: Value);
    /// A row ended.
    fn record(&self, transfer: &crate::Transfer);
    /// Why a session expired: it had started and stalled, or no file ever came.
    fn expired(&self, started: bool) -> String;
}

#[derive(Clone, Copy, Debug)]
pub struct TableRules {
    /// Rows kept; open rows are never dropped.
    pub kept: usize,
    /// Cancelled batch ids and seen ids kept, each.
    pub remembered: usize,
    pub start_wait: Duration,
    pub stall_wait: Duration,
}

/// A row of the host's own link; its error is in the host's words.
pub type Transfer = crate::Transfer<String>;

impl Transfer {
    /// A new active row with a random id.
    pub fn new(
        direction: &str,
        peer_name: &str,
        peer_id: &str,
        files: usize,
        bytes: u64,
        clipboard: bool,
    ) -> Transfer {
        Transfer {
            id: random_hex(8),
            direction: direction.into(),
            peer: peer_name.to_string(),
            peer_fingerprint: peer_id.to_string(),
            state: "active".into(),
            total_bytes: bytes,
            done_bytes: 0,
            files_total: files,
            files_done: 0,
            current: None,
            accepted: false,
            saved_to: None,
            saved_files: Vec::new(),
            error: None,
            message: None,
            clipboard,
            started: now_ms(),
            finished: None,
        }
    }

    /// The row as the surfaces get it: only the local network says whether a send was accepted.
    fn published(&self) -> Value {
        let mut value = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Some(object) = value.as_object_mut() {
            object.remove("accepted");
        }
        value
    }

    /// The row for the host's log, which takes no error words.
    fn for_log(self) -> crate::Transfer {
        crate::Transfer {
            error: None,
            id: self.id,
            direction: self.direction,
            peer: self.peer,
            peer_fingerprint: self.peer_fingerprint,
            state: self.state,
            total_bytes: self.total_bytes,
            done_bytes: self.done_bytes,
            files_total: self.files_total,
            files_done: self.files_done,
            current: self.current,
            accepted: self.accepted,
            saved_to: self.saved_to,
            saved_files: self.saved_files,
            message: self.message,
            clipboard: self.clipboard,
            started: self.started,
            finished: self.finished,
        }
    }
}

/// The log fields of a transfer that starts.
pub(crate) fn start_fields<E>(t: &crate::Transfer<E>) -> Value {
    json!({
        "transfer": t.id,
        "direction": t.direction,
        "peer": t.peer_fingerprint,
        "files": t.files_total,
        "bytes": t.total_bytes,
    })
}

/// The log fields of a transfer that ended with `code`.
pub(crate) fn end_fields<E>(t: &crate::Transfer<E>, code: &str) -> Value {
    json!({
        "transfer": t.id,
        "direction": t.direction,
        "peer": t.peer_fingerprint,
        "state": t.state,
        "files": t.files_total,
        "files_done": t.files_done,
        "bytes": t.total_bytes,
        "bytes_done": t.done_bytes,
        "ms": t.finished.unwrap_or_else(now_ms).saturating_sub(t.started),
        "error_code": if t.state == "done" { "none" } else { code },
    })
}

/// The newest ids noted, at most `limit`.
pub(crate) struct SeenIds {
    limit: usize,
    ids: Mutex<VecDeque<String>>,
}

impl SeenIds {
    pub(crate) const fn new(limit: usize) -> Self {
        SeenIds {
            limit,
            ids: Mutex::new(VecDeque::new()),
        }
    }

    /// Notes an id; false when it was already there.
    pub(crate) fn note(&self, id: &str) -> bool {
        let mut ids = lock(&self.ids);
        if ids.iter().any(|known| known == id) {
            return false;
        }
        ids.push_back(id.to_string());
        while ids.len() > self.limit {
            ids.pop_front();
        }
        true
    }

    fn contains(&self, id: &str) -> bool {
        lock(&self.ids).iter().any(|known| known == id)
    }
}

pub struct TransferTable<H, M> {
    host: H,
    rules: TableRules,
    rows: Mutex<Vec<Transfer>>,
    cancels: Mutex<Option<HashMap<String, Arc<AtomicBool>>>>,
    seen: SeenIds,
    cancelled: Mutex<VecDeque<String>>,
    sessions: Mutex<Option<Sessions<M>>>,
}

impl<H: TableHost, M> TransferTable<H, M> {
    pub const fn new(host: H, rules: TableRules) -> Self {
        Self {
            host,
            rules,
            rows: Mutex::new(Vec::new()),
            cancels: Mutex::new(None),
            seen: SeenIds::new(rules.remembered),
            cancelled: Mutex::new(VecDeque::new()),
            sessions: Mutex::new(None),
        }
    }

    /// Runs `f` over the sessions after expiring the ones that stopped moving.
    pub fn sessions<R>(&self, f: impl FnOnce(&mut Sessions<M>) -> R) -> R {
        let (result, expired) = {
            let mut guard = lock(&self.sessions);
            let map = guard.get_or_insert_with(HashMap::new);
            let expired = expire(map, self.rules.start_wait, self.rules.stall_wait);
            (f(map), expired)
        };
        for (batch, transfer, started) in expired {
            self.mark_cancelled([batch]);
            self.end(&transfer, "failed", Some(self.host.expired(started)));
        }
        result
    }

    pub fn add(&self, transfer: Transfer) {
        self.host
            .log(false, "share.transfer.start", start_fields(&transfer));
        let mut list = lock(&self.rows);
        list.push(transfer);
        while list.len() > self.rules.kept {
            match list.iter().position(|t| !t.is_open()) {
                Some(i) => {
                    list.remove(i);
                }
                None => break,
            }
        }
        drop(list);
        self.host.changed(Value::Null);
    }

    pub fn update(&self, id: &str, change: impl FnOnce(&mut Transfer)) {
        let snapshot = {
            let mut list = lock(&self.rows);
            list.iter_mut()
                .find(|t| t.id == id && t.is_open())
                .map(|t| {
                    change(t);
                    t.clone()
                })
        };
        if let Some(t) = snapshot {
            self.host.changed(t.published());
        }
    }

    pub fn end(&self, id: &str, state: &str, error: Option<String>) {
        let code = match state {
            "done" => "none",
            "cancelled" => "cancelled",
            "declined" => "declined",
            _ => "failed",
        };
        self.end_coded(id, state, error, code);
    }

    pub fn end_coded(&self, id: &str, state: &str, error: Option<String>, code: &str) {
        let (snapshot, was_open) = {
            let mut list = lock(&self.rows);
            match list.iter_mut().find(|t| t.id == id) {
                Some(t) => {
                    let was_open = t.is_open();
                    if was_open {
                        t.state = state.to_string();
                        t.accepted = state == "done";
                        t.error = error;
                        t.finished = Some(now_ms());
                    }
                    (Some(t.clone()), was_open)
                }
                None => (None, false),
            }
        };
        if let Some(t) = snapshot {
            if was_open {
                self.host.log(
                    t.state != "done",
                    "share.transfer.end",
                    end_fields(&t, code),
                );
            }
            self.host.record(&t.clone().for_log());
            self.host.changed(t.published());
        }
    }

    /// Whether any row, open or ended, has this id.
    pub fn knows(&self, id: &str) -> bool {
        lock(&self.rows).iter().any(|t| t.id == id)
    }

    pub fn is_open(&self, id: &str) -> bool {
        lock(&self.rows).iter().any(|t| t.id == id && t.is_open())
    }

    /// Reads the rows under their lock.
    pub fn with_rows<R>(&self, f: impl FnOnce(&[Transfer]) -> R) -> R {
        f(&lock(&self.rows))
    }

    /// The rows as published, a failed send marked `retryable` when `kept` still has its record.
    pub fn state_rows(&self, kept: impl Fn(&str) -> bool) -> Vec<Value> {
        lock(&self.rows)
            .iter()
            .map(|t| {
                let mut v = t.published();
                v["retryable"] = json!(t.direction == "send" && t.state == "failed" && kept(&t.id));
                v
            })
            .collect()
    }

    pub fn set_cancel_flag(&self, id: &str, flag: Arc<AtomicBool>) {
        lock(&self.cancels)
            .get_or_insert_with(HashMap::new)
            .insert(id.to_string(), flag);
    }

    pub fn drop_cancel_flag(&self, id: &str) {
        lock(&self.cancels)
            .get_or_insert_with(HashMap::new)
            .remove(id);
    }

    fn mark_cancelled(&self, batches: impl IntoIterator<Item = String>) {
        let mut cancelled = lock(&self.cancelled);
        for batch in batches {
            cancelled.push_back(batch);
        }
        while cancelled.len() > self.rules.remembered {
            cancelled.pop_front();
        }
    }

    pub fn is_cancelled(&self, batch: &str) -> bool {
        lock(&self.cancelled).iter().any(|b| b == batch)
    }

    /// Cancels a running send through its flag, or ends an open receive with `note`.
    pub fn cancel(&self, id: &str, note: impl FnOnce() -> Option<String>) -> bool {
        let flag = lock(&self.cancels)
            .as_ref()
            .and_then(|m| m.get(id).cloned());
        if let Some(flag) = flag {
            flag.store(true, Ordering::Relaxed);
            return true;
        }
        let owned = self.is_open(id);
        if owned {
            let batches: Vec<String> = self.sessions(|s| {
                s.iter()
                    .filter(|(_, v)| v.transfer_id == id)
                    .map(|(k, _)| k.clone())
                    .collect()
            });
            self.mark_cancelled(batches);
            self.sessions(|s| s.retain(|_, v| v.transfer_id != id));
            self.end(id, "cancelled", note());
        }
        owned
    }

    /// Ends everything of a removed peer with `reason`. `unbind` runs between flagging its sends
    /// and ending them.
    pub fn remove_peer(&self, device_id: &str, reason: &str, unbind: impl FnOnce()) {
        let gone: Vec<(String, String)> = self.sessions(|s| {
            let batches: Vec<String> = s
                .iter()
                .filter(|(_, v)| v.peer == device_id)
                .map(|(k, _)| k.clone())
                .collect();
            batches
                .into_iter()
                .filter_map(|k| s.remove(&k).map(|v| (k, v.transfer_id)))
                .collect()
        });
        self.mark_cancelled(gone.iter().map(|(batch, _)| batch.clone()));
        for (_, transfer) in gone {
            self.end(&transfer, "cancelled", Some(reason.to_string()));
        }
        let sends: Vec<String> = lock(&self.rows)
            .iter()
            .filter(|t| t.direction == "send" && t.peer_fingerprint == device_id && t.is_open())
            .map(|t| t.id.clone())
            .collect();
        if let Some(flags) = lock(&self.cancels).as_ref() {
            for id in &sends {
                if let Some(flag) = flags.get(id) {
                    flag.store(true, Ordering::Relaxed);
                }
            }
        }
        unbind();
        for id in sends {
            self.end(&id, "cancelled", Some(reason.to_string()));
        }
    }

    /// Drops an ended row.
    pub fn dismiss(&self, id: &str) -> bool {
        let mut list = lock(&self.rows);
        let before = list.len();
        list.retain(|t| t.id != id || t.is_open());
        let found = list.iter().all(|t| t.id != id) && before != list.len();
        drop(list);
        if found {
            self.host.changed(Value::Null);
        }
        found
    }

    /// Notes an id; false when it was already there.
    pub fn remember(&self, id: &str) -> bool {
        self.seen.note(id)
    }

    pub fn has_seen(&self, id: &str) -> bool {
        self.seen.contains(id)
    }

    pub fn rows_held(&self) -> usize {
        lock(&self.rows).len()
    }

    pub fn cancel_flags_held(&self) -> usize {
        lock(&self.cancels).as_ref().map_or(0, HashMap::len)
    }

    pub fn sessions_held(&self) -> usize {
        lock(&self.sessions).as_ref().map_or(0, HashMap::len)
    }
}
