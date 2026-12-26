use super::*;
use rightkit_ingest_protocol::{
    err_response, event_frame, ok_response, EngineError, ENGINE_CONTRACT_VERSION,
    ENGINE_FRAME_LIMIT,
};
use rightkit_sidecar::{
    read_json_line_or_oversized, write_json_line, write_json_line_flush, FrameError, Incoming,
    ReadLimits,
};

/// Bound on both directions of the stdio transport; the shell supervisor reads
/// with the same limit (`ENGINE_FRAME_LIMIT`).
const MAX_FRAME_BYTES: usize = ENGINE_FRAME_LIMIT;

/// How long the engine waits for its tools to leave before it kills them. Shorter than the shell's
/// own wait at quit (1.5 s, `SHUTDOWN_GRACE` in `rightkit-ingest-tauri`): after that the shell ends
/// this process, and a tool that ignored the stop would be left running.
const PARENT_GONE_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

/// The parent (the shell) is gone or quitting: end the tools this engine started, so they
/// do not outlive the app. Jobs they belonged to stay recoverable
/// (`Shared::finish`). A killed app closes stdin and stdout together, so the request loop and
/// an answering thread can both come here: the later one waits until the tools are gone, and
/// neither ends the process before that.
fn terminate_tools_for_parent_gone(engine: Option<&Engine>) {
    static ENDING: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let _ending = ENDING.lock();
    // Gate first, so a tool failing because we end it pauses its job instead of failing it.
    if let Some(eng) = engine {
        eng.queue.lock().begin_shutdown();
    }
    let options =
        rightkit_child_process::TerminationOptions::default().with_grace(PARENT_GONE_GRACE);
    let report = rightkit_child_process::terminate_all_owned(options);
    if !report.failed.is_empty() {
        let _ = writeln!(
            io::stderr(),
            "[{}] {} tool run(s) could not be stopped after the parent-gone grace",
            rightkit_ingest_protocol::host::host().engine_name,
            report.failed.len()
        );
    }
}

/// The answer to a request could not be written: nobody reads this engine any more. End its
/// tools, then leave.
pub(super) fn leave_unheard(engine: &Engine, error: &io::Error) -> ! {
    terminate_tools_for_parent_gone(Some(engine));
    // Not `eprintln!`: it panics when the shell that read stderr is gone too.
    let _ = writeln!(
        io::stderr(),
        "[{}] write Response failed: {error}",
        rightkit_ingest_protocol::host::host().engine_name
    );
    std::process::exit(6);
}

/// Replace a response whose encoded line would exceed the frame limit with a
/// coded error for the same request id. Oversize replies are refused, not sent.
pub(super) fn bounded_reply(frame: Frame) -> Frame {
    bounded_reply_with(frame, MAX_FRAME_BYTES)
}

fn bounded_reply_with(frame: Frame, limit: usize) -> Frame {
    let Frame::Response { id, .. } = &frame else {
        return frame;
    };
    let id = *id;
    let mut probe: Vec<u8> = Vec::new();
    match write_json_line(&mut probe, &frame, limit) {
        Err(FrameError::TooLarge { limit }) => {
            eprintln!(
                "[{}] reply {id} over {limit} bytes; sent coded error",
                rightkit_ingest_protocol::host::host().engine_name
            );
            err_response(
                id,
                EngineError::new(
                    "reply_too_large",
                    format!("reply exceeds the {limit}-byte line limit; request a smaller page"),
                ),
            )
        }
        _ => frame,
    }
}

/// Largest input buffer kept between frames; a bigger one is freed after the wipe.
const FRAME_BUFFER_KEEP: usize = 1024 * 1024;

/// Zero the whole allocation of the reused input buffer. A frame can carry a
/// credential (`SecretValue`), and the framing crate only `clear()`s the buffer,
/// leaving the bytes in place until the next frame overwrites them.
fn scrub_frame_buffer(buf: &mut Vec<u8>) {
    let capacity = buf.capacity();
    buf.resize(capacity, 0);
    buf.fill(0);
    buf.clear();
    if capacity > FRAME_BUFFER_KEEP {
        *buf = Vec::new();
    }
}

