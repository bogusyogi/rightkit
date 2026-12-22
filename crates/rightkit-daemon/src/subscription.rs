//! Long-running event subscriptions: the hub a host publishes to, the handler loop that carries one
//! subscriber's events over a call, and the client that keeps such a call open.
//!
//! * [`EventHub`] fans typed events out to subscribers. All publishers go through one lock, so every
//!   subscriber sees the same order, and [`EventHub::publish`] never blocks on a slow one. What a
//!   slow subscriber costs is chosen with [`Overflow`]: nothing is ever discarded without the
//!   subscriber being told ([`Received::Lagged`]), and events the host marks as required are not
//!   discarded at all.
//! * [`serve_subscription`] is the body of the subscribe method in a [`Handler`](crate::Handler).
//! * [`Subscription`] is the client: it reconnects with a backoff until stopped, and stops for good
//!   when the host's identity is refused.
//!
//! An event may reach a subscriber more than once (a fresh first snapshot after lost events or
//! after a reconnect), so consumers treat events as idempotent.

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{json, Value};

use crate::contract::{CallContext, Emit};
use crate::stop::StopToken;
use crate::{Client, ConnectError, ServiceError, ERROR_HOST_IDENTITY};

/// How often [`serve_subscription`] looks at the call's flags while no event arrives.
/// [`CallContext`] reports a closed peer and a handoff as flags only, so there is nothing to wait on.
const FLAG_CHECK: Duration = Duration::from_millis(100);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What an [`EventHub`] does when a subscriber does not keep up.
pub enum Overflow<T> {
    /// Keep every event for every subscriber. The queue grows as far as the subscriber falls
    /// behind; suited to small events.
    Unbounded,
    /// Hold at most `capacity` discardable events per subscriber (at least one). When one more
    /// arrives, the queued discardable events are dropped, and the subscriber receives the events
    /// that were kept, then [`Received::Lagged`] with the count of the dropped ones, then a fresh
    /// first snapshot (when the hub has one), then the later events. An event for which `required`
    /// returns `true` is never dropped and does not count towards `capacity`.
    Bounded {
        /// The most discardable events one subscriber may have waiting.
        capacity: usize,
        /// Whether an event must reach every subscriber.
        required: fn(&T) -> bool,
    },
}

impl<T> Clone for Overflow<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Overflow<T> {}

impl<T> fmt::Debug for Overflow<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Overflow::Unbounded => f.write_str("Unbounded"),
            Overflow::Bounded { capacity, .. } => f
                .debug_struct("Bounded")
                .field("capacity", capacity)
                .finish_non_exhaustive(),
        }
    }
}

/// What a subscriber receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Received<T> {
    /// A published event, or the hub's first snapshot.
    Event(T),
    /// This subscriber fell behind and `lost` events were discarded. A fresh first snapshot, when
    /// the hub has one, follows at once.
    Lagged {
        /// How many events were discarded.
        lost: u64,
    },
}

enum Item<T> {
    Snapshot(T),
    Lagged(u64),
    Event { value: T, required: bool },
}

struct Queue<T> {
    items: VecDeque<Item<T>>,
    /// The queued events that may be discarded (always 0 under [`Overflow::Unbounded`]).
    discardable: usize,
    hub_gone: bool,
}

impl<T> Queue<T> {
    fn pop(&mut self) -> Option<Received<T>> {
        Some(match self.items.pop_front()? {
            Item::Snapshot(value) => Received::Event(value),
            Item::Lagged(lost) => Received::Lagged { lost },
            Item::Event { value, required } => {
                if !required {
                    self.discardable = self.discardable.saturating_sub(1);
                }
                Received::Event(value)
            }
        })
    }

    /// Drop everything that may be dropped, then queue the lag notice and a fresh snapshot behind
    /// the events that were kept: those are older than the snapshot, which must win.
    fn shed(&mut self, snapshot: Option<T>) {
        let mut lost = 0u64;
        self.items.retain(|item| match item {
            Item::Lagged(earlier) => {
                lost = lost.saturating_add(*earlier);
                false
            }
            Item::Snapshot(_) => false,
            Item::Event { required, .. } => {
                if !*required {
                    lost = lost.saturating_add(1);
                }
                *required
            }
        });
        self.items.push_back(Item::Lagged(lost));
        if let Some(value) = snapshot {
            self.items.push_back(Item::Snapshot(value));
        }
        self.discardable = 0;
    }
}

struct Slot<T> {
    queue: Mutex<Queue<T>>,
    changed: Condvar,
    receiver_gone: AtomicBool,
}

