//! Bounded, inspectable mid-run steering queue.
//!
//! This module deliberately owns only queue semantics.  The daemon remains
//! responsible for authorization, transcript persistence, & delivery through
//! its existing engine channels.
//!
//! FM-124: edit, reorder & send-now controls on queued messages. The daemon
//! route (`steer_session` in `src/api_sessions/messages.rs`)
//! dispatches `action` in {enqueue, list, edit, reorder, remove, sendNow} to
//! `edit`/`reorder`/`pending`+`mark_dispatched` below; every mutator here
//! rejects an already-dispatched item so a promoted (send-now'd) message can
//! no longer be edited, reordered, or removed out from under the in-flight
//! turn.

use rightkit_agent_engine_protocol::now_iso;
use rightkit_agent_server_log::SharedStorage;
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

const MAX_PENDING: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct QueuedSteer {
    pub id: String,
    pub text: String,
    pub dispatched: bool,
    /// The session's last stored event when this was queued: a delivery of it comes later.
    #[serde(skip)]
    pub after_seq: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueError {
    Full,
    NotFound,
    AlreadyDispatched,
    InvalidPosition,
}

#[derive(Debug, Default)]
pub struct SteeringQueue {
    next_id: u64,
    items: VecDeque<QueuedSteer>,
}

impl SteeringQueue {
    pub fn enqueue(&mut self, text: String) -> Result<QueuedSteer, QueueError> {
        if self.items.len() >= MAX_PENDING {
            return Err(QueueError::Full);
        }
        let item = QueuedSteer {
            id: format!("steer-{}", self.next_id),
            text,
            dispatched: false,
            after_seq: 0,
        };
        self.next_id = self.next_id.wrapping_add(1);
        self.items.push_back(item.clone());
        Ok(item)
    }

    pub fn set_after_seq(&mut self, id: &str, after_seq: i64) {
        if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
            item.after_seq = after_seq;
        }
    }

    pub fn list(&self) -> Vec<QueuedSteer> {
        self.items.iter().cloned().collect()
    }

    pub fn edit(&mut self, id: &str, text: String) -> Result<QueuedSteer, QueueError> {
        let item = self
            .items
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or(QueueError::NotFound)?;
        if item.dispatched {
            return Err(QueueError::AlreadyDispatched);
        }
        item.text = text;
        Ok(item.clone())
    }

    pub fn remove(&mut self, id: &str) -> Result<QueuedSteer, QueueError> {
        let index = self
            .items
            .iter()
            .position(|item| item.id == id)
            .ok_or(QueueError::NotFound)?;
        if self.items[index].dispatched {
            return Err(QueueError::AlreadyDispatched);
        }
        let item = self.items.remove(index).expect("position was found");
        Ok(item)
    }

    pub fn reorder(&mut self, id: &str, position: usize) -> Result<(), QueueError> {
        if position >= self.items.len() {
            return Err(QueueError::InvalidPosition);
        }
        let index = self
            .items
            .iter()
            .position(|item| item.id == id)
            .ok_or(QueueError::NotFound)?;
        let item = self.items.remove(index).expect("position was found");
        if item.dispatched {
            self.items.insert(index, item);
            return Err(QueueError::AlreadyDispatched);
        }
        self.items.insert(position, item);
        Ok(())
    }

    /// Read a queued item without changing its delivery state. The daemon
    /// uses this before a bounded channel send so a full/closed consumer does
    /// not consume an item that never reached the engine.
    pub fn pending(&self, id: &str) -> Result<QueuedSteer, QueueError> {
        let item = self
            .items
            .iter()
            .find(|item| item.id == id)
            .ok_or(QueueError::NotFound)?;
        if item.dispatched {
            return Err(QueueError::AlreadyDispatched);
        }
        Ok(item.clone())
    }

    pub fn mark_dispatched(&mut self, id: &str) -> Result<QueuedSteer, QueueError> {
        let item = self
            .items
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or(QueueError::NotFound)?;
        if item.dispatched {
            return Err(QueueError::AlreadyDispatched);
        }
        item.dispatched = true;
        Ok(item.clone())
    }
}

fn queues() -> &'static Mutex<HashMap<String, SteeringQueue>> {
    static QUEUES: OnceLock<Mutex<HashMap<String, SteeringQueue>>> = OnceLock::new();
    QUEUES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn with_session<T>(session_id: &str, f: impl FnOnce(&mut SteeringQueue) -> T) -> T {
    let mut all = queues()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f(all.entry(session_id.to_owned()).or_default())
}

