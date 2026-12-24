//! What the card queues ask of their host and how they start threads. A queue owns what is on
//! screen and what an answer does; the host draws, words and publishes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::unlock::{Engine, PinStep};

/// The owner's press on a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Accept,
    Decline,
    Close,
    Retry,
    Always,
}

/// Whose card is in a card slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardKind {
    Unlock,
    Requests,
    Waiting,
    Browser,
    Phone,
    Pairing,
    Join,
    Inbox,
}

/// What a drawn card answers. A host keeps it with the card and hands the drawn card's own back on
/// a press, never the one of whatever holds the slot by then. A queue acts only on an id it still
/// shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardRef {
    pub kind: CardKind,
    pub id: String,
}

impl CardRef {
    pub(crate) fn new(kind: CardKind, id: impl Into<String>) -> Self {
        Self {
            kind,
            id: id.into(),
        }
    }
}

/// Which PIN window a queue wants; the host words it.
pub enum PinAsk<'a> {
    /// Allow the unlock request described by `summary`.
    Unlock { summary: &'a str },
    /// Choose a new PIN.
    Reset,
    /// Allow a waiting approval.
    Approval,
}

/// What a PIN window runs for each entry.
pub type PinSubmit = Box<dyn FnMut(String) -> PinStep>;

pub trait Shell: Engine + Sync + 'static {
    /// Starts every thread name, as in `{prefix}-devices`.
    fn thread_prefix(&self) -> &'static str;
    fn engine_running(&self) -> bool;
    fn log(&self, event: &str, fields: &[(&str, &str)]);
    /// The owner's chosen check: `hello`, `pin`, or anything else for either.
    fn owner_mode(&self) -> &'static str;
    /// Whether this computer can sign with the owner key now.
    fn signing_path(&self) -> bool;
    /// Runs the PIN window on the calling thread until it closes.
    fn pin_dialog(&self, ask: PinAsk<'_>, submit: PinSubmit);
}

pub(crate) fn locked<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `true` the first time only.
pub(crate) fn first(started: &AtomicBool) -> bool {
    !started.swap(true, Ordering::SeqCst)
}

/// Starts `{prefix}-{name}`; `false`, with `failed` logged, when the thread could not start.
pub(crate) fn spawn(
    host: &impl Shell,
    name: &str,
    failed: &str,
    job: impl FnOnce() + Send + 'static,
) -> bool {
    let spawned = std::thread::Builder::new()
        .name(format!("{}-{name}", host.thread_prefix()))
        .spawn(job);
    match spawned {
        Ok(_) => true,
        Err(error) => {
            host.log(failed, &[("reason", error.to_string().as_str())]);
            false
        }
    }
}

/// A host for the queue tests: a scripted engine that keeps the methods called and one card slot.
#[cfg(test)]
pub(crate) mod scripted {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use serde_json::{Value, json};

    use super::*;
    use crate::unlock::CallFailure;

    #[derive(Default)]
    pub(crate) struct Scripted {
        replies: Mutex<BTreeMap<&'static str, Value>>,
        calls: Mutex<Vec<String>>,
        slot: Mutex<Option<CardRef>>,
    }

    impl Scripted {
        pub(crate) fn new() -> &'static Self {
            Box::leak(Box::default())
        }

        pub(crate) fn reply(&self, method: &'static str, reply: Value) {
            locked(&self.replies).insert(method, reply);
        }

        pub(crate) fn called(&self, method: &str) -> bool {
            locked(&self.calls).iter().any(|call| call == method)
        }

        /// The card in the slot.
        pub(crate) fn drawn(&self) -> Option<CardRef> {
            locked(&self.slot).clone()
        }

        pub(crate) fn draw(&self, of: &CardRef) {
            *locked(&self.slot) = Some(of.clone());
        }

        /// Takes the card down when it is one of `kinds`, as a host's `close` must.
        pub(crate) fn take_down(&self, kinds: &[CardKind]) {
            let mut slot = locked(&self.slot);
            if slot.as_ref().is_some_and(|of| kinds.contains(&of.kind)) {
                *slot = None;
            }
        }
    }

    impl Engine for Scripted {
        fn call(&self, method: &str, _: Value) -> Result<Value, CallFailure> {
            locked(&self.calls).push(method.to_string());
            Ok(locked(&self.replies)
                .get(method)
                .cloned()
                .unwrap_or_else(|| json!({})))
        }
    }

    impl Shell for Scripted {
        fn thread_prefix(&self) -> &'static str {
            "test"
        }
        fn engine_running(&self) -> bool {
            true
        }
        fn log(&self, _: &str, _: &[(&str, &str)]) {}
        fn owner_mode(&self) -> &'static str {
            "pin"
        }
        fn signing_path(&self) -> bool {
            false
        }
        fn pin_dialog(&self, _: PinAsk<'_>, _: PinSubmit) {}
    }
}