type Snapshot<T> = Box<dyn Fn() -> T + Send + Sync>;

/// A typed publish/subscribe hub. Share it in an `Arc`; dropping it ends every
/// [`EventReceiver`] once its queue is read.
pub struct EventHub<T> {
    overflow: Overflow<T>,
    snapshot: Option<Snapshot<T>>,
    subscribers: Mutex<Vec<Arc<Slot<T>>>>,
}

impl<T: Clone> EventHub<T> {
    /// A hub with no first snapshot.
    pub fn new(overflow: Overflow<T>) -> Self {
        Self {
            overflow,
            snapshot: None,
            subscribers: Mutex::new(Vec::new()),
        }
    }

    /// Give every new subscriber `snapshot()` as its first event, and again after it has lost
    /// events. It runs under the hub's locks, so it must be cheap, must not publish or subscribe,
    /// and must not take a lock that a caller may hold while it publishes or subscribes.
    pub fn with_snapshot(mut self, snapshot: impl Fn() -> T + Send + Sync + 'static) -> Self {
        self.snapshot = Some(Box::new(snapshot));
        self
    }

    /// Join the hub: the first snapshot (when there is one), then every event published from now on.
    pub fn subscribe(&self) -> EventReceiver<T> {
        let mut subscribers = lock(&self.subscribers);
        let slot = Arc::new(Slot {
            queue: Mutex::new(Queue {
                items: self
                    .snapshot
                    .iter()
                    .map(|make| Item::Snapshot(make()))
                    .collect(),
                discardable: 0,
                hub_gone: false,
            }),
            changed: Condvar::new(),
            receiver_gone: AtomicBool::new(false),
        });
        subscribers.push(slot.clone());
        EventReceiver { slot }
    }

    /// Queue `event` for every subscriber. A subscriber whose receiver was dropped is removed.
    pub fn publish(&self, event: T) {
        let mut subscribers = lock(&self.subscribers);
        subscribers.retain(|slot| !slot.receiver_gone.load(Ordering::SeqCst));
        let (limit, required) = match self.overflow {
            Overflow::Unbounded => (None, true),
            Overflow::Bounded { capacity, required } => (Some(capacity.max(1)), required(&event)),
        };
        for slot in subscribers.iter() {
            let mut queue = lock(&slot.queue);
            if !required {
                if limit.is_some_and(|limit| queue.discardable >= limit) {
                    queue.shed(self.snapshot.as_ref().map(|make| make()));
                }
                queue.discardable += 1;
            }
            queue.items.push_back(Item::Event {
                value: event.clone(),
                required,
            });
            slot.changed.notify_all();
        }
    }
}

impl<T> Drop for EventHub<T> {
    fn drop(&mut self) {
        for slot in lock(&self.subscribers).iter() {
            lock(&slot.queue).hub_gone = true;
            slot.changed.notify_all();
        }
    }
}

impl<T> fmt::Debug for EventHub<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventHub")
            .field("overflow", &self.overflow)
            .finish_non_exhaustive()
    }
}

/// One subscriber's end of an [`EventHub`].
pub struct EventReceiver<T> {
    slot: Arc<Slot<T>>,
}

impl<T> EventReceiver<T> {
    /// Wait for the next item; `None` once the hub is gone and the queue is empty.
    pub fn recv(&self) -> Option<Received<T>> {
        let queue = lock(&self.slot.queue);
        self.slot
            .changed
            .wait_while(queue, |q| q.items.is_empty() && !q.hub_gone)
            .unwrap_or_else(PoisonError::into_inner)
            .pop()
    }

