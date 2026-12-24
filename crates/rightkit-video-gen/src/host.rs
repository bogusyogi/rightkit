//! What the host engine supplies, and the small rules every command shares.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use rightkit_job_queue::InlineCancelRegistry;
use rightkit_media_gen_client::{
    ImportRecord, MediaKind, Orchestrator, ProcessRunner, WaitOptions,
};
use rightkit_timeline::SourceInfo;
use rightkit_video_project::place::{short_hash, Asset, Tracks};
use rightkit_video_project::MediaTools;
use serde_json::{json, Value};

use crate::error::Result;

/// Event sink shared by worker threads.
pub type Sink = Arc<dyn Fn(Value) + Send + Sync>;

#[derive(Debug, Clone, Copy)]
pub struct Defaults {
    /// Length of a placed still, in seconds.
    pub still_s: f64,
    /// Narration duck depth in dB.
    pub duck_db: f64,
    /// Music bed level under the mix in dB.
    pub gain_db: f64,
    /// Job poll interval when a request names none.
    pub poll_ms: u64,
    /// Longest wait for one job; the job keeps running in the engine afterwards.
    pub wait_timeout: Duration,
    /// Most shots one assemble takes.
    pub max_shots: usize,
}

pub struct Host<'a> {
    /// Name this host acknowledges results under.
    pub consumer: &'a str,
    /// The generation engine's app id: finds it and prefixes its error codes.
    pub engine_id: &'a str,
    /// The engine's product name, as messages show it.
    pub engine_name: &'a str,
    /// Locates the installed engine: see [`crate::locate_engine`].
    pub engine: &'a dyn Fn() -> Result<PathBuf>,
    /// The bundled editing tools.
    pub tools: &'a dyn Fn() -> Result<MediaTools>,
    pub tracks: Tracks<'a>,
    pub title_track: &'a str,
    pub defaults: Defaults,
    /// The registry the host cancels running commands through.
    pub jobs: &'a InlineCancelRegistry,
    pub sink: Sink,
}

impl Host<'_> {
    /// An orchestrator that reports nothing.
    pub(crate) fn quiet(&self, dir: &Path, engine: &Path) -> Orchestrator<ProcessRunner> {
        Orchestrator::for_engine(dir, engine).with_consumer(self.consumer)
    }

    pub(crate) fn orchestrator(
        &self,
        dir: &Path,
        engine: &Path,
        sink: &Sink,
    ) -> Orchestrator<ProcessRunner> {
        let orch = self.quiet(dir, engine);
        let sink = Arc::clone(sink);
        orch.set_event_sink(move |event| sink(event));
        orch
    }

    pub(crate) fn wait_options(
        &self,
        poll_ms: Option<u64>,
        cancel: &Arc<AtomicBool>,
    ) -> WaitOptions {
        WaitOptions {
            poll_interval: Duration::from_millis(poll_ms.unwrap_or(self.defaults.poll_ms).max(5)),
            timeout: Some(self.defaults.wait_timeout),
            cancel: Some(Arc::clone(cancel)),
        }
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Transform kind is not output format: an upscaler can return an image for an `upscale`
/// request, which keeps its request kind and is still placed as a still.
pub(crate) fn is_still(rec: &ImportRecord, kind: MediaKind) -> bool {
    kind == MediaKind::Image
        || rec.mime.starts_with("image/")
        || rec.media["kind"].as_str() == Some("image")
}

pub(crate) fn asset(rec: &ImportRecord, kind: MediaKind) -> Asset<'_> {
    Asset {
        media_rel: &rec.media_rel,
        blake3: &rec.blake3,
        still: is_still(rec, kind),
        voice: kind == MediaKind::Voice,
    }
}

pub(crate) fn clip_key(rec: &ImportRecord) -> String {
    short_hash(&[&rec.job_id, &rec.asset_id], 12)
}

pub(crate) fn source_json(info: &SourceInfo) -> Value {
    json!({"id": info.id, "duration": info.duration, "video": info.video, "has_audio": info.has_audio})
}
