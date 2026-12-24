//! One preview session: the canonical revision, evaluated by
//! `rightkit_timeline::compile` (the same entry point the export path uses), with its
//! transport, master clock and frame delivery.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use rightkit_compose::native::blockon::block_on;
use rightkit_compose::native::{
    audio_descriptor, AudioStreamer, AvSync, ComposeSnapshot, DecodeBus, FfmpegDecoder, LoopRange,
    NativeCompositor, OutputSpec, SourceSpec, TimelineClock,
};
use rightkit_timeline::ffmpeg::Preset;
use rightkit_timeline::title::{title_filters, TitleAssets};
use rightkit_timeline::{
    Fps, SourceId, SourceInfo, Ticks, Timeline, VideoClip, VideoStreamInfo, TICKS_PER_SECOND,
};
use rightkit_video_project::probe::probe_file;
use rightkit_video_project::source::VerifiedSources;
use rightkit_video_project::{Access, MediaTools, Project, ProjectError};
use serde_json::{json, Value};

use crate::audio::PreviewAudio;
use crate::error::{bad, internal, PreviewError};
use crate::finishing::Finishing;
use crate::prefetch::{Prefetch, PIXEL_CACHE};

/// How far the audio cursor may run ahead of the wall clock and still be the master
/// clock. Real devices stay within their buffer latency, well under this.
const AUDIO_CLOCK_LEAD: Ticks = Ticks(TICKS_PER_SECOND / 2);
/// Decode-bus byte budget: ~30 decoded 1080p textures ahead of the playhead.
const DECODE_BUS_BUDGET: usize = 30 * 1920 * 1080 * 4;

/// A file is hashed once per (path, size, mtime), not on every open.
static VERIFIED_SOURCES: VerifiedSources = VerifiedSources::new();

/// The folder one session's title text files live in, removed with the session. Unique per
/// session: a replacement session is built while the one it replaces is still open.
struct TitleDir(PathBuf);