pub(super) fn run_stdio_mode() {
    let stdin = io::stdin();
    let mut stdin = stdin.lock();
    // Don't hold the stdout lock on the main loop: the drainer thread also
    // writes to stdout. Each `write_frame_stdout` call takes a short-lived lock,
    // which keeps the two writers serialized without a guard held across a
    // blocking stdin read (that design deadlocked against the drainer).

    // Boot: emit `hello` before any blocking read.
    let hello = Frame::Hello {
        engine: rightkit_ingest_protocol::host::host().engine_name.into(),
        version: rightkit_ingest_protocol::host::host().engine_version.into(),
        contract_version: ENGINE_CONTRACT_VERSION,
    };
    if let Err(e) = write_frame_stdout(&hello) {
        eprintln!(
            "[{}] write hello failed: {e}",
            rightkit_ingest_protocol::host::host().engine_name
        );
        std::process::exit(2);
    }

    // The engine is constructed lazily on the `init` request. Snapshot requests
    // that arrive first are answered with a structured `not_initialized` error
    // rather than crashing.
    let engine: parking_lot::Mutex<Option<Arc<Engine>>> = parking_lot::Mutex::new(None);

    let mut buf: Vec<u8> = Vec::with_capacity(64 * 1024);
    loop {
        let read = read_json_line_or_oversized::<_, Frame>(
            &mut stdin,
            &mut buf,
            MAX_FRAME_BYTES,
            ReadLimits::default(),
        );
        // Wipe on every outcome (frame, parse error, oversize) before anything else runs.
        scrub_frame_buffer(&mut buf);
        let frame = match read {
            Ok(Some(Incoming::Frame(frame))) => frame,
            Ok(Some(Incoming::Oversized(over))) => {
                eprintln!(
                    "[{}] dropped stdin frame over {} bytes",
                    rightkit_ingest_protocol::host::host().engine_name,
                    over.limit
                );
                // Answer the call the frame belonged to so it does not wait out its timeout.
                if let Some(id) = over.id() {
                    let _ = write_frame_stdout(&err_response(
                        id,
                        EngineError::new(
                            "request_too_large",
                            rightkit_ingest_protocol::host::host()
                                .text
                                .engine
                                .request_too_large,
                        ),
                    ));
                }
                continue;
            }
            Ok(None) => {
                terminate_tools_for_parent_gone(engine.lock().clone().as_deref());
                emit_bye_stdout("stdin closed");
                return;
            }
            Err(FrameError::Json(e)) => {
                eprintln!(
                    "[{}] frame parse failed: {e}",
                    rightkit_ingest_protocol::host::host().engine_name
                );
                continue;
            }
            Err(e) => {
                eprintln!(
                    "[{}] stdin read failed: {e}",
                    rightkit_ingest_protocol::host::host().engine_name
                );
                terminate_tools_for_parent_gone(engine.lock().clone().as_deref());
                emit_bye_stdout(&format!("stdin read failed: {e}"));
                std::process::exit(3);
            }
        };

        let Frame::Request {
            id, method, params, ..
        } = frame
        else {
            eprintln!(
                "[{}] unexpected shell->engine frame ignored",
                rightkit_ingest_protocol::host::host().engine_name
            );
            continue;
        };
        let method = match EngineRequest::from_call(&method, params) {
            Ok(method) => method,
            Err(e) => {
                let _ = write_frame_stdout(&err_response(
                    id,
                    EngineError::new("bad_request", format!("cannot decode request: {e}")),
                ));
                continue;
            }
        };

        // Snapshot requests: Init builds the engine, the others replace its snapshots.
        match method {
            EngineRequest::Init(init) => {
                let rightkit_ingest_protocol::InitPayload {
                    settings,
                    paths,
                    entitlements,
                    auth,
                } = *init;
                if engine.lock().is_some() {
                    eprintln!(
                        "[{}] ignoring duplicate Init",
                        rightkit_ingest_protocol::host::host().engine_name
                    );
                    let _ = write_frame_stdout(&ok_response(id, serde_json::json!({})));
                    continue;
                }
                let eng = match Engine::new(settings, paths.clone(), auth, entitlements.clone()) {
                    Ok(e) => e,
                    Err(e) => {
                        eprintln!(
                            "[{}] engine init failed: {e}",
                            rightkit_ingest_protocol::host::host().engine_name
                        );
                        let _ = write_frame_stdout(&err_response(
                            id,
                            EngineError::new("init_failed", e.to_string()),
                        ));
                        emit_bye_stdout(&format!("engine init failed: {e}"));
                        std::process::exit(4);
                    }
                };

                // Apply the entitlements the shell sent on Init, BEFORE answering,
                // so any later request reads the correct tier.
                eng.apply_entitlements(entitlements);

                // The drainer forwards every `EngineEvent` from the broadcast
                // channel to stdout as an unsolicited `event` frame; the main
                // thread writes responses. Each write takes the stdout lock
                // briefly, so the two never interleave a line.
                if let Err(e) = spawn_event_drainer(eng.clone()) {
                    eprintln!(
                        "[{}] event drainer not started: {e}",
                        rightkit_ingest_protocol::host::host().engine_name
                    );
                    std::process::exit(4);
                }
                let recovery_engine = eng.clone();

                *engine.lock() = Some(eng);

                if let Err(e) = write_frame_stdout(&ok_response(id, serde_json::json!({}))) {
                    eprintln!(
                        "[{}] write Init response failed: {e}",
                        rightkit_ingest_protocol::host::host().engine_name
                    );
                    std::process::exit(5);
                }
                spawn_recovery_timer(recovery_engine);
            }
            EngineRequest::SetSettings(s) => {
                let eng = engine.lock().clone();
                let reply = match eng {
                    None => not_initialized(id),
                    // The queue swaps (and merges the library) first; a refused change
                    // leaves both the queue's and the engine's settings as they were.
                    Some(eng) => match eng.queue.lock().set_settings(s.clone()) {
                        Ok(()) => {
                            *eng.settings.lock() = s;
                            ok_response(id, serde_json::json!({}))
                        }
                        Err(message) => {
                            err_response(id, EngineError::new("settings_rejected", message))
                        }
                    },
                };
                let _ = write_frame_stdout(&reply);
            }
            EngineRequest::ReplaceEntitlements(e) => {
                let reply = with_engine(&engine, id, |eng| eng.apply_entitlements(e));
                let _ = write_frame_stdout(&reply);
            }
            EngineRequest::ReplaceAuthState(a) => {
                let reply = with_engine(&engine, id, |eng| {
                    *eng.auth.lock() = a.clone();
                    eng.queue.lock().set_auth(a);
                });
                let _ = write_frame_stdout(&reply);
            }
            method => {
                let eng = engine.lock().clone();
                let Some(eng) = eng else {
                    // Pre-init request: a structured error, so the shell can
                    // surface "engine not initialized" rather than panic.
                    let _ = write_frame_stdout(&not_initialized(id));
                    continue;
                };

                if matches!(method, EngineRequest::Shutdown) {
                    // Before the answer: the shell stops waiting once it has it, and its own
                    // kill does not reach the tools, which lead their own process groups.
                    terminate_tools_for_parent_gone(Some(&eng));
                    let _ = write_frame_stdout(&ok_response(id, serde_json::json!({})));
                    emit_bye_stdout("shutdown requested");
                    return;
                }

                // Model-store requests can run for minutes: answer them from
                // their own thread so this loop keeps serving frames.
                if is_model_request(&method) {
                    spawn_model_request(&eng, id, method);
                    continue;
                }

                // Profile listings drive a browser for up to a minute: same
                // treatment, so Health and cancel keep being served.
                if super::main_requests::is_profile_request(&method) {
                    super::main_requests::spawn_profile_request(&eng, id, method);
                    continue;
                }

                // Probe requests (Doctor) time several external tools in turn;
                // they run off the loop so a slow probe never blocks CancelJob (#235).
                if super::main_requests::is_probe_request(&method) {
                    super::main_requests::spawn_probe_request(&eng, id, method);
                    continue;
                }

                // The queue worker is on its own thread; its events flow through
                // the broadcast channel and out the drainer thread. This thread
                // only writes the response.
                // Recovered jobs resume at the first snapshot read (#176).
                if matches!(method, EngineRequest::GetSnapshot) {
                    eng.queue.lock().resume_recovered();
                }
                let response = bounded_reply(handle_request(&eng, id, method));
                if let Err(e) = write_frame_stdout(&response) {
                    leave_unheard(&eng, &e);
                }
            }
        }
    }
}

