//! Supervision of the owned core process child (engine-split Move 8).
//!
//! The loop itself is `rightkit_daemon::supervisor::supervise_adopted`: it polls the child once a
//! second, probes the service each poll, ends a core that stopped answering and relaunches
//! through the closure `spawn::launcher` builds. Policy comes from `rightkit-child-process`
//! (three restarts per rolling minute, 250 ms doubling to 5 s; a hang is declared after
//! `HANG_FAILURES` consecutive failed probes). This file keeps what is specific to mail: the
//! [`LockMirror`], the [`CoreStatus`] the transport reads, and the wiring values.
//!
//! What a restart keeps and what it does not.
//! * The session secret and the private suite root are the shell's for the whole launch, so a
//!   replacement core is handed the same pair on stdin and the shell's `Endpoint` and event pump
//!   stay valid. The shell still verifies the host binary on every connection.
//! * The lock state is the shell's to remember, because the dying core cannot say. Every
//!   `ui.set_lock`, `ui.set_lock_enabled` and `ui.lock_status` answer passes through the
//!   transport into [`LockMirror`]; a replacement starts `--locked` exactly when the last answer
//!   said the lock blocks the database ([`lock_state_fn`]). A crash while the user is locked
//!   therefore never opens the database, and a crash while unlocked does not ask for a second
//!   prompt. The mirror only goes stale in the locked direction: sending a locking request sets
//!   it at once, and only an answer ordered after the newest request (a request that is still
//!   the newest, or a poll that began after every request ended) clears it.
//!   A core with the lock on starts locked even when told `--unlocked`; the shell then sends it
//!   the unlock before the replacement is reported Ready (`shell_mode`). A transition in
//!   flight when the core died left no answer, so the mirror stays locked; in doubt the
//!   replacement starts `--locked`.
//! * A pending unlock is not carried across: the replacement's generation counter restarts, so
//!   the user simply unlocks again if the prompt was open.
//!
//! Probing uses `ui.lock_generation`, a single atomic read in the core that never waits on the
//! transition gate, so a long unlock or key rotation is not mistaken for a hang. While a
//! replacement has not yet answered, a failed probe is only startup and the health tracker's
//! startup timeout (not its failure count) decides.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_child_process::{HealthPolicy, RestartMode, RestartPolicy};
use rightkit_daemon::supervisor::{
    LockState, LockStateFn, SupervisorConfig, SupervisorHandle, SupervisorState, SupervisorStatus,
};
use serde_json::Value;

use crate::engine_api::lock;
use rightkit_app_lock::{AppLockState, AppLockStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Up,
    Restarting,
    Failed,
}

/// Whether the core is serving, shared with the transport so a call during a restart fails with
/// a clear sentence instead of a pipe error. The state and the launch count are read from the
/// supervisor itself (`SupervisorHandle::status`); the sentences are this crate's own.
pub(crate) struct CoreStatus {
    /// Set once `supervise_adopted` has returned; `shutdown` takes it back to stop the
    /// supervisor. Before it is set the core counts as Up (the shell has just verified it).
    handle: Mutex<Option<SupervisorHandle>>,
}

impl CoreStatus {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            handle: Mutex::new(None),
        })
    }

    /// Hand over the supervisor, for `status()` reads.
    pub(crate) fn set_handle(&self, handle: SupervisorHandle) {
        *self.handle.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
    }

    /// Take the supervisor back (shutdown stops it and recovers the child).
    pub(crate) fn take_handle(&self) -> Option<SupervisorHandle> {
        self.handle.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn snapshot(&self) -> Option<SupervisorStatus> {
        self.handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(SupervisorHandle::status)
    }

    /// Ready is Up; a core starting or waiting out a backoff is Restarting; a spent budget, a
    /// policy that waits for demand (never, under `Automatic`) or a stopped supervisor is Failed.
    pub(crate) fn phase(&self) -> Phase {
        match self.snapshot().map(|s| s.state) {
            None | Some(SupervisorState::Ready) => Phase::Up,
            Some(SupervisorState::Starting | SupervisorState::WaitingRestart) => Phase::Restarting,
            Some(
                SupervisorState::Exhausted
                | SupervisorState::AwaitingDemand
                | SupervisorState::Stopped,
            ) => Phase::Failed,
        }
    }

    /// The text a call gets while the core is not serving; `None` while it is.
    pub(crate) fn unavailable_message(&self) -> Option<&'static str> {
        let labels = &crate::host::host().labels;
        match self.phase() {
            Phase::Up => None,
            Phase::Restarting => Some(labels.engine_restarting),
            Phase::Failed => Some(labels.engine_stopped),
        }
    }
}

/// How a call relates to the lock state, fixed when the call starts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TicketKind {
    /// `ui.set_lock` / `ui.set_lock_enabled`: a request that changes the lock.
    Request,
    /// `ui.lock_status`: an observation that may be older than a later request.
    Poll,
    Other,
}

/// Taken by [`LockMirror::begin`] before a call is sent; handed back with its outcome.
pub(crate) struct Ticket {
    kind: TicketKind,
    /// Position in the mirror's monotonic order of events.
    seq: u64,
    /// A poll that started while no lock request was in flight.
    clean: bool,
}

#[derive(Default)]
struct MirrorState {
    blocks: bool,
    seq: u64,
    /// Start of the newest lock request.
    latest_begin: u64,
    /// Newest start OR end of any lock request: an observation that began before it is stale.
    last_change: u64,
    /// Lock requests sent and not yet answered or failed.
    pending: u32,
    last: Option<AppLockStatus>,
}

