//! The life of a resident host under a supervisor: the supervisor's secret, the single-instance
//! claim, the stop sources, the host, its heartbeat record, readiness, the drain and the ordered
//! stop. What the host serves and starts is the application's ([`ResidentApp`]).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::contract::{Handler, MethodTable};
use crate::heartbeat::HeartbeatStopped;
use crate::inflight::{Inflight, StallWatch};
use crate::resident_events::{label, ResidentLog};
use crate::server::{elapsed_ms, now_ms, EventFn};
use crate::single_instance::Claim;
use crate::stop::{stop_on_signals, stop_on_stdin_close, StopCause, StopSource};
use crate::ticker::{
    remove_heartbeat_if_ours, spawn_heartbeat_named, spawn_heartbeat_on_deadlines, HeartbeatOptions,
};
use crate::{
    host_with_options, CallContext, HostError, HostOptions, Hosted, PrivateSecret, ServiceConfig,
    ServiceError, Suite, ENGINE_SHUTTING_DOWN, ENGINE_STARTING,
};

/// The requests that should answer at once; the oldest one is what a stall reports.
pub static QUICK_INFLIGHT: Inflight = Inflight::new();

/// An application's numbers and names for its resident host.
pub struct ResidentSpec {
    pub service: &'static str,
    pub role: &'static str,
    pub rank: u8,
    pub version: &'static str,
    /// The program name printed with a refusal to start.
    pub program: &'static str,
    /// How the refusal calls the host that already serves.
    pub host_name: &'static str,
    pub exit_taken: i32,
    pub exit_unavailable: i32,
    pub exit_usage: i32,
    pub drain: Duration,
    pub drain_parent_gone: Duration,
    pub slow_stage_ms: u64,
    pub response_flush: Duration,
    pub takeover_timeout: Duration,
    /// How long a Windows console close holds the process for the ordered stop.
    pub console_hold: Duration,
    pub stall_after: Duration,
    pub stall_thread: &'static str,
}

/// What the request handler and the run loop share.
pub struct ResidentSignals {
    stop: StopSource,
    shutdown_asked: AtomicBool,
    ready: AtomicBool,
    closing: AtomicBool,
}

impl ResidentSignals {
    fn new(stop: StopSource) -> Self {
        Self {
            stop,
            shutdown_asked: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            closing: AtomicBool::new(false),
        }
    }

    pub fn stop(&self) -> &StopSource {
        &self.stop
    }

    pub fn ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }

    /// What a doctor reports as `ready` and `reason`: ready once the host is and no request has
    /// stalled. `stalled` is the host's sentence for the stall.
    pub fn health(&self, stalled: Option<String>) -> (bool, Option<String>) {
        (self.ready() && stalled.is_none(), stalled)
    }

    /// A caller's `shutdown` request: logged, passed to `note` and obeyed.
    pub fn shutdown_requested(
        &self,
        cx: &CallContext,
        log: &dyn ResidentLog,
        note: impl FnOnce(&str),
    ) {
        log.info(
            "resident.shutdown.requested",
            json!({ "conn": cx.conn_id(), "app": cx.app() }),
        );
        note(&label(cx.app()));
        self.shutdown_asked.store(true, Ordering::SeqCst);
        self.stop.trigger(StopCause::Requested);
    }

    /// Refuses while stopping, and everything but `exempt` until the host is ready.
    ///
    /// # Errors
    ///
    /// A retryable `engine_shutting_down` or `engine_starting`.
    pub fn serving_gate(
        &self,
        method: &str,
        exempt: &str,
        product: &str,
    ) -> Result<(), ServiceError> {
        if self.closing.load(Ordering::SeqCst) {
            return Err(ServiceError::retryable(
                ENGINE_SHUTTING_DOWN,
                format!("{product} is shutting down"),
            ));
        }
        if method != exempt && !self.ready() {
            return Err(ServiceError::retryable(
                ENGINE_STARTING,
                format!("{product} is starting"),
            ));
        }
        Ok(())
    }
}

/// What the application serves.
pub struct ResidentService {
    pub handler: Arc<dyn Handler>,
    pub methods: MethodTable,
    pub on_event: EventFn,
}