fn not_initialized(id: u64) -> Frame {
    err_response(
        id,
        EngineError::new("not_initialized", "engine received a Request before Init"),
    )
}

/// Run `apply` on the engine when `Init` has built it and answer `{}`; answer
/// `not_initialized` when it has not.
fn with_engine(
    engine: &parking_lot::Mutex<Option<Arc<Engine>>>,
    id: u64,
    apply: impl FnOnce(&Arc<Engine>),
) -> Frame {
    let eng = engine.lock().clone();
    match eng {
        Some(eng) => {
            apply(&eng);
            ok_response(id, serde_json::json!({}))
        }
        None => not_initialized(id),
    }
}

/// Recovered jobs resume this long after Init when no snapshot read came
/// first (#176).
const RECOVERY_RESUME_AFTER_READY: std::time::Duration = std::time::Duration::from_secs(3);

/// Resume recovered jobs after `RECOVERY_RESUME_AFTER_READY`. If the thread
/// cannot start, resume at once so the jobs are never stranded.
fn spawn_recovery_timer(eng: Arc<Engine>) {
    let fallback = eng.clone();
    let spawned = thread::Builder::new()
        .name("ingest-engine-resume".into())
        .spawn(move || {
            thread::park_timeout(RECOVERY_RESUME_AFTER_READY);
            eng.queue.lock().resume_recovered();
        });
    if let Err(e) = spawned {
        eprintln!(
            "[{}] recovery timer not started: {e}",
            rightkit_ingest_protocol::host::host().engine_name
        );
        fallback.queue.lock().resume_recovered();
    }
}