/// Whether the session has queued input its engine has not received.
pub fn has_undelivered(session_id: &str) -> bool {
    queues()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(session_id)
        .is_some_and(|queue| queue.items.iter().any(|item| !item.dispatched))
}

/// Drop a deleted session's queue, so the process-wide map holds no entry for a session that is gone.
pub fn retire_session(session_id: &str) {
    queues()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(session_id);
}

/// The session's config key the queued messages are kept under, so they outlive the daemon.
const QUEUED_KEY: &str = "queuedMessages";

/// Write the session's queue beside the session: it is otherwise held only in this process, and
/// a message handed to a turn counted as sent although a killed daemon never gave it to a model.
pub async fn store_queue(storage: Option<SharedStorage>, id: &str) {
    let Some(storage) = storage else {
        return;
    };
    let items: Vec<serde_json::Value> = with_session(id, |queue| queue.list())
        .into_iter()
        .map(|item| serde_json::json!({"text": item.text, "afterSeq": item.after_seq}))
        .collect();
    let text = (!items.is_empty()).then(|| serde_json::Value::Array(items).to_string());
    let stored = storage.lock().await.update_session_config_string(
        id,
        QUEUED_KEY,
        text.as_deref(),
        &now_iso(),
    );
    if let Err(error) = stored {
        tracing::warn!(session_id = %id, %error, "the queued messages could not be stored");
    }
}

/// On a revived session: queue again every stored message no turn was given, in order.
pub async fn restore_queued_steering(
    storage: Option<SharedStorage>,
    live: &crate::live_session::LiveSession,
    stored: &str,
) {
    let Some(storage) = storage else {
        return;
    };
    let items: Vec<serde_json::Value> = serde_json::from_str(stored).unwrap_or_default();
    let from = items
        .iter()
        .filter_map(|item| item["afterSeq"].as_i64())
        .min()
        .unwrap_or(0);
    let delivered: Vec<(i64, String)> = {
        let store = storage.lock().await;
        store
            .all_events(&live.id)
            .unwrap_or_default()
            .into_iter()
            .filter(|event| event.seq > from && event.kind == "humanSteeringInjected")
            .filter_map(|event| {
                let payload: serde_json::Value = serde_json::from_str(&event.payload_json).ok()?;
                let text = payload["text"].as_str()?;
                // A long message is stored cut, with this mark.
                Some((
                    event.seq,
                    text.trim_end_matches("... [truncated]").to_string(),
                ))
            })
            .collect()
    };
    let mut used = std::collections::HashSet::new();
    for item in items {
        let (Some(text), after) = (
            item["text"].as_str(),
            item["afterSeq"].as_i64().unwrap_or(0),
        ) else {
            continue;
        };
        let given = delivered.iter().find(|(seq, sent)| {
            *seq > after && !sent.is_empty() && text.starts_with(sent) && !used.contains(seq)
        });
        if let Some((seq, _)) = given {
            used.insert(*seq);
            continue;
        }
        // A queued stop belonged to the turn that died with the daemon.
        if ["/cancel", "/stop", "/interrupt"]
            .iter()
            .any(|command| text.starts_with(command))
        {
            continue;
        }
        let queued = with_session(&live.id, |queue| {
            let item = queue.enqueue(text.to_string())?;
            queue.set_after_seq(&item.id, after);
            Ok::<_, QueueError>(item)
        });
        let (Ok(queued), Some(tx)) = (queued, &live.steer_tx) else {
            continue;
        };
        if tx.try_send(queued.text).is_ok() {
            let _ = with_session(&live.id, |queue| queue.mark_dispatched(&queued.id));
        }
    }
    store_queue(Some(storage), &live.id).await;
}

/// Release a deleted session's steering queue (called when the session is deleted).
pub fn retire_steering_queue(session_id: &str) {
    retire_session(session_id);
}

pub fn has_undelivered_steering(session_id: &str) -> bool {
    has_undelivered(session_id)
}

/// Drop the queue of a session that ended, unless it still holds input for when it is resumed.
pub fn retire_delivered_steering_queue(session_id: &str) {
    if !has_undelivered(session_id) {
        retire_session(session_id);
    }
}
