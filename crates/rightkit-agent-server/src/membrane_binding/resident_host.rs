//! Membrane resident host for an app's daemon (R26, rightkit#2104; CodeRight RL15,
//! `AMENDMENT_2026-12-06.md` section 2.2; `docs/SERVICE-HOSTING.md`).
//!
//! Off unless the host sets `host_options::membrane_resident_host`; with it off nothing here
//! starts a process and the status reports only who else is serving.
//!
//! With it on, the daemon starts `membrane serve` as an owned child at the first Membrane use
//! while at least one hosting client holds presence, from a payload the neutral locator has just
//! verified (R20), and only when no resident is serving. It holds the child's input pipe and
//! nothing else: no connection, socket or port, so every call stays a one-shot `membrane` child
//! that finds the resident by itself. The pipe is closed, and after 2 s the child killed, when
//! the last hosting client's presence has been gone for the presence linger and when the daemon
//! exits. A child that prints "already serving" and exits 0 lost the race for Membrane's owner
//! lock: the daemon is not the host and leaves the resident that is serving alone. A child that
//! dies may be started again at a later use, once per task and not within 30 s. Nothing here
//! sends a request, so nothing here can replay one.
//!
//! Only a process that bound its presence table ([`bind_presence`], the `serve` path) can host:
//! the desktop host, the terminal app and the CLI never call it.

use rightkit_child_process::{OwnedChild, OwnedCommand};
use rightkit_daemon::loopback::Presence;
use rightkit_memory_client::membrane as client;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// What `membrane serve` prints when another resident holds the owner lock
/// (`rightkit-context/src/serve.rs`).
const ALREADY_SERVING: &str = "already serving";
/// How long the child gets to drain after its pipe closes before it is killed (RL15 rule 8).
const STOP_GRACE: Duration = Duration::from_secs(2);
/// The least time between two starts, and between a death and the restart (RL15 rules 6, 11).
const START_SPACING: Duration = Duration::from_secs(30);
/// Tasks remembered as having used their one restart.
const RESTART_TASKS_KEPT: usize = 256;

/// Why a start was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoStart {
    OptionOff,
    /// This process is not a daemon with a presence table.
    NotADaemon,
    AlreadyHosting,
    /// A start is being made on another thread.
    Starting,
    NoHostingClient,
    /// A fresh `resident.json`: someone is serving.
    ResidentServing,
    /// Less than [`START_SPACING`] since the last start or since the child died.
    TooSoon,
    /// This task already used its one restart.
    TaskAlreadyRestarted,
}

/// The facts a start is decided from. Kept apart from the process handling so the rule is
/// tested as a table.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StartFacts {
    pub option_on: bool,
    pub daemon: bool,
    pub hosting: bool,
    pub starting: bool,
    pub hosting_clients: usize,
    pub resident_fresh: bool,
    pub since_last_start: Option<Duration>,
    pub since_death: Option<Duration>,
    pub task_already_restarted: bool,
}

pub(crate) fn decide(facts: &StartFacts) -> Result<(), NoStart> {
    if !facts.option_on {
        return Err(NoStart::OptionOff);
    }
    if !facts.daemon {
        return Err(NoStart::NotADaemon);
    }
    if facts.hosting {
        return Err(NoStart::AlreadyHosting);
    }
    if facts.starting {
        return Err(NoStart::Starting);
    }
    if facts.hosting_clients == 0 {
        return Err(NoStart::NoHostingClient);
    }
    if facts.resident_fresh {
        return Err(NoStart::ResidentServing);
    }
    let too_soon = |since: Option<Duration>| since.is_some_and(|since| since < START_SPACING);
    if too_soon(facts.since_last_start) || too_soon(facts.since_death) {
        return Err(NoStart::TooSoon);
    }
    if facts.since_death.is_some() && facts.task_already_restarted {
        return Err(NoStart::TaskAlreadyRestarted);
    }
    Ok(())
}

/// How a started child ended, as its output reader saw it.
#[derive(Default)]
struct ChildEnd {
    ended: AtomicBool,
    already_serving: AtomicBool,
}

#[derive(Default)]
struct Inner {
    child: Option<OwnedChild>,
    end: Option<Arc<ChildEnd>>,
    starting: bool,
    last_start: Option<Instant>,
    died_at: Option<Instant>,
    restart_tasks: Vec<String>,
    zero_hosting_since: Option<Instant>,
    /// The last thing that kept this daemon from hosting, for the status.
    note: Option<String>,
}

