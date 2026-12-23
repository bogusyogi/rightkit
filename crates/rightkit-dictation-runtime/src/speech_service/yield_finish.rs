//! What a host does before it gives the speech service up: a dictation in progress is finished
//! through the regular stop path first.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rightkit_speech_client::ERROR_HOST_HANDOFF;
use rightkit_transcript_library::delivery::TargetSnapshot;

use super::conn::Ctx;
use super::files::RecordGuard;
use super::TAKEOVER_WAIT;
use crate::runtime::{EngineRuntime, EngineState};

/// Longest the yielding host waits for a dictation to finish. The requester gives up after
/// [`TAKEOVER_WAIT`] (30 s); half of it leaves the other half for this host to notice the request
/// (`YIELD_POLL`, 1 s), flush and exit, and for the requester to take the released lease.
pub(super) const YIELD_FINISH_LIMIT: Duration = Duration::from_secs(TAKEOVER_WAIT.as_secs() / 2);
const FINISH_POLL: Duration = Duration::from_millis(50);

type ShellNotice = Box<dyn Fn(&str, Option<TargetSnapshot>) + Send + Sync>;

/// Tells this host's app that the engine stopped its recording. Unset for a headless host.
static SHELL_NOTICE: std::sync::OnceLock<ShellNotice> = std::sync::OnceLock::new();

pub(crate) fn on_yield_stop(notice: ShellNotice) {
    let _ = SHELL_NOTICE.set(notice);
}

#[derive(Debug, PartialEq, Eq)]
enum YieldDictation {
    /// No dictation was live.
    None,
    /// The dictation reached its end through finalize.
    Finished,
    /// It ended, but its terminal frame was not written in time.
    Unsent,
    /// It did not end in time and was cancelled; the app's draft row stays for recovery.
    Cancelled,
}

/// Refuse new recordings, then stop a live one as a cancel-to-history stop (full local transcript,
/// no cloud polish, no command, kept in history and not typed) and wait up to `limit` for the shell
/// notice, its end and its terminal frame.
fn finish_live_dictation(
    runtime: &Mutex<EngineRuntime>,
    limit: Duration,
    notice: impl FnOnce(&str, Option<TargetSnapshot>) + Send + 'static,
) -> YieldDictation {
    let (session_id, stopped_target) = {
        let mut r = runtime.lock();
        r.yielding = true;
        match r.state().clone() {
            EngineState::Recording { session_id } => {
                // Cannot fail: the state was read under this same lock.
                if let Err(error) = r.begin_stop(&session_id, false, true) {
                    tracing::warn!(event = "takeover_stop_failed", %error);
                }
                r.pending_takeover = true;
                let target = r.captured_stop_target();
                (session_id, Some(target))
            }
            // Already stopped; its finalize is running.
            EngineState::Transcribing { session_id } => (session_id, None),
            // Ended, but its terminal frame may still be on the way out.
            EngineState::Idle | EngineState::Error { .. } => match r.unsent_final.clone() {
                Some(session_id) => (session_id, None),
                None => return YieldDictation::None,
            },
        }
    };
    let deadline = Instant::now() + limit;
    if let Some(target) = stopped_target {
        // The notice is a pipe write that can block for good, so it gets its own thread.
        let (sent, done) = std::sync::mpsc::channel();
        let id = session_id.clone();
        let spawned = std::thread::Builder::new()
            .name("hr-yield-notice".into())
            .spawn(move || {
                notice(&id, target);
                let _ = sent.send(());
            });
        if let Err(error) = spawned {
            tracing::warn!(event = "takeover_notice_failed", %error);
        }
        // Keeps the notice ahead of the transcript whenever the pipe accepts it in time.
        let _ = done.recv_timeout(limit);
    }
    loop {
        let mut r = runtime.lock();
        let live = r.interaction_is_live(&session_id);
        if !live && r.unsent_final.as_deref() != Some(session_id.as_str()) {
            return YieldDictation::Finished;
        }
        if Instant::now() >= deadline {
            if !live {
                tracing::warn!(event = "takeover_final_unsent");
                return YieldDictation::Unsent;
            }
            r.cancel_traced(&session_id, "takeover", "host_takeover");
            tracing::warn!(event = "takeover_dictation_cancelled");
            return YieldDictation::Cancelled;
        }
        drop(r);
        std::thread::sleep(FINISH_POLL);
    }
}