    /// Wait up to `timeout` for the next item.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<Received<T>, RecvTimeoutError> {
        let queue = lock(&self.slot.queue);
        let (mut queue, _) = self
            .slot
            .changed
            .wait_timeout_while(queue, timeout, |q| q.items.is_empty() && !q.hub_gone)
            .unwrap_or_else(PoisonError::into_inner);
        match queue.pop() {
            Some(item) => Ok(item),
            None if queue.hub_gone => Err(RecvTimeoutError::Disconnected),
            None => Err(RecvTimeoutError::Timeout),
        }
    }

    /// The next item, if one is waiting.
    pub fn try_recv(&self) -> Result<Received<T>, TryRecvError> {
        let mut queue = lock(&self.slot.queue);
        match queue.pop() {
            Some(item) => Ok(item),
            None if queue.hub_gone => Err(TryRecvError::Disconnected),
            None => Err(TryRecvError::Empty),
        }
    }

    /// The hub's snapshot, if it is next in the queue.
    fn take_snapshot(&self) -> Option<Received<T>> {
        let mut queue = lock(&self.slot.queue);
        match queue.items.front() {
            Some(Item::Snapshot(_)) => queue.pop(),
            _ => None,
        }
    }

    /// Hand every item to `sink` on a thread named `thread_name`, for a subscriber in the
    /// publisher's own process. The thread ends once the hub is dropped.
    pub fn forward(
        self,
        thread_name: impl Into<String>,
        mut sink: impl FnMut(Received<T>) + Send + 'static,
    ) -> io::Result<JoinHandle<()>>
    where
        T: Send + 'static,
    {
        std::thread::Builder::new()
            .name(thread_name.into())
            .spawn(move || {
                while let Some(item) = self.recv() {
                    sink(item);
                }
            })
    }
}

impl<T> Drop for EventReceiver<T> {
    fn drop(&mut self) {
        self.slot.receiver_gone.store(true, Ordering::SeqCst);
    }
}

impl<T> fmt::Debug for EventReceiver<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventReceiver").finish_non_exhaustive()
    }
}