/// Reads the application's own fields of the heartbeat record's state.
pub type StateFields = Box<dyn Fn() -> Vec<(&'static str, Value)> + Send>;

/// Tells the heartbeat that a field of its record changed.
pub type StateChanged = Arc<dyn Fn() + Send + Sync>;

/// How long until a request in flight turns the record stalled; one poll while one already is.
fn stall_due_in(oldest: Option<Duration>, after: Duration, poll: Duration) -> Option<Duration> {
    oldest.map(|age| {
        after
            .checked_sub(age)
            .filter(|left| !left.is_zero())
            .unwrap_or(poll)
    })
}

/// The application's side of [`run_resident`], in the order it is asked.
pub trait ResidentApp {
    fn log(&self) -> &'static dyn ResidentLog;
    fn always_on(&self) -> bool;
    /// The single-instance claim, and why when it is not owned.
    fn claim(&mut self) -> (Claim, String);
    /// The claim is owned.
    fn claimed(&mut self);
    fn suite(&mut self) -> Result<Suite, String>;
    fn build(&mut self, signals: Arc<ResidentSignals>) -> ResidentService;
    /// Where the heartbeat record goes.
    fn record_path(&mut self) -> Option<PathBuf>;
    /// Extra fields of the heartbeat record's state.
    fn state_fields(&self) -> StateFields;
    /// An application that calls `changed` after every change of its state fields returns true,
    /// and the heartbeat then sleeps to its next deadline instead of reading the state each second.
    fn state_changes(&mut self, _changed: StateChanged) -> bool {
        false
    }
    fn start_services(&mut self);
    /// Started after the services and outside their timing.
    fn start_monitors(&mut self, hosted: &Arc<Hosted>);
    /// The host has just become ready.
    fn became_ready(&mut self);
    /// `resident.ready` has been logged.
    fn after_ready(&mut self);
    /// New requests are already refused.
    fn begin_stop(&mut self);
    /// The requests have drained or `remaining` is what is left of the drain.
    fn finish_drain(&mut self, remaining: Duration);
    /// Stopped before the host is.
    fn stop_children(&mut self);
    /// The heartbeat has ended with the host: how its thread ended and whether the record went.
    fn heartbeat_stopped(&mut self, stopped: HeartbeatStopped);
}

fn record_state(
    spec: &ResidentSpec,
    watch: &StallWatch,
    log: &'static dyn ResidentLog,
    ready: bool,
    endpoint: &str,
    started_ms: u64,
    fields: Vec<(&'static str, Value)>,
) -> Value {
    let stalled = watch.check(&QUICK_INFLIGHT, spec.stall_thread, log);
    let phase = if stalled.is_some() {
        "stalled"
    } else if ready {
        "ready"
    } else {
        "starting"
    };
    let mut state = json!({
        "service": spec.service,
        "endpoint": endpoint,
        "version": spec.version,
        "startedMs": started_ms,
        "phase": phase,
        "stalledMs": stalled.as_ref().map(|(age_ms, _)| *age_ms),
        "stalledMethod": stalled.map(|(_, method)| method),
    });
    if let Some(object) = state.as_object_mut() {
        for (name, value) in fields {
            object.insert(name.into(), value);
        }
    }
    state
}

/// Run the resident host until it is told to stop; the process's exit code.
pub fn run_resident<A: ResidentApp>(spec: &'static ResidentSpec, app: &mut A) -> i32 {
    let log = app.log();
    let program = spec.program;
    let slow_stage = |stage: &'static str, took_ms: u64| {
        if took_ms >= spec.slow_stage_ms {
            log.warn(
                "resident.start.slow",
                json!({ "stage": stage, "took_ms": took_ms }),
            );
        }
    };
    let started_ms = now_ms();
    let boot = Instant::now();
    log.info(
        "resident.start",
        json!({
            "pid": std::process::id(),
            "version": spec.version,
            "os": std::env::consts::OS,
            "always_on": app.always_on(),
        }),
    );

    if let Err(error) = PrivateSecret::read_from_stdin() {
        eprintln!(
            "{program} --resident-engine: not started: no supervisor ({error}); run `{program} --resident`"
        );
        log.warn(
            "resident.refused",
            json!({ "reason": "no supervisor", "error": error.to_string() }),
        );
        return spec.exit_usage;
    }

    let (claim, why) = app.claim();
    let claim_ms = elapsed_ms(boot);
    slow_stage("claim", claim_ms);
    if claim != Claim::Owned {
        eprintln!("{program} --resident: not started: {why}");
        log.warn(
            "resident.refused",
            json!({ "claim": format!("{claim:?}"), "reason": why }),
        );
        return if claim == Claim::Taken {
            spec.exit_taken
        } else {
            spec.exit_unavailable
        };
    }

    app.claimed();

    #[cfg(windows)]
    rightkit_sys::console::free_console();

    let stop = StopSource::new();
    let stop_token = stop.token();
    crate::stop::set_console_hold(spec.console_hold);
    if let Err(error) = stop_on_signals(&stop) {
        log.warn(
            "resident.signals_failed",
            json!({ "error": error.to_string() }),
        );
    }
    let stdin = stop_on_stdin_close(&stop);

    let suite = match app.suite() {
        Ok(suite) => suite,
        Err(error) => {
            eprintln!("{program} --resident: no per-user service root: {error}");
            log.error("resident.refused", json!({ "reason": error }));
            return spec.exit_unavailable;
        }
    };
    let signals = Arc::new(ResidentSignals::new(stop.clone()));
    let service = app.build(signals.clone());
    let mut config = ServiceConfig::new(
        spec.service,
        spec.role,
        spec.rank,
        spec.version,
        Default::default(),
    )
    .with_methods(&service.methods);
    config.takeover_timeout = spec.takeover_timeout;
    config.on_event = Some(service.on_event);
    let hosted = match host_with_options(&suite, config, service.handler, HostOptions::default()) {
        Ok(hosted) => hosted,
        Err(HostError::Held(record)) => {
            eprintln!(
                "{program} --resident: not started: another {} already serves this user (pid {})",
                spec.host_name, record.pid
            );
            log.warn(
                "resident.refused",
                json!({ "reason": "service held", "holder_pid": record.pid }),
            );
            return spec.exit_taken;
        }
        Err(error) => {
            eprintln!("{program} --resident: could not serve the local endpoint: {error}");
            log.error("resident.refused", json!({ "reason": error.to_string() }));
            return spec.exit_unavailable;
        }
    };
    let endpoint = hosted.record().endpoint.clone();
    let host_ms = elapsed_ms(boot);
    slow_stage("host", host_ms.saturating_sub(claim_ms));

    let record_path = app.record_path();
    let heartbeat_stop = StopSource::new();
    let on_deadlines = {
        let beat = heartbeat_stop.clone();
        app.state_changes(Arc::new(move || beat.nudge()))
    };
    let heartbeat = record_path.as_ref().and_then(|path| {
        let (signals, endpoint) = (signals.clone(), endpoint.clone());
        let fields = app.state_fields();
        let watch = StallWatch::new(spec.stall_after);
        let state = move || {
            record_state(
                spec,
                &watch,
                log,
                signals.ready(),
                &endpoint,
                started_ms,
                fields(),
            )
        };
        let failed = move |error: &std::io::Error| {
            log.warn(
                "resident.record_failed",
                json!({ "error": error.to_string() }),
            )
        };
        let options = HeartbeatOptions::default();
        let spawned = if on_deadlines {
            spawn_heartbeat_on_deadlines(
                "resident-heartbeat",
                path.clone(),
                options,
                heartbeat_stop.token(),
                state,
                move || {
                    let oldest = QUICK_INFLIGHT
                        .oldest()
                        .map(|(age_ms, _)| Duration::from_millis(age_ms));
                    stall_due_in(oldest, spec.stall_after, options.poll)
                },
                failed,
            )
        } else {
            spawn_heartbeat_named(
                "resident-heartbeat",
                path.clone(),
                options,
                heartbeat_stop.token(),
                state,
                failed,
            )
        };
        spawned
            .map_err(|error| {
                log.warn(
                    "resident.heartbeat_failed",
                    json!({ "error": error.to_string() }),
                )
            })
            .ok()
    });
    let services_from = elapsed_ms(boot);
    app.start_services();
    let services_ms = elapsed_ms(boot).saturating_sub(services_from);
    slow_stage("services", services_ms);
    let hosted = Arc::new(hosted);
    app.start_monitors(&hosted);
    signals.ready.store(true, Ordering::SeqCst);
    heartbeat_stop.nudge();
    app.became_ready();
    log.info(
        "resident.ready",
        json!({
            "pid": std::process::id(),
            "version": spec.version,
            "endpoint_kind": if cfg!(windows) { "pipe" } else { "socket" },
            "startup_ms": now_ms().saturating_sub(started_ms),
            "claim_ms": claim_ms,
            "host_ms": host_ms.saturating_sub(claim_ms),
            "services_ms": services_ms,
        }),
    );
    app.after_ready();

    let cause = loop {
        if let Some(cause) = stop_token.wait(Duration::from_secs(3600)) {
            break cause;
        }
    };
    // The watcher ends at the end of stdin, so a parent that goes after another cause counts too.
    let parent_gone = || cause == StopCause::StdinClosed || stdin.is_finished();
    let reason = match cause {
        StopCause::Interrupt => "interrupt",
        StopCause::Terminate => "terminate",
        _ if signals.shutdown_asked.load(Ordering::SeqCst) => "shutdown request",
        _ if parent_gone() => "supervisor exited",
        _ => "handoff to a higher-ranked host",
    };

    signals.closing.store(true, Ordering::SeqCst);
    app.begin_stop();
    let drain = if parent_gone() {
        spec.drain.min(spec.drain_parent_gone)
    } else {
        spec.drain
    };
    let stop_began = Instant::now();
    log.info(
        "resident.stopping",
        json!({ "reason": reason, "inflight": hosted.inflight(), "drain_s": drain.as_secs() }),
    );
    let until = Instant::now() + drain;
    while hosted.inflight() > 0 && Instant::now() < until {
        rightkit_wait::named("resident run pause").settle(Duration::from_millis(20));
    }
    app.finish_drain(until.saturating_duration_since(Instant::now()));
    let left = hosted.inflight();
    let drained_ms = elapsed_ms(stop_began);
    if reason == "shutdown request" {
        rightkit_wait::named("resident run pause").settle(spec.response_flush);
    }
    app.stop_children();
    hosted.shutdown();
    heartbeat_stop.trigger(StopCause::Requested);
    app.heartbeat_stopped(HeartbeatStopped {
        thread: heartbeat.map_or(Ok(()), |thread| thread.join()),
        removed: record_path
            .as_deref()
            .map_or(Ok(()), remove_heartbeat_if_ours),
    });
    log.info(
        "resident.stop",
        json!({
            "reason": reason,
            "pid": std::process::id(),
            "requests_left": left,
            "drained_ms": drained_ms,
            "stop_ms": elapsed_ms(stop_began),
        }),
    );
    crate::stop::release_console_hold();
    0
}

/// Whether a resident engine stays up with no client: only on Linux, and only when `switch`, the
/// value of the host's always-on variable, is `1`.
pub fn always_on_switch(switch: Option<&str>) -> bool {
    cfg!(target_os = "linux") && switch == Some("1")
}

#[cfg(test)]
mod health_tests {
    use super::*;

    #[test]
    fn a_ready_host_is_unready_while_a_request_stalls() {
        let signals = ResidentSignals::new(StopSource::new());
        assert_eq!(signals.health(None), (false, None));
        signals.ready.store(true, Ordering::SeqCst);
        assert_eq!(signals.health(None), (true, None));
        assert_eq!(
            signals.health(Some("stalled".to_string())),
            (false, Some("stalled".to_string()))
        );
    }
}

#[cfg(test)]
mod stall_due_tests {
    use super::*;

    #[test]
    fn the_stall_deadline_is_what_is_left_and_then_a_poll() {
        let secs = Duration::from_secs;
        assert_eq!(stall_due_in(None, secs(30), secs(1)), None);
        assert_eq!(
            stall_due_in(Some(secs(4)), secs(30), secs(1)),
            Some(secs(26))
        );
        assert_eq!(
            stall_due_in(Some(secs(45)), secs(30), secs(1)),
            Some(secs(1))
        );
    }
}

#[cfg(test)]
mod always_on_tests {
    use super::always_on_switch;

    #[test]
    fn only_linux_with_the_switch_at_one_stays_on() {
        assert_eq!(always_on_switch(Some("1")), cfg!(target_os = "linux"));
        assert!(!always_on_switch(Some("true")));
        assert!(!always_on_switch(None));
    }
}
