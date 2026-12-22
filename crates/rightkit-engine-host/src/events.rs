//! The engine's event fan-out: every event a service publishes goes to its live subscribers and
//! to a bounded [`EventLog`] that a `*.events.poll` command reads.
//!
//! Engine events do not belong to one request (a refresh can outlive the call that started it, and
//! an event frame must precede its own request's response), so no request-scoped event is
//! forwarded; the broadcaster is the one place they all land. The names of the commands that poll
//! it and the sink type the services publish through stay with the engine.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};

use rightkit_daemon::contract::{CallContext, Emit};
use rightkit_daemon::event_log::{EventLog, PollResult};
use rightkit_daemon::stop::StopToken;
use serde_json::{json, Value};
use std::time::Duration;

/// How often [`EventBroadcaster::stream`] looks at its call's flags while no event arrives.
const STREAM_CHECK: Duration = Duration::from_millis(100);

/// Events a subscriber may have waiting; beyond that its newest events are dropped, never the
/// engine's threads held up.
pub const SUBSCRIBER_QUEUE: usize = 1024;

/// One published event: its topic (the page event name) and its JSON payload.
#[derive(Clone, Debug)]
pub struct TopicEvent {
    pub topic: String,
    pub payload: Value,
}

/// The function a service calls to publish: topic and payload.
pub type PublishSink = Arc<dyn Fn(&str, Value) + Send + Sync>;

/// Fans events out to its subscribers and records each in a bounded poll log.
#[derive(Clone, Default)]
pub struct EventBroadcaster {
    subscribers: Arc<Mutex<Vec<SyncSender<TopicEvent>>>>,
    log: Arc<EventLog>,
    closed: Arc<AtomicBool>,
}

impl EventBroadcaster {
    pub fn new() -> EventBroadcaster {
        EventBroadcaster::default()
    }

    /// A new subscription: every event published from now on.
    pub fn subscribe(&self) -> Receiver<TopicEvent> {
        let (sender, receiver) = sync_channel(SUBSCRIBER_QUEUE);
        self.subscribers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(sender);
        receiver
    }

    /// Ends every waiting poll and stream at once (the engine is shutting down).
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.log.close();
    }

    /// Reads the poll log: events after `after` on `topics` (empty: every topic), waiting up to
    /// `wait` for one.
    pub fn poll(&self, after: u64, topics: &[String], wait: Duration) -> PollResult {
        self.log.poll(after, topics, wait)
    }

    /// The body of an `events.subscribe` method on a `rightkit-daemon` host: sends the log as
    /// `event` frames until the caller hangs up, a handoff is requested, `stop` is triggered or
    /// [`close`](Self::close) is called.
    ///
    /// Each event is one frame, `{"next", "topic", "payload"}`, where `next` is the cursor to
    /// resume from: a reader that reconnects passes the last one it saw as `after` and receives
    /// what it missed. With no `after` the stream starts at the present and the first frame is
    /// `{"next"}`. A frame `{"dropped": true, "next"}` says the cursor is older than the log still
    /// holds (or is from an earlier process), so events may be lost: re-read state. `topics`
    /// filters as in [`poll`](Self::poll); when events on other topics pass, a bare `{"next"}`
    /// frame moves the reader's cursor on. What was published before [`close`](Self::close) is
    /// still sent.
    pub fn stream(
        &self,
        cx: &CallContext,
        emit: &Emit,
        stop: &StopToken,
        after: Option<u64>,
        topics: &[String],
    ) {
        let mut cursor = match after {
            Some(cursor) => cursor,
            None => {
                // No sequence number is 0, so this only reads where the log now ends.
                let next = self.log.poll(0, &[], Duration::ZERO).next;
                emit(json!({ "next": next }));
                next
            }
        };
        // The newest event when `close` was seen: the stream ends once it is sent.
        let mut last = None;
        while !(cx.peer_closed() || cx.handoff_requested() || stop.is_stopped()) {
            if last.is_none() && self.closed.load(Ordering::SeqCst) {
                last = Some(self.log.poll(0, &[], Duration::ZERO).next);
            }
            let read = self.log.poll(cursor, topics, STREAM_CHECK);
            if read.dropped {
                emit(json!({ "dropped": true, "next": read.next }));
            } else if read.events.is_empty() && read.next != cursor {
                emit(json!({ "next": read.next }));
            }
            for event in &read.events {
                emit(json!({
                    "next": event.seq,
                    "topic": event.topic,
                    "payload": event.payload.as_ref(),
                }));
            }
            // Not past the last event sent, so the next empty read tells the reader about the rest.
            cursor = read.events.last().map_or(read.next, |event| event.seq);
            if last.is_some_and(|last| cursor >= last) {
                return;
            }
        }
    }

    /// Records `payload` as the event `topic` and hands it to every live subscriber.
    pub fn publish(&self, topic: &str, payload: Value) {
        self.log.push(topic, &payload);
        let mut subscribers = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        if subscribers.is_empty() {
            return;
        }
        let event = TopicEvent {
            topic: topic.to_string(),
            payload,
        };
        subscribers.retain(|sender| match sender.try_send(event.clone()) {
            Ok(()) | Err(TrySendError::Full(_)) => true,
            Err(TrySendError::Disconnected(_)) => false,
        });
    }

    /// The sink the services publish through; an engine wraps it in its own event handle.
    pub fn sink(&self) -> PublishSink {
        let broadcaster = self.clone();
        Arc::new(move |name: &str, payload: Value| broadcaster.publish(name, payload))
    }
}