/// Serve one subscriber: the body of a subscribe method.
///
/// Sends, as `event` frames: the hub's first snapshot, then what `initial` returns (state a new
/// subscriber must not miss, such as requests still waiting for an answer), then every event in
/// order. After lost events it sends the lag notice, a fresh snapshot and `initial` again.
/// `encode` turns each item into a frame; returning `None` sends nothing for it.
///
/// Returns `Ok(Value::Null)` when the caller hangs up, a handoff is requested, `stop` is triggered
/// or the hub is dropped. Take `rx` from [`EventHub::subscribe`] before reading the state `initial`
/// reports, so nothing falls between the two.
pub fn serve_subscription<T>(
    cx: &CallContext,
    emit: &Emit,
    stop: &StopToken,
    rx: EventReceiver<T>,
    mut initial: impl FnMut() -> Vec<T>,
    mut encode: impl FnMut(Received<T>) -> Option<Value>,
) -> Result<Value, ServiceError> {
    let mut send = |item: Received<T>| {
        if let Some(frame) = encode(item) {
            emit(frame);
        }
    };
    let mut first = |send: &mut dyn FnMut(Received<T>)| {
        if let Some(snapshot) = rx.take_snapshot() {
            send(snapshot);
        }
        for event in initial() {
            send(Received::Event(event));
        }
    };
    first(&mut send);
    while !(cx.peer_closed() || cx.handoff_requested() || stop.is_stopped()) {
        match rx.recv_timeout(FLAG_CHECK) {
            Ok(Received::Lagged { lost }) => {
                send(Received::Lagged { lost });
                first(&mut send);
            }
            Ok(item) => send(item),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(Value::Null)
}

/// What a [`Subscription`] calls and how it reconnects.
#[derive(Debug, Clone)]
pub struct SubscriptionConfig {
    method: String,
    params: Value,
    thread_name: String,
    backoff: Duration,
    max_backoff: Duration,
    /// `(frame field, params field)`: the cursor carried over to the next attempt.
    resume: Option<(String, String)>,
}

impl SubscriptionConfig {
    /// Subscribe through `method` with empty params, a 250 ms first backoff doubling to 2 s.
    pub fn new(method: impl Into<String>) -> Self {
        Self {
            method: method.into(),
            params: json!({}),
            thread_name: "rk-subscription".to_string(),
            backoff: Duration::from_millis(250),
            max_backoff: Duration::from_secs(2),
            resume: None,
        }
    }

    /// The params sent with each subscribe request.
    pub fn params(mut self, params: Value) -> Self {
        self.params = params;
        self
    }

    /// Resume instead of starting over: the latest value of `frame_field` seen in any event frame
    /// is sent as the `params_field` of every later subscribe request (the params must be an
    /// object). For a host whose frames carry a cursor.
    pub fn resume(
        mut self,
        frame_field: impl Into<String>,
        params_field: impl Into<String>,
    ) -> Self {
        self.resume = Some((frame_field.into(), params_field.into()));
        self
    }

    /// The name of the subscription thread.
    pub fn thread_name(mut self, name: impl Into<String>) -> Self {
        self.thread_name = name.into();
        self
    }

    /// The wait before reconnecting: `first`, doubling up to `max`. It returns to `first` once a
    /// connection has delivered an event.
    pub fn backoff(mut self, first: Duration, max: Duration) -> Self {
        self.backoff = first;
        self.max_backoff = max.max(first);
        self
    }
}

/// What a [`Subscription`] reports, on its own thread.
#[derive(Debug)]
pub enum SubscriptionUpdate<'a> {
    /// One `event` frame from the host.
    Event(&'a Value),
    /// The host's identity was refused (`host_identity`). The subscription has ended for good.
    Refused(ServiceError),
}

#[derive(Default)]
struct Link {
    stopped: bool,
    client: Option<Arc<Client>>,
}

#[derive(Default)]
struct Control {
    link: Mutex<Link>,
    changed: Condvar,
}

impl Control {
    fn stopped(&self) -> bool {
        lock(&self.link).stopped
    }

    /// Remember the connection in use so [`Subscription::stop`] can abort it. `false` once stopped.
    fn hold(&self, client: &Arc<Client>) -> bool {
        let mut link = lock(&self.link);
        if !link.stopped {
            link.client = Some(client.clone());
        }
        !link.stopped
    }

    fn release(&self) {
        lock(&self.link).client = None;
    }

    /// Wait out a backoff. Returns `true` as soon as the subscription is stopped.
    fn wait(&self, backoff: Duration) -> bool {
        let link = lock(&self.link);
        self.changed
            .wait_timeout_while(link, backoff, |link| !link.stopped)
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .stopped
    }
}

/// The stop handle of a subscription kept open on its own thread. Dropping the handle does not stop
/// it; call [`Subscription::stop`].
pub struct Subscription {
    control: Arc<Control>,
}

impl Subscription {
    /// Keep one long call open on a thread of its own, reconnecting until stopped.
    ///
    /// `connect` opens a connection for each attempt and owns host verification: use
    /// [`Client::connect_expecting`]. The call has no deadline, whatever the client was opened
    /// with. Every failure and every normal end is followed by a new attempt after the backoff,
    /// except a refused host identity, which is reported once as
    /// [`SubscriptionUpdate::Refused`]. The error is the thread failing to start.
    pub fn spawn<C, U>(config: SubscriptionConfig, connect: C, on_update: U) -> io::Result<Self>
    where
        C: FnMut() -> Result<Client, ConnectError> + Send + 'static,
        U: FnMut(SubscriptionUpdate<'_>) + Send + 'static,
    {
        let control = Arc::new(Control::default());
        let shared = control.clone();
        std::thread::Builder::new()
            .name(config.thread_name.clone())
            .spawn(move || run(&config, &shared, connect, on_update))?;
        Ok(Self { control })
    }

    /// End the subscription: aborts the connection in use and cuts a backoff short. An update
    /// already being handled finishes. May be called from any thread, more than once.
    pub fn stop(&self) {
        let mut link = lock(&self.control.link);
        link.stopped = true;
        if let Some(client) = link.client.take() {
            client.abort();
        }
        self.control.changed.notify_all();
    }
}

impl fmt::Debug for Subscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Subscription").finish_non_exhaustive()
    }
}

fn run(
    config: &SubscriptionConfig,
    control: &Control,
    mut connect: impl FnMut() -> Result<Client, ConnectError>,
    mut on_update: impl FnMut(SubscriptionUpdate<'_>),
) {
    let mut backoff = config.backoff;
    let mut params = config.params.clone();
    while !control.stopped() {
        let mut delivered = false;
        let ended = connect()
            .map_err(ConnectError::into_service_error)
            .and_then(|client| {
                client.set_deadline(None);
                let client = Arc::new(client);
                if !control.hold(&client) {
                    return Ok(());
                }
                let sent = params.clone();
                let result = client.call_large(&config.method, sent, &mut |ev| {
                    if !control.stopped() {
                        delivered = true;
                        if let Some((from, to)) = &config.resume {
                            if let (Some(cursor), Some(map)) =
                                (ev.get(from), params.as_object_mut())
                            {
                                map.insert(to.clone(), cursor.clone());
                            }
                        }
                        on_update(SubscriptionUpdate::Event(ev));
                    }
                });
                control.release();
                result.map(drop)
            });
        if control.stopped() {
            return;
        }
        if let Err(e) = ended {
            if e.code == ERROR_HOST_IDENTITY {
                on_update(SubscriptionUpdate::Refused(e));
                return;
            }
        }
        if delivered {
            backoff = config.backoff;
        }
        if control.wait(backoff) {
            return;
        }
        backoff = backoff.saturating_mul(2).min(config.max_backoff);
    }
}
