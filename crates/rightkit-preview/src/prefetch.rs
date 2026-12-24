//! Lookahead frame production for one session: a decode worker, a pool of render
//! workers and the composed-frame cache they fill.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rightkit_compose::native::blockon::block_on;
use rightkit_compose::native::{
    BusPixels, ComposeSnapshot, DecodeBus, FfmpegDecoder, FrameCache, FrameDeadline, FrameKey,
    FramePriority, FrameRequest, FrameResource, FrameScheduler, NativeCompositor, PreviewQuality,
    SourceSpec,
};
use rightkit_timeline::Ticks;

/// Decoded source-pixel cache budget per decoder: a few full-HD frames.
pub(crate) const PIXEL_CACHE: usize = 32 << 20;
/// Lookahead while playing: ~0.7 s of frames plus the scheduler's margin.
const PREFETCH_AHEAD_PLAY: i64 = 24;
/// Lookahead while paused (scrub/step responsiveness without runaway work).
const PREFETCH_AHEAD_PAUSED: i64 = 8;
/// Composed-frame cache budget: 30 full-HD RGBA frames ≈ 250 MiB.
const FRAME_CACHE_BUDGET: usize = 30 * 1920 * 1080 * 4;

/// Shared state between the session (playhead) and the prefetch pipeline.
/// `generation` bumps on any position discontinuity so in-flight decode and
/// render work is cancelled rather than served stale.
pub(crate) struct PrefetchShared {
    /// Master-clock position in ticks, refreshed by status/control/due_frame.
    pub(crate) position: AtomicI64,
    pub(crate) playing: AtomicBool,
    /// Discontinuity counter: seek/step bumps it.
    generation: AtomicU64,
    stop: AtomicBool,
    /// ffmpeg processes spawned by all session decoders (e2e hook).
    pub(crate) spawns: Arc<AtomicU64>,
}

/// Scheduler plus request dedup/failure state shared between the decode
/// worker (which admits frame requests) and the render workers (which pop
/// them in deadline order). `queued` covers admitted *and in-flight* frames,
/// so an in-flight frame is never admitted again; it is released on success
/// or failure.
struct FrameQueue {
    sched: FrameScheduler,
    queued: std::collections::HashSet<i64>,
    failed: std::collections::HashMap<i64, u32>,
}

impl FrameQueue {
    fn pop(&mut self) -> Option<FrameRequest> {
        let req = self.sched.next();
        // Release frames the scheduler dropped as expired so they may be
        // re-admitted or forgotten, never stuck as ghost "in-flight" work.
        for f in self.sched.take_dropped() {
            self.queued.remove(&f);
        }
        req
    }

    fn finish(&mut self, frame: i64, ok: bool) {
        if ok {
            self.failed.remove(&frame);
        } else {
            *self.failed.entry(frame).or_insert(0) += 1;
        }
        self.queued.remove(&frame);
    }

    fn cancel_all(&mut self) {
        self.sched.cancel_all();
        self.queued.clear();
        self.failed.clear();
    }
}

/// Lookahead frame production: the Clypra-derived scheduler/cache/executor
/// stack on the real session path. One decode worker streams each source's
/// pixels ahead of the playhead into a bounded [`DecodeBus`]; a pool of
/// render workers composites them through their own `NativeCompositor`s into
/// the bounded `FrameCache`; `due_frame` reads composed frames out and falls
/// back to a synchronous render only on a miss.
pub(crate) struct Prefetch {
    cache: Arc<Mutex<FrameCache<Arc<Vec<u8>>>>>,
    pub(crate) shared: Arc<PrefetchShared>,
    joins: Vec<JoinHandle<()>>,
}

/// Render workers pulling from the shared queue. GPU compose+readback is the
/// per-frame cost centre, so parallelism — not more decode pipes — is what
/// buys sustained rate.
const RENDER_WORKERS: usize = 6;
/// Frames a render must lead the playhead by to be worth starting: GPU
/// compose+readback takes ~3 frame intervals, so nearer work lands stale.
const RENDER_LEAD: i64 = 5;
/// Decode-bus byte budget: ~30 decoded 1080p textures ahead of the playhead.
const DECODE_BUS_BUDGET: usize = 30 * 1920 * 1080 * 4;