/// Spawn a background thread that drains `EngineEvent`s from the engine's
/// broadcast channel and writes them to stdout as unsolicited `event` frames.
/// Used to forward events generated AFTER a Response was written: without
/// this, a `SubmitJobs` that completes between Response write and the next
/// Request loop would lose its `Detecting` and `Error` events.
///
/// ### Lock-avoidance invariant
/// The drainer takes a SHORT-LIVED `stdout.lock()` per write via
/// `write_frame_stdout`. The main thread also takes short-lived locks per
/// write. The earlier design held a long-lived `MutexGuard` on the main
/// thread's `stdout`, which deadlocked against the drainer's
/// `io::stdout().lock()` call once the main thread was blocked on stdin
/// reads. `io::Stdout` is process-global and its `lock()` is fair; do not
/// hold it across blocking I/O.
fn spawn_event_drainer(eng: Arc<Engine>) -> std::io::Result<thread::JoinHandle<()>> {
    // Use a fresh resubscribe so the anchor receiver in `drainer_rx` stays
    // alive (keeps `receiver_count >= 1` for the worker's `sender.send`
    // calls). Without >=1 receiver, Tokio's broadcast channel drops values.
    let rx = eng.drainer_rx.resubscribe();
    thread::Builder::new()
        .name("ingest-engine-event-drainer".into())
        .spawn(move || {
            let mut rx = rx;
            // Drain any buffered events first so we don't block on
            // `blocking_recv` while events from worker init are queued.
            drain_buffered(&mut rx);
            loop {
                match rx.blocking_recv() {
                    Ok(ev) => {
                        if write_frame_stdout(&event_frame(None, &ev)).is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        note_lagged_events(skipped);
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
}

fn drain_buffered(
    rx: &mut tokio::sync::broadcast::Receiver<rightkit_ingest_protocol::EngineEvent>,
) {
    loop {
        match rx.try_recv() {
            Ok(ev) => {
                if write_frame_stdout(&event_frame(None, &ev)).is_err() {
                    return;
                }
            }
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => return,
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(skipped)) => {
                note_lagged_events(skipped);
                continue;
            }
            Err(tokio::sync::broadcast::error::TryRecvError::Closed) => return,
        }
    }
}

/// Records events the broadcast ring dropped because a receiver fell more than
/// `EVENT_BROADCAST_CAPACITY` behind. The shell recovers the lost state from a
/// `GetSnapshot` replay; this line makes the drop visible in engine output.
fn note_lagged_events(skipped: u64) {
    eprintln!(
        "{}",
        serde_json::json!({
            "event": "diagnostic",
            "code": "event_broadcast_lagged",
            "skipped": skipped,
            "capacity": EVENT_BROADCAST_CAPACITY,
        })
    );
}

fn write_frame<W: Write>(w: &mut W, frame: &Frame) -> io::Result<()> {
    write_json_line_flush(w, frame, MAX_FRAME_BYTES).map_err(io::Error::other)
}

/// Convenience: take a short-lived lock on stdout, write a frame, release.
/// This is what every writer in `main` uses; it guarantees the main thread
/// and the drainer thread are serialized on the stdout lock without holding
/// a long-lived guard that would deadlock the writer/drainer cross-call.
pub(super) fn write_frame_stdout(frame: &Frame) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    write_frame(&mut stdout, frame)
}

pub(super) fn emit_bye_stdout(reason: &str) {
    let frame = Frame::Bye {
        reason: reason.into(),
    };
    let _ = write_frame_stdout(&frame);
}

#[cfg(test)]
mod tests;