/// Everything a yielding host does before it exits. Exit itself stays with the caller.
pub(super) fn yield_service(ctx: &Ctx, root: &Path, own_pid: u32, limit: Duration) {
    // The dictation goes first: file clients keep being served until the host really leaves, so
    // their wait for the next host is no longer than before.
    finish_live_dictation(&ctx.runtime, limit, move |session_id, target| {
        if let Some(notice) = SHELL_NOTICE.get() {
            notice(session_id, target);
        }
    });
    ctx.accepting.store(false, Ordering::SeqCst);
    let handle = ctx.runtime.lock().existing_worker_handle();
    if let Some(handle) = handle {
        handle.fail_all_file_jobs(ERROR_HOST_HANDOFF);
    }
    RecordGuard::new(root.to_path_buf(), own_pid).remove_now();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_speech_client::HostRole;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    fn recording(session_id: &str) -> Arc<Mutex<EngineRuntime>> {
        let mut runtime = EngineRuntime::new(std::path::PathBuf::from("."));
        assert!(runtime.begin_recording(session_id, None, None).is_ok());
        Arc::new(Mutex::new(runtime))
    }

    #[test]
    fn a_yielding_host_stops_a_live_recording_and_waits_for_its_end() {
        let runtime = recording("s1");
        let ctx = Ctx::new(runtime.clone(), HostRole::Prana);
        let root = std::env::temp_dir().join(format!("yield-finish-{}", std::process::id()));
        // Stands in for the worker and event pump: ends the session once it has been stopped.
        let finalize = std::thread::spawn({
            let runtime = runtime.clone();
            move || {
                let give_up = Instant::now() + Duration::from_secs(20);
                while Instant::now() < give_up {
                    {
                        let mut r = runtime.lock();
                        if matches!(r.state(), EngineState::Transcribing { .. }) {
                            let kept_local = r.pending_local_only;
                            r.state = EngineState::Idle;
                            return Some(kept_local);
                        }
                    }
                    std::thread::sleep(FINISH_POLL);
                }
                None
            }
        });
        yield_service(&ctx, &root, std::process::id(), Duration::from_secs(30));
        // The recording was stopped, to history, before the host finished yielding.
        assert_eq!(runtime.lock().state(), &EngineState::Idle);
        assert_eq!(finalize.join().ok().flatten(), Some(true));
        assert!(!ctx.accepting.load(Ordering::SeqCst));
        assert!(runtime.lock().begin_recording("s2", None, None).is_err());
    }

    #[test]
    fn a_dictation_that_does_not_end_in_time_is_cancelled() {
        let runtime = recording("s1");
        let told = Arc::new(Mutex::new(Vec::new()));
        let heard = told.clone();
        let outcome = finish_live_dictation(&runtime, Duration::from_secs(1), move |id, _| {
            heard.lock().push(id.to_string())
        });
        assert_eq!(outcome, YieldDictation::Cancelled);
        assert_eq!(*told.lock(), ["s1"]);
        assert_eq!(runtime.lock().state(), &EngineState::Idle);
    }

    /// Stands in for the event pump once the takeover has stopped `s1`: the real finalize, then
    /// `write` for the terminal frame.
    fn finalize_when_stopped(
        runtime: &Arc<Mutex<EngineRuntime>>,
        text: &str,
        standalone_action: Option<rightkit_voice_commands::command::CommandAction>,
        write: impl FnOnce(),
    ) -> crate::runtime::FinalizeOutcome {
        let give_up = Instant::now() + Duration::from_secs(20);
        while !matches!(runtime.lock().state(), EngineState::Transcribing { .. }) {
            assert!(
                Instant::now() < give_up,
                "the takeover never stopped the recording"
            );
            std::thread::sleep(FINISH_POLL);
        }
        let outcome = crate::runtime::finalize_unlocked_typed(
            runtime,
            "s1",
            Ok(crate::worker::FinalTranscript {
                text: text.to_string(),
                tokens: Vec::new(),
                stop_evidence: crate::worker::StopEvidence::Manual,
                addressed: false,
            }),
            None,
            None,
            standalone_action,
        );
        write();
        runtime.lock().unsent_final = None;
        outcome.expect("finalize")
    }

    fn take_over(runtime: &Arc<Mutex<EngineRuntime>>) -> std::thread::JoinHandle<YieldDictation> {
        let runtime = runtime.clone();
        std::thread::spawn(move || {
            finish_live_dictation(&runtime, Duration::from_secs(30), |_, _| {})
        })
    }

    #[test]
    fn a_command_during_a_takeover_is_saved_and_not_run() {
        let runtime = recording("s1");
        let yielding = take_over(&runtime);
        // A command the worker auto-fired. This one reaches no keyboard if the gate is missing.
        let command = rightkit_voice_commands::command::CommandAction::LastPasteTransform {
            transform: "uppercase".to_string(),
        };
        let outcome = finalize_when_stopped(&runtime, "uppercase that", Some(command), || {});
        assert!(matches!(
            outcome,
            crate::runtime::FinalizeOutcome::Transcript {
                cancelled: true,
                send_enter: false,
                ..
            }
        ));
        assert_eq!(yielding.join().ok(), Some(YieldDictation::Finished));
    }

    #[test]
    fn the_terminal_frame_is_written_before_the_host_finishes_yielding() {
        let runtime = recording("s1");
        let written = Arc::new(AtomicBool::new(false));
        let yielding = std::thread::spawn({
            let runtime = runtime.clone();
            let written = written.clone();
            move || {
                finish_live_dictation(&runtime, Duration::from_secs(30), |_, _| {});
                written.load(Ordering::SeqCst)
            }
        });
        finalize_when_stopped(&runtime, "hello there", None, || {
            // A slow pipe: the session is already idle while the frame is still going out.
            std::thread::sleep(Duration::from_millis(500));
            written.store(true, Ordering::SeqCst);
        });
        assert_eq!(yielding.join().ok(), Some(true));
    }

    #[test]
    fn a_stuck_shell_notice_does_not_exceed_the_limit() {
        let runtime = recording("s1");
        let (release, stuck) = std::sync::mpsc::channel::<()>();
        let started = Instant::now();
        let outcome = finish_live_dictation(&runtime, Duration::from_secs(1), move |_, _| {
            let _ = stuck.recv_timeout(Duration::from_secs(20));
        });
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(outcome, YieldDictation::Cancelled);
        drop(release);
    }

    #[test]
    fn an_idle_host_yields_at_once_and_tells_no_one() {
        let runtime = Mutex::new(EngineRuntime::new(std::path::PathBuf::from(".")));
        let outcome = finish_live_dictation(&runtime, YIELD_FINISH_LIMIT, |_, _| {
            panic!("no recording to report")
        });
        assert_eq!(outcome, YieldDictation::None);
    }
}