impl Prefetch {
    pub(crate) fn start(
        snapshot: ComposeSnapshot,
        ffmpeg: PathBuf,
        sources: Vec<SourceSpec>,
        titles: Vec<(String, Vec<String>)>,
        spawns: Arc<AtomicU64>,
        bus: Arc<DecodeBus>,
    ) -> Self {
        let shared = Arc::new(PrefetchShared {
            position: AtomicI64::new(0),
            playing: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            spawns,
        });
        let cache = Arc::new(Mutex::new(FrameCache::new(FRAME_CACHE_BUDGET)));
        let queue = Arc::new(Mutex::new(FrameQueue {
            sched: FrameScheduler::new(
                (PREFETCH_AHEAD_PLAY + 8) as usize,
                snapshot.identity.clone(),
            ),
            queued: std::collections::HashSet::new(),
            failed: std::collections::HashMap::new(),
        }));
        let mut joins = Vec::new();
        // Decode worker: owns the only streaming decoder on the prefetch
        // path; fills the bus and admits frame requests in frame order.
        {
            let shared = Arc::clone(&shared);
            let bus = Arc::clone(&bus);
            let cache = Arc::clone(&cache);
            let queue = Arc::clone(&queue);
            let snapshot = snapshot.clone();
            let ffmpeg = ffmpeg.clone();
            let sources = sources.clone();
            let titles = titles.clone();
            let builder = thread::Builder::new().name("preview-decode".to_string());
            match builder.spawn(move || {
                decode_worker(snapshot, ffmpeg, sources, titles, shared, bus, cache, queue)
            }) {
                Ok(join) => joins.push(join),
                Err(e) => eprintln!("decode worker failed to spawn: {e}"),
            }
        }
        // Render workers: pop scheduled frames, wait on the bus for decoded
        // pixels, composite, publish into the frame cache.
        for w in 0..RENDER_WORKERS {
            let shared = Arc::clone(&shared);
            let bus = Arc::clone(&bus);
            let cache = Arc::clone(&cache);
            let queue = Arc::clone(&queue);
            let snapshot = snapshot.clone();
            let ffmpeg = ffmpeg.clone();
            let sources = sources.clone();
            let titles = titles.clone();
            let builder = thread::Builder::new().name(format!("preview-render-{w}"));
            match builder.spawn(move || {
                render_worker(snapshot, ffmpeg, sources, titles, shared, bus, cache, queue)
            }) {
                Ok(join) => joins.push(join),
                Err(e) => eprintln!("render worker {w} failed to spawn: {e}"),
            }
        }
        Self {
            cache,
            shared,
            joins,
        }
    }

    /// Position discontinuity: cancel in-flight/queued decode and rendering.
    pub(crate) fn invalidate(&self) {
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn key(&self, snapshot: &ComposeSnapshot, frame: i64) -> FrameKey {
        NativeCompositor::frame_key(snapshot, frame, PreviewQuality::Full)
    }

    pub(crate) fn frame(&self, key: &FrameKey) -> Option<Arc<Vec<u8>>> {
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
    }

    /// Freshest prefetched frame in `(after, at_or_before]` — the next presentable
    /// frame when the exact due frame is still being composed.
    pub(crate) fn latest_between(
        &self,
        after: i64,
        at_or_before: i64,
    ) -> Option<(i64, Arc<Vec<u8>>)> {
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .latest_leq(after, at_or_before)
            .map(|(f, px)| (f, Arc::clone(px)))
    }

    pub(crate) fn store(&self, key: FrameKey, px: Vec<u8>) -> Arc<Vec<u8>> {
        let byte_len = px.len();
        let px = Arc::new(px);
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(FrameResource {
                key,
                byte_len,
                payload: Arc::clone(&px),
            });
        px
    }
}

impl Drop for Prefetch {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        for join in self.joins.drain(..) {
            let _ = join.join();
        }
    }
}

/// Playhead frame index the shared position maps to.
fn head_frame(snapshot: &ComposeSnapshot, shared: &PrefetchShared) -> i64 {
    let total = snapshot.plan.total_frames;
    snapshot
        .fps()
        .ticks_to_frame(Ticks(shared.position.load(Ordering::Acquire)))
        .clamp(0, (total - 1).max(0))
}

