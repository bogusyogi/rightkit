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
