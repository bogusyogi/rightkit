//! Dispatch of an outgoing content brief to an editor engine that runs as an external process. The host never renders
//! or edits media: `dispatch.run` runs the engine's `brief run` command against a stored brief and hands each delivery
//! envelope the engine wrote to the host's accept step.
//!
//! - The engine executable is located through the host's [`DispatchHost::locate_engine`] (by default the installed
//!   app, through rightkit-daemon discovery): no environment variable, no PATH search, no checkout. An engine that is
//!   not installed is `engine_missing`, nothing spawned.
//! - The child is an owned process (rightkit-child-process): no shell, a minimal explicit environment, a hard
//!   wall-clock timeout, a stdout cap, a stderr tail cap, and the whole tree ended on timeout, on output overflow and
//!   after a normal exit.
//! - An attempt row is written `running` before the spawn and finished after it. A crash in between leaves a `running`
//!   row with a dead owner; the next call marks it `interrupted` and refuses to run again until the caller passes
//!   `retry_interrupted`. No silent rerun.
//! - The engine's identity (pid, start identity, executable path) is written on the attempt row right after the spawn.
//!   A `running` attempt whose owner is dead is swept before anything else touches it: its recorded engine and the
//!   descendants are terminated, bounded, only when a live process still matches the recorded identity. Where identity
//!   cannot be read nothing is killed and the attempt says `sweep_unverified`.
//! - A guard around the child terminates its tree, bounded, on every early return or unwind after the spawn.
//! - A request already `delivered` returns the stored envelopes and spawns nothing. A `partial` request runs again.
//!   The delivered check is repeated under the attempt write lock, so a delivery made between the first check and the
//!   write is never followed by a second engine run.
//! - The engine result is `done` (outcome `delivered`) or `partial` (outcome `partial`, a normal outcome). Every
//!   non-null envelope of its `deliverables` is accepted together through [`DispatchHost::accept_batch`]: if any is
//!   refused none is stored and the outcome is `delivery_invalid`. `skipped` is recorded verbatim. No spend field is
//!   ever passed to the engine.
//! - `now` is an input and the only source of stored timestamps. The wall clock is read for the timeout, and to stop
//!   a later `now` from making another process's live attempt look stale.
//!
//! Ports: the host implements [`DispatchHost`] (briefs, contract check, text gate, envelope acceptance, engine location,
//! scratch directory) and [`AttemptStore`] (the attempt rows and the write lock they are written under). The store owner
//! keeps the `dispatch_attempts` schema and its migrations; this crate sends no SQL.
//!
//! Moved from PostRight's engine `dispatch.rs` (24 Dec 2026). Engine ids, names and copy come in through [`EngineDef`].
pub mod protocol;

mod attempts;
mod child;
mod commands;
mod judge;
mod port;

#[cfg(test)]
mod tests;

pub use child::{EngineRecord, SOURCE as ENGINE_IDENTITY_SOURCE};
pub use commands::{dispatch, load_brief, Dispatch, METHODS, WRITE_METHODS};
pub use port::{
    AttemptRead, AttemptStore, AttemptTxn, BatchEnvelope, BriefView, DispatchHost, NewAttempt,
    RunningRow,
};

use std::time::Duration;

/// One engine the host runs. `id` is the value `engine` takes on the wire and on the attempt rows. `app` is the installed
/// app's display name and `exe` the engine executable; both are used only to find the install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineDef {
    pub id: &'static str,
    pub app: &'static str,
    pub exe: &'static str,
}

/// The deliverable key of an envelope the engine gave none: the empty string, as the host stores it.
pub const DEFAULT_DELIVERABLE: &str = "";

/// The timeout when the request gives none, and the largest one a request may ask for.
pub(crate) const DEFAULT_TIMEOUT_SECS: u64 = 600;
pub(crate) const MAX_TIMEOUT_SECS: u64 = 3600;
/// stdout is read up to this many bytes; one more byte ends the child as `engine_failed`.
pub(crate) const OUTPUT_CAP: usize = 1024 * 1024;
/// An envelope file larger than this is `delivery_invalid`.
pub(crate) const ENVELOPE_CAP: usize = 1024 * 1024;
/// The stderr tail kept and reported, in bytes.
pub(crate) const STDERR_TAIL_BYTES: usize = 4096;
pub(crate) const POLL: Duration = Duration::from_millis(25);
/// Tree-wide grace between TERM and KILL on Unix.
pub(crate) const KILL_GRACE: Duration = Duration::from_millis(500);
/// Grace plus reap bound for the tree termination.
pub(crate) const REAP_BOUND: Duration = Duration::from_secs(5);
/// How long the pipe readers get to finish after the tree is gone.
pub(crate) const DRAIN: Duration = Duration::from_secs(2);