/// The shell's record of the lock state, which a replacement core starts from. It may only go
/// stale in the locked direction: it turns to "blocks" when a locking request is SENT, and turns
/// back only from an answer that is ordered after the newest request.
pub(crate) struct LockMirror {
    state: Mutex<MirrorState>,
}

impl LockMirror {
    pub(crate) fn new(blocks_db: bool) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(MirrorState {
                blocks: blocks_db,
                ..MirrorState::default()
            }),
        })
    }

    fn st(&self) -> std::sync::MutexGuard<'_, MirrorState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// True when the lock was enabled and not unlocked at the last ordered answer, or a locking
    /// request has been sent since.
    pub(crate) fn blocks_db(&self) -> bool {
        self.st().blocks
    }

    /// Call before a lock method is sent, whatever its outcome. A request that locks (or turns
    /// the lock on, or is unclear) sets `blocks` at once, before any answer can arrive.
    pub(crate) fn begin(&self, method: &str, params: &Value) -> Ticket {
        let mut st = self.st();
        st.seq += 1;
        let seq = st.seq;
        let clean = st.pending == 0;
        let kind = if method == lock::SET_LOCK || method == lock::SET_LOCK_ENABLED {
            st.pending += 1;
            st.latest_begin = seq;
            st.last_change = seq;
            let relaxes = if method == lock::SET_LOCK {
                params.get("state").and_then(Value::as_str) == Some("unlocked")
            } else {
                params.get("enabled").and_then(Value::as_bool) == Some(false)
            };
            if !relaxes {
                st.blocks = true;
            }
            TicketKind::Request
        } else if method == lock::LOCK_STATUS {
            TicketKind::Poll
        } else {
            TicketKind::Other
        };
        Ticket { kind, seq, clean }
    }

    /// The call failed or got no answer: the mirror keeps its (safer) state.
    pub(crate) fn failed(&self, ticket: &Ticket) {
        if ticket.kind == TicketKind::Request {
            Self::finish(&mut self.st());
        }
    }

    fn finish(st: &mut MirrorState) {
        st.pending = st.pending.saturating_sub(1);
        st.seq += 1;
        st.last_change = st.seq;
    }

    /// Learn from a successful call. A locked answer always counts; an unlocked one counts only
    /// when it is ordered after every lock request: a request answers for itself only while it is
    /// still the newest, a poll only when nothing was sent or answered since it started.
    pub(crate) fn observe(&self, ticket: &Ticket, answer: &Value) {
        if ticket.kind == TicketKind::Other {
            return;
        }
        let parsed = serde_json::from_value::<AppLockStatus>(answer.clone());
        let mut st = self.st();
        if ticket.kind == TicketKind::Request {
            Self::finish(&mut st);
        }
        let Ok(status) = parsed else {
            return;
        };
        let may_clear = match ticket.kind {
            TicketKind::Request => ticket.seq == st.latest_begin,
            _ => ticket.clean && ticket.seq > st.last_change && st.pending == 0,
        };
        if status.enabled && status.state != AppLockState::Unlocked {
            st.blocks = true;
        } else if may_clear {
            st.blocks = false;
        } else {
            return; // an older "unlocked" is ignored, even as the fallback status
        }
        st.last = Some(status);
    }

    /// The status to show when the core cannot be asked: the last one it gave, or, before it gave
    /// any, one derived from the start-up outcome.
    pub(crate) fn fallback_status(&self) -> AppLockStatus {
        let st = self.st();
        let blocked = st.blocks;
        if let Some(status) = st.last.clone() {
            if !blocked || (status.enabled && status.state != AppLockState::Unlocked) {
                return status;
            }
        }
        AppLockStatus {
            enabled: blocked,
            state: if blocked {
                AppLockState::Locked
            } else {
                AppLockState::Unlocked
            },
            available: true,
            reason: None,
        }
    }
}

/// How often the child is checked and probed.
const POLL: Duration = Duration::from_secs(1);
/// Consecutive failed probes of a core that had answered before it is declared hung. At worst
/// each costs a poll interval, the connect deadline (plus the library's 250 ms allowance) and
/// the call deadline, so a core that stops answering is replaced within 20 s.
const HANG_FAILURES: u32 = 6;
/// How long a hung core gets to exit after its stdin closes before its tree is ended.
const STOP_GRACE: Duration = Duration::from_secs(2);

/// What the shell runs: three restarts per rolling minute with 250 ms doubling to 5 s, a
/// `startup_timeout` for a replacement to first answer.
pub(crate) fn config(startup_timeout: Duration) -> Result<SupervisorConfig, String> {
    let restart = RestartPolicy::new(
        RestartMode::Automatic,
        3,
        Duration::from_secs(60),
        Duration::from_millis(250),
        Duration::from_secs(5),
    )
    .unwrap_or_default();
    let health = HealthPolicy::new(startup_timeout, HANG_FAILURES)
        .map_err(|e| format!("health policy: {e}"))?;
    Ok(SupervisorConfig::new(restart, health)
        .poll_interval(POLL)
        .stop_grace(STOP_GRACE))
}

/// The lock input of each launch: locked exactly when the mirror says the lock blocks the
/// database, so a crash while locked never opens it and a crash while unlocked asks no prompt.
pub(crate) fn lock_state_fn(mirror: Arc<LockMirror>) -> LockStateFn {
    Arc::new(move || {
        if mirror.blocks_db() {
            LockState::Locked
        } else {
            LockState::Unlocked
        }
    })
}

#[cfg(test)]
mod supervise_tests;
