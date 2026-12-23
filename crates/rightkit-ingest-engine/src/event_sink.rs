//! `EventSink` — abstraction the queue worker uses to push `JobUpdate` /
//! `JobKind` events out. The sidecar uses `BroadcastEventSink` (events flow
//! through the supervisor's `broadcast::Sender<EngineEvent>` to the shell,
//! which re-emits them as Tauri events with the same names). Keeping this
//! trait free of `tauri::*` keeps the engine process independent of the shell.

use rightkit_ingest_protocol::{EngineEvent, ErrorKind, JobEvent, Kind, Stage};

pub trait EventSink: Send + Sync + 'static {
    fn job_update(&self, ev: JobEvent);
    fn job_kind(&self, id: &str, kind: Kind);
}

/// Error/auth fields of a job event. Almost always all-`None` for progress
/// updates, so grouping them keeps the common `emit` call to five real args.
#[derive(Default)]
pub(crate) struct EmitOpts {
    pub error: Option<String>,
    pub error_kind: Option<ErrorKind>,
    pub needs_auth: Option<String>,
}

/// Push a single job-status event through the sink. The one shared emitter for
/// both the extraction pipeline and the queue worker (previously duplicated in
/// each). `error_kind` is derived: explicit `needs_auth` wins, then an explicit
/// `error_kind`, else it is classified from the `error` string.
pub(crate) fn emit(
    sink: &dyn EventSink,
    id: &str,
    stage: Stage,
    pct: u8,
    msg: Option<&str>,
    opts: EmitOpts,
) {
    let final_kind = opts
        .needs_auth
        .as_ref()
        .map(|_| ErrorKind::NeedsAuth)
        .or(opts.error_kind)
        .or_else(|| opts.error.as_deref().map(classify_error_kind));
    sink.job_update(JobEvent {
        id: id.to_string(),
        stage,
        pct,
        msg: msg.map(str::to_string),
        error_kind: final_kind,
        error: opts.error,
        needs_auth: opts.needs_auth,
    });
}

pub(crate) use rightkit_media_fetch::extraction::classify_error_kind;

/// Sidecar impl. The engine crate uses this — events flow through the
/// supervisor's `broadcast::Sender<EngineEvent>` to the shell, which
/// re-emits them as Tauri events with the same names.
pub struct BroadcastEventSink {
    pub sender: tokio::sync::broadcast::Sender<EngineEvent>,
}

impl EventSink for BroadcastEventSink {
    fn job_update(&self, ev: JobEvent) {
        let _ = self.sender.send(EngineEvent::JobUpdate(ev));
    }
    fn job_kind(&self, id: &str, kind: Kind) {
        let _ = self.sender.send(EngineEvent::JobKind {
            id: id.to_string(),
            job_kind: kind,
        });
    }
}