impl TitleDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(std::env::temp_dir().join(format!(
            "rightkit-preview-titles-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )))
    }
}

impl Drop for TitleDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What a replacement session resumes from.
pub(crate) struct Resume {
    pub(crate) output: OutputSpec,
    pub(crate) position_ms: f64,
    pub(crate) playing: bool,
    pub(crate) speed: f64,
    pub(crate) loop_ms: Option<(f64, f64)>,
}

/// One open preview: a project revision, or a single media file as a one-clip timeline.
pub struct Session {
    compositor: NativeCompositor,
    decoder: FfmpegDecoder,
    prefetch: Prefetch,
    snapshot: ComposeSnapshot,
    clock: TimelineClock,
    audio: Option<PreviewAudio>,
    /// Sample cursor at the last play/seek while audio exists. Until the cpal
    /// callback demonstrably advances past it (device wakeup can take ~1 s),
    /// the wall clock drives the video position so preview doesn't freeze;
    /// once the cursor moves, audio resumes as master clock.
    audio_anchor: std::cell::Cell<Option<i64>>,
    sync: AvSync,
    kind: &'static str,
    audio_state: String,
    last_frame: Option<(i64, Arc<Vec<u8>>, u32, u32)>,
    opened: Instant,
    /// Declared last so the files go after the prefetch workers that read them.
    _titles: TitleDir,
}

fn output_preset(output: OutputSpec) -> Option<Preset> {
    [Preset::YouTube, Preset::Reels, Preset::TikTok]
        .into_iter()
        .find(|p| p.width() == output.width && p.height() == output.height)
}

/// Maps a source verification failure onto the open error, keeping its typed code and naming the
/// source in the message.
fn source_error(error: ProjectError) -> PreviewError {
    PreviewError {
        code: error.code().to_string(),
        message: error.to_string(),
    }
}

/// Builds a session from a project directory (canonical revision), previewing sources ungraded.
pub fn open_project(
    dir: &Path,
    tools: &MediaTools,
    font: Option<&Path>,
    output: OutputSpec,
) -> Result<Session, PreviewError> {
    open_project_with(dir, tools, font, output, &Finishing::new())
}

/// [`open_project`] with each source decoded through its export colour chain from `finishing`;
/// a source absent from the map decodes as is.
pub fn open_project_with(
    dir: &Path,
    tools: &MediaTools,
    font: Option<&Path>,
    output: OutputSpec,
    finishing: &Finishing,
) -> Result<Session, PreviewError> {
    let project = Project::open(dir, Access::Read).map_err(internal)?;
    let timeline = project.timeline().clone();
    let rev = project.revision_summary();
    let cursor = rev
        .get("cursor")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let head = rev
        .get("head_hash")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    // Each registered source is re-hashed against its id before any decode is opened on it; a
    // file changed since registration fails the open rather than previewing wrong media.
    let mut sources = Vec::new();
    let mut paths: BTreeMap<SourceId, PathBuf> = BTreeMap::new();
    for s in &timeline.sources {
        let record = project
            .source_record(&s.id)
            .ok_or_else(|| bad(format!("source {} has no record", s.id)))?;
        let path = VERIFIED_SOURCES
            .verify(&project, record)
            .map_err(source_error)?;
        let (w, h) = s
            .video
            .as_ref()
            .map(|v| (v.width, v.height))
            .unwrap_or((0, 0));
        let finish = finishing.get(&s.id);
        sources.push(SourceSpec {
            source: s.id.clone(),
            path: path.clone(),
            width: w,
            height: h,
            pre_filter: finish.map(|f| f.filter.clone()),
            pre_signature: finish.map(|f| f.signature.clone()),
        });
        paths.insert(s.id.clone(), path);
    }
    build_session(
        timeline,
        project.meta.id.clone(),
        cursor,
        head,
        output,
        tools,
        font,
        sources,
        paths,
        "timeline",
    )
}

/// Builds a session that plays one media file as a one-clip timeline.
pub fn open_file(
    file: &Path,
    tools: &MediaTools,
    font: Option<&Path>,
) -> Result<Session, PreviewError> {
    if !file.is_file() {
        return Err(bad(format!("{} does not exist", file.display())));
    }
    let info = probe_file(tools, file).map_err(internal)?;
    let fps = info
        .fps
        .and_then(|(n, d)| Fps::new(n, d).ok())
        .unwrap_or_else(|| Fps::new(30, 1).unwrap());
    let id = SourceId::new("f".repeat(64)).expect("fixed hex id");
    let mut tl = Timeline::new(fps);
    tl.sources.push(SourceInfo {
        id: id.clone(),
        duration: info.duration,
        video: info.video.as_ref().map(|v| VideoStreamInfo {
            width: v.width,
            height: v.height,
            duration: v.duration,
        }),
        has_audio: info.has_audio,
    });
    if info.video.is_some() {
        tl.video_tracks[0].clips.push(VideoClip {
            id: "file".into(),
            source: id.clone(),
            source_in: Ticks(0),
            source_out: info.duration,
        });
    }
    let (w, h) = info
        .video
        .as_ref()
        .map(|v| (v.width, v.height))
        .unwrap_or((640, 360));
    let output = OutputSpec::full(w, h);
    let len = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
    let identity = format!("file:{}:{}", file.display(), len);
    build_session(
        tl,
        identity,
        0,
        "file".to_string(),
        output,
        tools,
        font,
        vec![SourceSpec {
            source: id.clone(),
            path: file.to_path_buf(),
            width: w,
            height: h,
            pre_filter: None,
            pre_signature: None,
        }],
        BTreeMap::from([(id, file.to_path_buf())]),
        "file",
    )
}

#[allow(clippy::too_many_arguments)]
fn build_session(
    timeline: Timeline,
    project_id: String,
    revision: u64,
    head: String,
    output: OutputSpec,
    tools: &MediaTools,
    font: Option<&Path>,
    sources: Vec<SourceSpec>,
    paths: BTreeMap<SourceId, PathBuf>,
    kind: &'static str,
) -> Result<Session, PreviewError> {
    let snapshot = ComposeSnapshot::from_timeline(project_id, revision, head, &timeline, output)
        .map_err(internal)?;

    let spawns = Arc::new(AtomicU64::new(0));
    let bus = Arc::new(DecodeBus::new(DECODE_BUS_BUDGET));
    let mut decoder = FfmpegDecoder::new(
        tools.ffmpeg.clone(),
        sources.clone(),
        PIXEL_CACHE,
        timeline.fps,
        Arc::clone(&spawns),
        Some(Arc::clone(&bus)),
    );

    // Title overlays rasterize through the export drawtext chains.
    let title_dir = TitleDir::new();
    let mut titles: Vec<(String, Vec<String>)> = Vec::new();
    if !snapshot.plan.overlays.is_empty() {
        let font = font
            .filter(|f| f.is_file())
            .ok_or_else(|| bad("title font is not bundled"))?;
        let preset =
            output_preset(output).ok_or_else(|| bad("output size has no title layout preset"))?;
        rightkit_fs::ensure_private_dir(&title_dir.0).map_err(internal)?;
        for item in &snapshot.plan.overlays {
            let assets = TitleAssets {
                font,
                text_dir: &title_dir.0,
            };
            let (filters, files) = title_filters(item, preset, snapshot.plan.total_frames, &assets)
                .map_err(internal)?;
            for f in files {
                rightkit_fs::atomic_write(&f.path, f.content.as_bytes()).map_err(internal)?;
            }
            decoder.register_title(item.id.clone(), filters.clone());
            titles.push((item.id.clone(), filters));
        }
    }

    // Audio: stream the mix in bounded chunks ahead of the playhead; any
    // timeline length plays with audio and open latency stays constant.
    let descriptor = audio_descriptor(&snapshot.plan);
    let (audio, audio_state) = if descriptor.layers.is_empty() || descriptor.total_samples <= 0 {
        (None, "none".to_string())
    } else {
        let streamer = AudioStreamer::new(
            tools.ffmpeg.clone(),
            descriptor.clone(),
            paths.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            2,
        );
        match PreviewAudio::start(streamer, descriptor.sample_rate) {
            Ok(out) => (Some(out), "on".to_string()),
            Err(e) => (None, format!("off:{e}")),
        }
    };

    let total_frames = snapshot.plan.total_frames;
    let prefetch = Prefetch::start(
        snapshot.clone(),
        tools.ffmpeg.clone(),
        sources,
        titles,
        spawns,
        bus,
    );
    Ok(Session {
        compositor: block_on(NativeCompositor::new()).map_err(internal)?,
        decoder,
        prefetch,
        snapshot,
        clock: TimelineClock::new(timeline.fps, total_frames),
        audio,
        audio_anchor: std::cell::Cell::new(None),
        sync: AvSync::new(descriptor.sample_rate),
        kind,
        audio_state,
        last_frame: None,
        opened: Instant::now(),
        _titles: title_dir,
    })
}

impl Session {
    /// Master clock: the audio cursor when audio is playing, else the wall
    /// clock. Video frames are chosen from it, so sync error stays bounded by
    /// decode+render latency rather than accumulating.
    fn position(&self, now: Instant) -> Ticks {
        let pos = if self.clock.playing() {
            match &self.audio {
                Some(a) => {
                    let cursor = self.audio_cursor(a);
                    if let Some(anchor) = self.audio_anchor.get() {
                        if cursor <= anchor {
                            self.clock.position(now)
                        } else {
                            self.audio_anchor.set(None);
                            self.audio_or_wall(self.sync.audio_ticks(cursor), now)
                        }
                    } else {
                        self.audio_or_wall(self.sync.audio_ticks(cursor), now)
                    }
                }
                None => self.clock.position(now),
            }
        } else {
            self.clock.position(now)
        };
        // Publish to the prefetch worker: it produces frames ahead of this.
        self.prefetch
            .shared
            .position
            .store(pos.0, Ordering::Release);
        self.prefetch
            .shared
            .playing
            .store(self.clock.playing(), Ordering::Relaxed);
        pos
    }

    /// The audio sample cursor.
    fn audio_cursor(&self, a: &PreviewAudio) -> i64 {
        a.cursor_samples()
    }

    /// The audio cursor as the master clock, unless the output device pulls samples
    /// faster than real time. Some devices (seen with a Bluetooth headset) drain the
    /// stream far ahead of the wall clock; following them plays video at several times
    /// speed and makes the prefetch decode without bound. An audio position more than
    /// [`AUDIO_CLOCK_LEAD`] ahead of the wall clock is not a clock: the wall clock is.
    fn audio_or_wall(&self, audio: Ticks, now: Instant) -> Ticks {
        let wall = self.clock.position(now);
        if audio.0 - wall.0 > AUDIO_CLOCK_LEAD.0 {
            wall
        } else {
            audio
        }
    }

    fn frame_at(&self, now: Instant) -> i64 {
        self.snapshot
            .fps()
            .ticks_to_frame(self.position(now))
            .clamp(0, (self.snapshot.plan.total_frames - 1).max(0))
    }

    /// Everything a replacement session needs to carry on from this one; `None` for a file.
    pub(crate) fn resume(&self) -> Option<Resume> {
        if self.kind != "timeline" {
            return None;
        }
        let ms = |t: Ticks| t.to_units(1_000) as f64;
        Some(Resume {
            output: self.snapshot.output,
            position_ms: ms(self.position(Instant::now())),
            playing: self.clock.playing(),
            speed: self.clock.speed(),
            loop_ms: self.clock.loop_range().map(|l| (ms(l.start), ms(l.end))),
        })
    }

    pub fn status(&self, now: Instant) -> Value {
        let pos = self.position(now);
        let frame = self.frame_at(now);
        json!({
            "kind": self.kind,
            "playing": self.clock.playing(),
            "position_ms": pos.to_units(1_000),
            "frame": frame,
            "total_frames": self.snapshot.plan.total_frames,
            "duration_ms": self.snapshot.plan.fps.frame_to_ticks(self.snapshot.plan.total_frames).to_units(1_000),
            "fps": {"num": self.snapshot.fps().num, "den": self.snapshot.fps().den},
            "width": self.snapshot.output.effective_size().0,
            "height": self.snapshot.output.effective_size().1,
            "audio": self.audio_state,
            "audio_output_stats": self.audio.as_ref().map(PreviewAudio::stats),
            "speed": self.clock.speed(),
            "loop": self.clock.loop_range().map(|l| json!({
                "start_ms": l.start.to_units(1_000),
                "end_ms": l.end.to_units(1_000),
            })),
            "revision": self.snapshot.identity.revision,
            "opened_ms": now.saturating_duration_since(self.opened).as_millis() as u64,
        })
    }

    pub fn control(&mut self, cmd: &str, value: f64, value2: f64) -> Result<Value, PreviewError> {
        let now = Instant::now();
        match cmd {
            "play" => {
                self.clock.play(now);
                if let Some(a) = &self.audio {
                    a.seek_samples(self.position_to_samples(self.clock.position(now)));
                    a.set_speed(self.clock.speed() as f32);
                    a.set_playing(true);
                    self.audio_anchor.set(Some(self.audio_cursor(a)));
                }
            }
            "pause" => {
                self.clock.pause(now);
                if let Some(a) = &self.audio {
                    a.set_playing(false);
                }
            }
            "toggle" => {
                if self.clock.playing() {
                    return self.control("pause", value, value2);
                } else {
                    return self.control("play", value, value2);
                }
            }
            "seek" => {
                // value = milliseconds
                let ticks = Ticks((value * TICKS_PER_SECOND as f64 / 1000.0) as i64);
                self.clock.seek(ticks, now);
                if let Some(a) = &self.audio {
                    let samples = self.position_to_samples(self.clock.position(now));
                    a.seek_samples(samples);
                    if self.clock.playing() {
                        self.audio_anchor.set(Some(samples));
                    }
                }
                self.prefetch.invalidate();
            }
            "step" => {
                self.clock.frame_step(value as i64, now);
                if let Some(a) = &self.audio {
                    a.set_playing(false);
                    let samples = self.position_to_samples(self.clock.position(now));
                    a.seek_samples(samples);
                    if self.clock.playing() {
                        self.audio_anchor.set(Some(samples));
                    }
                }
                self.prefetch.invalidate();
            }
            "speed" => {
                self.clock.set_speed(value, now);
                if let Some(a) = &self.audio {
                    a.set_speed(self.clock.speed() as f32);
                }
            }
            "loop" => {
                // value=start_ms, value2=end_ms; negative clears.
                let r = if value >= 0.0 && value2 > value {
                    Some(LoopRange {
                        start: Ticks((value * TICKS_PER_SECOND as f64 / 1000.0) as i64),
                        end: Ticks((value2 * TICKS_PER_SECOND as f64 / 1000.0) as i64),
                    })
                } else {
                    None
                };
                self.clock.set_loop(r);
            }
            other => return Err(bad(format!("unknown control {other:?}"))),
        }
        self.last_frame = None;
        Ok(self.status(now))
    }

    fn position_to_samples(&self, t: Ticks) -> i64 {
        t.to_units(48_000)
    }

    /// ffmpeg decode processes spawned by this session's video decoders —
    /// instrumentation hook so tests can prove streaming decode does not
    /// spawn per frame.
    pub fn ffmpeg_spawns(&self) -> u64 {
        self.prefetch.shared.spawns.load(Ordering::Relaxed)
    }

    /// Renders the frame due now and returns the webview payload:
    /// `[u32 w][u32 h][u32 frame][u32 total][f64 pts_seconds]` + RGBA8.
    /// This is the exact payload `playback_frame` delivers.
    pub fn due_frame(&mut self) -> Result<Vec<u8>, PreviewError> {
        let now = Instant::now();
        let frame = self.frame_at(now);
        let key = self.prefetch.key(&self.snapshot, frame);
        let (rgba, w, h, presented) = match &self.last_frame {
            Some((f, px, w, h)) if *f == frame => (Arc::clone(px), *w, *h, frame),
            _ => {
                if let Some(px) = self.prefetch.frame(&key) {
                    let size = self.snapshot.output.effective_size();
                    self.last_frame = Some((frame, Arc::clone(&px), size.0, size.1));
                    (px, size.0, size.1, frame)
                } else if self.clock.playing() {
                    // Exact frame not prefetched: present the freshest cached
                    // frame newer than what is on screen (the frontier is
                    // always ahead of it), else hold the last frame — both
                    // keep the display loop from blocking on a cold render.
                    // The hold is capped at ~1.5 s of staleness; past that a
                    // sync render runs so a dead prefetch pool cannot freeze
                    // playback forever. Paused/scrubbing still renders
                    // synchronously so a still frame is always exact.
                    let after = self.last_frame.as_ref().map(|(f, ..)| *f).unwrap_or(-1);
                    if let Some((pf, px)) = self.prefetch.latest_between(after, frame) {
                        let size = self.snapshot.output.effective_size();
                        self.last_frame = Some((pf, Arc::clone(&px), size.0, size.1));
                        (px, size.0, size.1, pf)
                    } else if let Some((f, px, w, h)) =
                        self.last_frame.as_ref().filter(|(f, ..)| frame - f <= 45)
                    {
                        (Arc::clone(px), *w, *h, *f)
                    } else {
                        let (px, w, h, _c) = block_on(self.compositor.render_frame_rgba(
                            &self.snapshot,
                            frame,
                            &mut self.decoder,
                        ))
                        .map_err(internal)?;
                        let px = self.prefetch.store(key, px);
                        self.last_frame = Some((frame, Arc::clone(&px), w, h));
                        (px, w, h, frame)
                    }
                } else {
                    let (px, w, h, _c) = block_on(self.compositor.render_frame_rgba(
                        &self.snapshot,
                        frame,
                        &mut self.decoder,
                    ))
                    .map_err(internal)?;
                    let px = self.prefetch.store(key, px);
                    self.last_frame = Some((frame, Arc::clone(&px), w, h));
                    (px, w, h, frame)
                }
            }
        };
        let mut out = Vec::with_capacity(24 + rgba.len());
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        out.extend_from_slice(&(presented as u32).to_le_bytes());
        out.extend_from_slice(&(self.snapshot.plan.total_frames as u32).to_le_bytes());
        let pts = self.position(now).to_units(1_000_000) as f64 / 1_000_000.0;
        out.extend_from_slice(&pts.to_le_bytes());
        out.extend_from_slice(&rgba);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::TitleDir;

    #[test]
    fn closing_a_replaced_session_keeps_the_new_sessions_title_files() {
        let old = TitleDir::new();
        let new = TitleDir::new();
        std::fs::create_dir_all(&old.0).unwrap();
        std::fs::create_dir_all(&new.0).unwrap();
        let title = new.0.join("title.txt");
        std::fs::write(&title, "title").unwrap();
        let replaced = old.0.clone();
        drop(old);
        assert!(!replaced.exists());
        assert!(title.is_file());
    }
}