fn inner() -> MutexGuard<'static, Inner> {
    static INNER: OnceLock<Mutex<Inner>> = OnceLock::new();
    INNER
        .get_or_init(|| Mutex::new(Inner::default()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

static PRESENCE: OnceLock<Arc<Presence>> = OnceLock::new();

/// Make this process able to host: called once by the daemon's `serve` path with its presence
/// table. Without it [`on_membrane_use`] never starts anything.
pub(crate) fn bind_presence(presence: Arc<Presence>) {
    let _ = PRESENCE.set(presence);
}

fn membrane_state_root() -> Option<PathBuf> {
    client::LocatorRoots::installed().membrane_state
}

fn resident_fresh() -> bool {
    membrane_state_root().is_some_and(|root| client::resident_is_fresh(&root))
}

/// Note a child that ended since the last look: lost the race ("not host"), or died.
fn settle(inner: &mut Inner, now: Instant) {
    let Some(end) = inner.end.clone() else {
        return;
    };
    if !end.ended.load(Ordering::SeqCst) {
        return;
    }
    inner.end = None;
    let status = inner.child.take().and_then(|mut child| {
        child
            .wait_timeout(Duration::from_millis(500))
            .ok()
            .flatten()
    });
    let clean = status.is_some_and(|status| status.success());
    if clean && end.already_serving.load(Ordering::SeqCst) {
        // Another resident holds the owner lock. Not the host; nothing more is done, and the
        // spacing keeps this from being tried again in a loop.
        inner.note = Some("not host: another resident is already serving".to_owned());
    } else {
        inner.died_at = Some(now);
        inner.note = Some(match status {
            Some(status) => format!("the resident this daemon hosted ended ({status})"),
            None => "the resident this daemon hosted ended".to_owned(),
        });
        tracing::warn!(
            event = "membrane_resident_ended",
            clean,
            "the hosted resident ended"
        );
    }
}

/// A Membrane use by `task` (a turn's context pull). Starts a resident when the rules allow, on
/// a thread of its own, and returns at once: the use that triggered it stays a one-shot call.
pub(crate) fn on_membrane_use(task: &str) {
    if !crate::host_options::membrane_resident_host() {
        return;
    }
    let Some(presence) = PRESENCE.get() else {
        return;
    };
    let now = Instant::now();
    let hosting_clients = presence.hosting_count(now);
    let fresh = hosting_clients > 0 && resident_fresh();
    let mut inner = inner();
    settle(&mut inner, now);
    let facts = StartFacts {
        option_on: true,
        daemon: true,
        hosting: inner.child.is_some(),
        starting: inner.starting,
        hosting_clients,
        resident_fresh: fresh,
        since_last_start: inner.last_start.map(|at| now.saturating_duration_since(at)),
        since_death: inner.died_at.map(|at| now.saturating_duration_since(at)),
        task_already_restarted: inner.restart_tasks.iter().any(|seen| seen == task),
    };
    if decide(&facts).is_err() {
        return;
    }
    if inner.died_at.is_some() {
        if inner.restart_tasks.len() >= RESTART_TASKS_KEPT {
            inner.restart_tasks.remove(0);
        }
        inner.restart_tasks.push(task.to_owned());
    }
    inner.starting = true;
    inner.last_start = Some(now);
    drop(inner);
    let spawned = std::thread::Builder::new()
        .name(crate::host_identity::prefixed("membrane-host"))
        .spawn(start);
    if spawned.is_err() {
        let mut inner = self::inner();
        inner.starting = false;
        inner.note = Some("the resident could not be started: no thread".to_owned());
    }
}

/// Verify the payload afresh and start `membrane serve` from it. When Pulse is installed the
/// locator names Pulse's copy first, so Pulse's own calls reach this resident (a `membrane` call
/// uses a resident only when it is the caller's own executable).
fn start() {
    let outcome = client::locate_verified()
        .map_err(|refusal| refusal.reason())
        .and_then(|payload| {
            let mut command = OwnedCommand::new(&payload.binary);
            command
                .command_mut()
                .arg("serve")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            command
                .spawn()
                .map_err(|error| format!("`membrane serve` did not start ({})", error.kind()))
        });
    let mut inner = inner();
    inner.starting = false;
    match outcome {
        Ok(mut child) => {
            let end = Arc::new(ChildEnd::default());
            if let Some(stdout) = child.take_stdout() {
                let seen = end.clone();
                let reader = std::thread::Builder::new()
                    .name(crate::host_identity::prefixed("membrane-host-out"))
                    .spawn(move || {
                        // The child's stdout ends when the child does.
                        for line in BufReader::new(stdout).lines() {
                            match line {
                                Ok(line) if line.trim() == ALREADY_SERVING => {
                                    seen.already_serving.store(true, Ordering::SeqCst);
                                }
                                Ok(_) => {}
                                Err(_) => break,
                            }
                        }
                        seen.ended.store(true, Ordering::SeqCst);
                    });
                if reader.is_err() {
                    end.ended.store(true, Ordering::SeqCst);
                }
            } else {
                end.ended.store(true, Ordering::SeqCst);
            }
            inner.child = Some(child);
            inner.end = Some(end);
            inner.died_at = None;
            inner.zero_hosting_since = None;
            inner.note = None;
            tracing::info!(
                event = "membrane_resident_started",
                "hosting the Membrane resident"
            );
        }
        Err(reason) => {
            tracing::warn!(event = "membrane_resident_not_started", %reason);
            inner.note = Some(reason);
        }
    }
}

/// Close the pipe, give the child [`STOP_GRACE`] to drain, then kill it. Blocks for up to the
/// grace.
fn stop_child(mut child: OwnedChild) {
    child.close_stdin();
    let _ = child.wait_then_kill(STOP_GRACE);
}

/// Called on the daemon's presence sweep. Stops the resident once no hosting client has held
/// presence for the presence linger (an expired lease does not count, so a crashed client stops
/// keeping it alive). The stop runs on its own thread; the sweep is not held up.
pub(crate) fn tick(presence: &Presence) {
    let now = Instant::now();
    let mut inner = inner();
    settle(&mut inner, now);
    if inner.child.is_none() {
        inner.zero_hosting_since = None;
        return;
    }
    if presence.hosting_count(now) > 0 {
        inner.zero_hosting_since = None;
        return;
    }
    let since = *inner.zero_hosting_since.get_or_insert(now);
    if now.saturating_duration_since(since) < Duration::from_secs(presence.config().linger_seconds)
    {
        return;
    }
    inner.zero_hosting_since = None;
    inner.end = None;
    inner.note = Some("stopped: no hosting client is attached".to_owned());
    if let Some(child) = inner.child.take() {
        drop(inner);
        tracing::info!(
            event = "membrane_resident_stopped",
            reason = "no hosting client"
        );
        if let Err(error) = std::thread::Builder::new()
            .name(crate::host_identity::prefixed("membrane-host-stop"))
            .spawn(move || stop_child(child))
        {
            // The child is dropped with the failed closure: its pipe closes and it is reaped.
            tracing::warn!(event = "membrane_resident_stop_thread", %error);
        }
    }
}

/// The daemon is exiting: stop the resident it hosts. Blocks for up to [`STOP_GRACE`]. A daemon
/// killed outright never gets here; the pipe closes with the process and the child ends itself
/// (on Windows its kill-on-close job ends it at once).
pub(crate) fn shutdown() {
    let child = {
        let mut inner = inner();
        inner.end = None;
        inner.child.take()
    };
    if let Some(child) = child {
        stop_child(child);
    }
}

/// Who hosts the resident, for the binding status: this host's own id while it holds a live
/// child, `pulse` when the resident that is serving runs Pulse's installed copy, `other` when
/// another program's copy serves, and `none`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HostReport {
    pub host: String,
    pub resident_host_option: bool,
    pub note: Option<String>,
}

pub(crate) fn report() -> HostReport {
    let now = Instant::now();
    let (hosting, note) = {
        let mut inner = inner();
        settle(&mut inner, now);
        (inner.child.is_some(), inner.note.clone())
    };
    let roots = client::LocatorRoots::installed();
    let serving = roots
        .membrane_state
        .as_deref()
        .is_some_and(client::resident_is_fresh);
    let host = if hosting && serving {
        // The host's own id (`HostIdentity::new`), which is what its status readers expect.
        crate::host_identity::app().to_ascii_lowercase()
    } else if serving {
        let pulse = client::candidates(&roots)
            .first()
            .filter(|candidate| candidate.source == client::PayloadSource::Resident)
            .is_some_and(|candidate| {
                roots
                    .pulse_helpers
                    .iter()
                    .any(|helpers| candidate.binary.starts_with(helpers))
            });
        if pulse { "pulse" } else { "other" }.to_owned()
    } else {
        "none".to_owned()
    };
    HostReport {
        host,
        resident_host_option: crate::host_options::membrane_resident_host(),
        note,
    }
}

/// The host value a surface of this process shows (footer, headless output, stream event), or
/// `None` when this host does not take part: with `membrane_resident_host` off those surfaces
/// say nothing, as before. Read at most once every [`DISPLAY_MAX_AGE`], because a footer asks on
/// every frame and [`report`] reads a file.
///
/// Only the daemon knows that it is the host. A process without one (the inline host) reports
/// what it can see: `pulse` when the serving resident runs Pulse's copy, `other`, or `none`. A
/// client of a daemon asks the daemon instead (`GET /runtime/context/status`).
pub(crate) fn host_for_display() -> Option<String> {
    const DISPLAY_MAX_AGE: Duration = Duration::from_secs(5);
    static SHOWN: Mutex<Option<(Instant, String)>> = Mutex::new(None);
    if !crate::host_options::membrane_resident_host() {
        return None;
    }
    let mut shown = SHOWN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = Instant::now();
    if let Some((at, host)) = shown.as_ref() {
        if now.saturating_duration_since(*at) < DISPLAY_MAX_AGE {
            return Some(host.clone());
        }
    }
    let host = report().host;
    *shown = Some((now, host.clone()));
    Some(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed() -> StartFacts {
        StartFacts {
            option_on: true,
            daemon: true,
            hosting: false,
            starting: false,
            hosting_clients: 1,
            resident_fresh: false,
            since_last_start: None,
            since_death: None,
            task_already_restarted: false,
        }
    }

    #[test]
    fn a_resident_starts_only_when_every_rule_allows() {
        assert_eq!(decide(&allowed()), Ok(()));
        let cases = [
            (
                StartFacts {
                    option_on: false,
                    ..allowed()
                },
                NoStart::OptionOff,
            ),
            (
                StartFacts {
                    daemon: false,
                    ..allowed()
                },
                NoStart::NotADaemon,
            ),
            (
                StartFacts {
                    hosting: true,
                    ..allowed()
                },
                NoStart::AlreadyHosting,
            ),
            (
                StartFacts {
                    starting: true,
                    ..allowed()
                },
                NoStart::Starting,
            ),
            (
                StartFacts {
                    hosting_clients: 0,
                    ..allowed()
                },
                NoStart::NoHostingClient,
            ),
            (
                StartFacts {
                    resident_fresh: true,
                    ..allowed()
                },
                NoStart::ResidentServing,
            ),
        ];
        for (facts, expected) in cases {
            assert_eq!(decide(&facts), Err(expected));
        }
    }

    #[test]
    fn the_option_off_wins_over_everything() {
        let facts = StartFacts {
            option_on: false,
            hosting_clients: 5,
            ..allowed()
        };
        assert_eq!(decide(&facts), Err(NoStart::OptionOff));
        assert!(!crate::host_options::membrane_resident_host());
    }

    #[test]
    fn starts_are_spaced_and_a_task_restarts_a_dead_child_once() {
        let soon = Some(Duration::from_secs(5));
        let later = Some(Duration::from_secs(31));
        // Lost the race or failed to start a moment ago: no loop.
        assert_eq!(
            decide(&StartFacts {
                since_last_start: soon,
                ..allowed()
            }),
            Err(NoStart::TooSoon)
        );
        assert_eq!(
            decide(&StartFacts {
                since_last_start: later,
                ..allowed()
            }),
            Ok(())
        );
        // The child died: not within 30 s, then once per task.
        assert_eq!(
            decide(&StartFacts {
                since_last_start: later,
                since_death: soon,
                ..allowed()
            }),
            Err(NoStart::TooSoon)
        );
        assert_eq!(
            decide(&StartFacts {
                since_last_start: later,
                since_death: later,
                ..allowed()
            }),
            Ok(())
        );
        assert_eq!(
            decide(&StartFacts {
                since_last_start: later,
                since_death: later,
                task_already_restarted: true,
                ..allowed()
            }),
            Err(NoStart::TaskAlreadyRestarted)
        );
    }

    #[test]
    fn with_the_option_off_no_surface_shows_a_host() {
        assert_eq!(host_for_display(), None);
    }

    #[test]
    fn with_the_option_off_a_use_starts_nothing() {
        on_membrane_use("task-1");
        let inner = inner();
        assert!(inner.child.is_none());
        assert!(!inner.starting);
        assert!(inner.last_start.is_none());
    }
}