/// Decode worker: the single owner of streaming source decode. Each loop it
/// walks `head..head + ahead`, pushes the frame's texture requirements
/// (source frames off persistent pipes, titles rasterized once) onto the
/// bus, and admits the frame into the deadline scheduler — the immediate
/// frame Interactive, near frames Realtime, the far window Background.
// Worker threads take their whole context by value; a struct would only rename it.
#[allow(clippy::too_many_arguments)]
fn decode_worker(
    snapshot: ComposeSnapshot,
    ffmpeg: PathBuf,
    sources: Vec<SourceSpec>,
    titles: Vec<(String, Vec<String>)>,
    shared: Arc<PrefetchShared>,
    bus: Arc<DecodeBus>,
    cache: Arc<Mutex<FrameCache<Arc<Vec<u8>>>>>,
    queue: Arc<Mutex<FrameQueue>>,
) {
    let mut decoder = FfmpegDecoder::new(
        ffmpeg,
        sources,
        PIXEL_CACHE,
        snapshot.fps(),
        Arc::clone(&shared.spawns),
        None,
    );
    for (id, filters) in titles {
        decoder.register_title(id, filters);
    }
    let mut seen_gen = shared.generation.load(Ordering::SeqCst);
    let total = snapshot.plan.total_frames;
    let fps = snapshot.fps();
    let output_size = snapshot.output.effective_size();
    let frame_dur = Duration::from_secs_f64(fps.den as f64 / fps.num as f64);
    let frame_key = |f: i64| NativeCompositor::frame_key(&snapshot, f, PreviewQuality::Full);
    while !shared.stop.load(Ordering::Relaxed) {
        let gen = shared.generation.load(Ordering::SeqCst);
        if gen != seen_gen {
            seen_gen = gen;
            decoder.cancel_all();
            queue.lock().unwrap_or_else(|e| e.into_inner()).cancel_all();
        }
        let head = head_frame(&snapshot, &shared);
        let ahead = if shared.playing.load(Ordering::Relaxed) {
            PREFETCH_AHEAD_PLAY
        } else {
            PREFETCH_AHEAD_PAUSED
        };
        let mut produced = 0u32;
        for f in head..(head + ahead).min(total) {
            // The playhead may have moved mid-pass: don't feed pixels or
            // requests for frames already behind it. Pixels for the head
            // frame itself are still produced — due_frame's synchronous
            // fallback path picks them off the bus.
            if f < head_frame(&snapshot, &shared) {
                continue;
            }
            let key = frame_key(f);
            if cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&key)
            {
                continue;
            }
            // Decode this frame's requirements ahead of the render workers.
            if let Ok(composed) = rightkit_compose::native::compose_frame(&snapshot, f) {
                for req in &composed.requirements {
                    let texture_id = decoder.pixel_key(req);
                    if bus.get(&texture_id).is_some() {
                        continue;
                    }
                    let dt = Instant::now();
                    match decoder.produce_pixels(req, output_size, None) {
                        Ok((px, w, h)) => {
                            produced += 1;
                            eprintln!("decode f={f} req={texture_id} {:?}", dt.elapsed());
                            bus.insert(texture_id, BusPixels { px, w, h });
                        }
                        Err(e) => {
                            eprintln!("prefetch decode {texture_id}: {e}");
                        }
                    }
                }
            }
            let distance = f - head;
            // Never Realtime here: expired-drop would kill near frames before
            // the ~100ms-per-render workers reach them. Staleness is handled
            // precisely by the render workers' head+lead check; the deadline
            // ordering still pops nearest-feasible frames first.
            let priority = if distance <= 8 {
                FramePriority::Interactive
            } else {
                FramePriority::Background
            };
            let req = FrameRequest {
                key,
                deadline: FrameDeadline {
                    present_by: Instant::now() + frame_dur * distance.max(0) as u32,
                    priority,
                },
            };
            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
            if !q.queued.contains(&f) && q.failed.get(&f).copied().unwrap_or(0) < 3 {
                match q.sched.request(req) {
                    Ok(()) => {
                        q.queued.insert(f);
                    }
                    Err(e) => eprintln!("request f={f} rejected: {e}"),
                }
            }
        }
        eprintln!("decode pass: head={head} produced={produced}");
        thread::sleep(Duration::from_millis(3));
    }
}

/// Render worker: pops the most urgent scheduled frame, waits on the bus for
/// its decoded pixels (the attached decoder falls back to decoding itself
/// only if the bus misses), composites, and publishes the composed frame.
// Worker threads take their whole context by value; a struct would only rename it.
#[allow(clippy::too_many_arguments)]
fn render_worker(
    snapshot: ComposeSnapshot,
    ffmpeg: PathBuf,
    sources: Vec<SourceSpec>,
    titles: Vec<(String, Vec<String>)>,
    shared: Arc<PrefetchShared>,
    bus: Arc<DecodeBus>,
    cache: Arc<Mutex<FrameCache<Arc<Vec<u8>>>>>,
    queue: Arc<Mutex<FrameQueue>>,
) {
    let mut compositor = match block_on(NativeCompositor::new()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("render worker compositor unavailable: {e}");
            return;
        }
    };
    let mut decoder = FfmpegDecoder::new(
        ffmpeg,
        sources,
        PIXEL_CACHE,
        snapshot.fps(),
        Arc::clone(&shared.spawns),
        Some(bus),
    );
    for (id, filters) in titles {
        decoder.register_title(id, filters);
    }
    while !shared.stop.load(Ordering::Relaxed) {
        let req = queue.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let Some(req) = req else {
            thread::sleep(Duration::from_millis(3));
            continue;
        };
        eprintln!(
            "pop f={} head={}",
            req.key.frame,
            head_frame(&snapshot, &shared)
        );
        let cached = cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&req.key);
        if cached {
            continue;
        }
        // Drop work that cannot finish before it is due: a compose costs
        // ~3 frame intervals, so frames below `head + lead` land stale and
        // only starve the frontier. Workers render the leading edge so
        // completed frames reach the cache before the playhead needs them.
        if req.key.frame < head_frame(&snapshot, &shared) + RENDER_LEAD {
            queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .finish(req.key.frame, true);
            continue;
        }
        let t = Instant::now();
        let ok =
            match block_on(compositor.render_frame_rgba(&snapshot, req.key.frame, &mut decoder)) {
                Ok((px, _w, _h, _c)) => {
                    eprintln!("render done f={} {:?}", req.key.frame, t.elapsed());
                    let byte_len = px.len();
                    cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(FrameResource {
                            key: req.key.clone(),
                            byte_len,
                            payload: Arc::new(px),
                        });
                    true
                }
                Err(e) => {
                    eprintln!("prefetch render of frame {} failed: {e}", req.key.frame);
                    false
                }
            };
        queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .finish(req.key.frame, ok);
    }
}
