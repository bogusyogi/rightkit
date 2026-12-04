//! Session events (speech service protocol minor 5): who is subscribed, and the events the
//! engine publishes to them.
//!
//! Off unless a client subscribes. Nothing here runs on the audio or finalize path beyond one
//! atomic load while no one is subscribed; with subscribers, [`publish`] only pushes into a
//! bounded per-subscriber queue and never waits for a socket. A queue that fills drops its
//! oldest event and counts the drop; the per-subscriber `seq` is assigned before the drop, so a
//! subscriber sees the gap. The words in `Partial` and `Final` events are the user's own: they
//! are built only after [`active`] is true, are sent only to authenticated subscribers, and are
//! never logged.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use parking_lot::{Condvar, Mutex};
use rightkit_speech_client::{SessionEvent, SessionEventFrame, SessionSubscription};

/// Events a subscriber's queue holds before it drops the oldest.
pub const QUEUE_CAPACITY: usize = 64;

static REGISTRY: Mutex<Vec<Arc<Subscriber>>> = Mutex::new(Vec::new());
static SUBSCRIBERS: AtomicUsize = AtomicUsize::new(0);
static RENDERERS: AtomicUsize = AtomicUsize::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// True while any subscriber that draws the session itself (`renders` true) is registered. The
/// pill runs report-only while this holds. Process-wide and cheap: one atomic load.
pub fn notch_host_subscribed() -> bool {
    RENDERERS.load(Ordering::Acquire) > 0
}

/// Subscribers registered now, drawing or not.
pub fn subscriber_count() -> usize {
    SUBSCRIBERS.load(Ordering::Acquire)
}

/// True when at least one subscriber is registered. Check this before building an event.
pub fn active() -> bool {
    subscriber_count() > 0
}

/// Events dropped so far, over all subscribers, because a queue was full.
pub fn dropped_total() -> u64 {
    DROPPED.load(Ordering::Relaxed)
}

/// Publish one event for `utterance_id` to every subscriber. `build` runs only when a subscriber
/// is registered, so no transcript text is built, copied or kept otherwise.
pub fn publish_with(utterance_id: &str, build: impl FnOnce() -> SessionEvent) {
    if !active() {
        return;
    }
    publish(build(), utterance_id);
}

/// Publish `event` for `utterance_id` (empty for none) to every subscriber. Never blocks.
pub fn publish(event: SessionEvent, utterance_id: &str) {
    let subscribers: Vec<Arc<Subscriber>> = {
        let registry = REGISTRY.lock();
        if registry.is_empty() {
            return;
        }
        registry.clone()
    };
    let utterance = (!utterance_id.is_empty()).then(|| utterance_id.to_string());
    for subscriber in subscribers {
        subscriber.offer(&event, utterance.clone());
    }
}

/// A content-free trace of one command classification, only while someone is subscribed. This is
/// the tap handed to `command_classify::classify_tapped`: it sees the verdict, never the words or
/// the action, and it cannot change the result.
pub fn observe_classification(
    observation: rightkit_dictation_command_host::command_classify::ShadowObservation,
) {
    if !active() {
        return;
    }
    tracing::debug!(
        event = "session_classification",
        verdict = ?observation.verdict,
        streaming = observation.streaming,
    );
}

struct State {
    queue: VecDeque<SessionEventFrame>,
    closed: bool,
    next_seq: u64,
}

/// One subscription on one connection.
pub(crate) struct Subscriber {
    name: String,
    renders: bool,
    state: Mutex<State>,
    ready: Condvar,
    dropped: AtomicU64,
}

impl Subscriber {
    fn offer(&self, event: &SessionEvent, utterance_id: Option<String>) {
        let mut state = self.state.lock();
        if state.closed {
            return;
        }
        let seq = state.next_seq;
        state.next_seq += 1;
        if state.queue.len() >= QUEUE_CAPACITY {
            state.queue.pop_front();
            DROPPED.fetch_add(1, Ordering::Relaxed);
            let dropped = self.dropped.fetch_add(1, Ordering::Relaxed) + 1;
            if dropped.is_power_of_two() {
                tracing::warn!(
                    event = "session_event_dropped",
                    subscriber = %self.name,
                    dropped,
                    "session subscriber is not keeping up"
                );
            }
        }
        state.queue.push_back(SessionEventFrame {
            seq,
            utterance_id,
            event: event.clone(),
        });
        drop(state);
        self.ready.notify_one();
    }

    /// The next event, waiting for one. `None` once the subscription is closed.
    pub(crate) fn next(&self) -> Option<SessionEventFrame> {
        let mut state = self.state.lock();
        loop {
            if let Some(frame) = state.queue.pop_front() {
                return Some(frame);
            }
            if state.closed {
                return None;
            }
            self.ready.wait(&mut state);
        }
    }

    fn close(&self) {
        self.state.lock().closed = true;
        self.ready.notify_all();
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

fn refresh_counts(registry: &[Arc<Subscriber>]) {
    RENDERERS.store(
        registry.iter().filter(|s| s.renders).count(),
        Ordering::Release,
    );
    SUBSCRIBERS.store(registry.len(), Ordering::Release);
}

/// Register a subscriber. The caller owns draining it with [`Subscriber::next`] and must
/// [`unregister`] it when its connection closes.
pub(crate) fn register(subscription: &SessionSubscription) -> Arc<Subscriber> {
    let subscriber = Arc::new(Subscriber {
        name: subscription.subscriber.clone(),
        renders: subscription.renders,
        state: Mutex::new(State {
            queue: VecDeque::new(),
            closed: false,
            next_seq: 1,
        }),
        ready: Condvar::new(),
        dropped: AtomicU64::new(0),
    });
    let mut registry = REGISTRY.lock();
    registry.push(subscriber.clone());
    refresh_counts(&registry);
    tracing::info!(
        event = "session_subscribed",
        subscriber = %subscriber.name,
        renders = subscriber.renders,
        subscribers = registry.len(),
    );
    subscriber
}

/// Remove a subscriber and close its queue. Safe to call more than once.
pub(crate) fn unregister(subscriber: &Arc<Subscriber>) {
    let mut registry = REGISTRY.lock();
    let before = registry.len();
    registry.retain(|s| !Arc::ptr_eq(s, subscriber));
    refresh_counts(&registry);
    let removed = registry.len() != before;
    let remaining = registry.len();
    drop(registry);
    subscriber.close();
    if removed {
        tracing::info!(
            event = "session_unsubscribed",
            subscriber = %subscriber.name,
            subscribers = remaining,
        );
    }
}
