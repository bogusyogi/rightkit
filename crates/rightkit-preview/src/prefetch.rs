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
/// or failure via [`InFlightGuard`] only when its admission generation still
/// matches the queue's current generation.
struct FrameQueue {
    sched: FrameScheduler,
    queued: std::collections::HashSet<i64>,
    failed: std::collections::HashMap<i64, u32>,
    generation: u64,
}

/// RAII completion guard for one popped frame request. Every exit path from a
/// render worker (including cache hits, staleness drops and panics) retires
/// the in-flight marker for the popped generation, never leaving ghost entries
/// and never clearing a newer post-seek generation's marker.
struct InFlightGuard {
    queue: Arc<Mutex<FrameQueue>>,
    frame: i64,
    generation: u64,
    ok: bool,
    finished: bool,
}

impl InFlightGuard {
    fn finish(mut self, ok: bool) {
        self.ok = ok;
        self.complete();
    }

    fn complete(&mut self) {
        if !self.finished {
            self.finished = true;
            self.queue.lock().unwrap_or_else(|e| e.into_inner()).finish(
                self.frame,
                self.generation,
                self.ok,
            );
        }
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.complete();
    }
}

impl FrameQueue {
    fn new(
        capacity: usize,
        identity: rightkit_compose::native::snapshot::SnapshotIdentity,
    ) -> Self {
        Self {
            sched: FrameScheduler::new(capacity, identity),
            queued: std::collections::HashSet::new(),
            failed: std::collections::HashMap::new(),
            generation: 0,
        }
    }

    fn admit(&mut self, req: FrameRequest) -> bool {
        let frame = req.key.frame;
        if self.queued.contains(&frame) || self.failed.get(&frame).copied().unwrap_or(0) >= 3 {
            return false;
        }
        match self.sched.request(req) {
            Ok(()) => {
                self.queued.insert(frame);
                true
            }
            Err(e) => {
                eprintln!("request f={frame} rejected: {e}");
                false
            }
        }
    }

    fn pop(queue: &Arc<Mutex<Self>>) -> Option<(FrameRequest, InFlightGuard)> {
        let (req, generation) = {
            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
            let req = q.sched.next();
            // Release frames the scheduler dropped as expired so they may be
            // re-admitted or forgotten, never stuck as ghost "in-flight" work.
            for f in q.sched.take_dropped() {
                q.queued.remove(&f);
            }
            (req?, q.generation)
        };
        let guard = InFlightGuard {
            queue: Arc::clone(queue),
            frame: req.key.frame,
            generation,
            ok: true,
            finished: false,
        };
        Some((req, guard))
    }

    fn finish(&mut self, frame: i64, generation: u64, ok: bool) {
        if generation != self.generation {
            return;
        }
        if ok {
            self.failed.remove(&frame);
        } else {
            *self.failed.entry(frame).or_insert(0) += 1;
        }
        self.queued.remove(&frame);
    }

    fn cancel_all(&mut self) {
        self.generation = self.generation.wrapping_add(1);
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
        let queue = Arc::new(Mutex::new(FrameQueue::new(
            (PREFETCH_AHEAD_PLAY + 8) as usize,
            snapshot.identity.clone(),
        )));
        let context = Worker {
            snapshot,
            ffmpeg,
            sources,
            titles,
            shared: Arc::clone(&shared),
            bus,
            cache: Arc::clone(&cache),
            queue,
        };
        let mut joins = Vec::new();
        // Decode worker: owns the only streaming decoder on the prefetch
        // path; fills the bus and admits frame requests in frame order.
        {
            let context = context.clone();
            let builder = thread::Builder::new().name("preview-decode".to_string());
            match builder.spawn(move || decode_worker(context)) {
                Ok(join) => joins.push(join),
                Err(e) => eprintln!("decode worker failed to spawn: {e}"),
            }
        }
        // Render workers: pop scheduled frames, wait on the bus for decoded
        // pixels, composite, publish into the frame cache.
        for w in 0..RENDER_WORKERS {
            let context = context.clone();
            let builder = thread::Builder::new().name(format!("preview-render-{w}"));
            match builder.spawn(move || render_worker(context)) {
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

/// What a decode or render thread works from.
#[derive(Clone)]
struct Worker {
    snapshot: ComposeSnapshot,
    ffmpeg: PathBuf,
    sources: Vec<SourceSpec>,
    titles: Vec<(String, Vec<String>)>,
    shared: Arc<PrefetchShared>,
    bus: Arc<DecodeBus>,
    cache: Arc<Mutex<FrameCache<Arc<Vec<u8>>>>>,
    queue: Arc<Mutex<FrameQueue>>,
}

/// Decode worker: the single owner of streaming source decode. Each loop it
/// walks `head..head + ahead`, pushes the frame's texture requirements
/// (source frames off persistent pipes, titles rasterized once) onto the
/// bus, and admits the frame into the deadline scheduler — the immediate
/// frame Interactive, near frames Realtime, the far window Background.
fn decode_worker(context: Worker) {
    let Worker {
        snapshot,
        ffmpeg,
        sources,
        titles,
        shared,
        bus,
        cache,
        queue,
    } = context;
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
                    match decoder.produce_pixels(req, output_size, None) {
                        Ok((px, w, h)) => {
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
            q.admit(req);
        }
        thread::sleep(Duration::from_millis(3));
    }
}

/// Render worker: pops the most urgent scheduled frame, waits on the bus for
/// its decoded pixels (the attached decoder falls back to decoding itself
/// only if the bus misses), composites, and publishes the composed frame.
fn render_worker(context: Worker) {
    let Worker {
        snapshot,
        ffmpeg,
        sources,
        titles,
        shared,
        bus,
        cache,
        queue,
    } = context;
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
        let Some((req, guard)) = FrameQueue::pop(&queue) else {
            thread::sleep(Duration::from_millis(3));
            continue;
        };
        let cached = cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&req.key);
        if cached {
            // Dropping `guard` retires the in-flight marker for this generation.
            continue;
        }
        // Drop work that cannot finish before it is due: a compose costs
        // ~3 frame intervals, so frames below `head + lead` land stale and
        // only starve the frontier. Workers render the leading edge so
        // completed frames reach the cache before the playhead needs them.
        if req.key.frame < head_frame(&snapshot, &shared) + RENDER_LEAD {
            continue;
        }
        let ok =
            match block_on(compositor.render_frame_rgba(&snapshot, req.key.frame, &mut decoder)) {
                Ok((px, _w, _h, _c)) => {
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
        guard.finish(ok);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_compose::native::snapshot::SnapshotIdentity;

    fn test_identity() -> SnapshotIdentity {
        SnapshotIdentity {
            project: "test-project".to_string(),
            revision: 1,
            timeline_blake3: "abc123".to_string(),
        }
    }

    fn test_request(identity: &SnapshotIdentity, frame: i64) -> FrameRequest {
        FrameRequest {
            key: FrameKey {
                identity: identity.clone(),
                frame,
                width: 64,
                height: 64,
                quality_scale: 1.0,
            },
            deadline: FrameDeadline {
                present_by: Instant::now() + Duration::from_secs(1),
                priority: FramePriority::Interactive,
            },
        }
    }

    #[test]
    fn cache_fill_between_admission_and_pop_releases_in_flight_marker() {
        let identity = test_identity();
        let queue = Arc::new(Mutex::new(FrameQueue::new(16, identity.clone())));
        let mut cache: FrameCache<Arc<Vec<u8>>> = FrameCache::new(64);
        let req = test_request(&identity, 10);
        let key = req.key.clone();

        assert!(queue.lock().unwrap().admit(req.clone()));
        assert!(queue.lock().unwrap().queued.contains(&10));

        // Synchronous fallback populates the cache before a render worker pops the frame.
        cache.insert(FrameResource {
            key: key.clone(),
            byte_len: 32,
            payload: Arc::new(vec![1u8; 32]),
        });

        {
            let (popped, _guard) = FrameQueue::pop(&queue).expect("admitted request");
            assert_eq!(popped.key.frame, 10);
            // Worker sees the cache hit and skips rendering; dropping `_guard` retires it.
            assert!(cache.contains(&popped.key));
        }

        assert!(!queue.lock().unwrap().queued.contains(&10));
        // Evicting frame 10 from the cache allows clean re-admission.
        cache.insert(FrameResource {
            key: test_request(&identity, 11).key,
            byte_len: 64,
            payload: Arc::new(vec![2u8; 64]),
        });
        assert!(!cache.contains(&key));
        assert!(queue.lock().unwrap().admit(req));
    }

    #[test]
    fn stale_worker_finishing_after_seek_does_not_clear_new_generation_marker() {
        let identity = test_identity();
        let queue = Arc::new(Mutex::new(FrameQueue::new(16, identity.clone())));
        let req = test_request(&identity, 10);

        assert!(queue.lock().unwrap().admit(req.clone()));
        let (popped_old, guard_old) = FrameQueue::pop(&queue).expect("gen-0 pop");
        assert_eq!(popped_old.key.frame, 10);

        // Seek cancels generation 0 and advances the queue generation, then re-admits frame 10.
        {
            let mut q = queue.lock().unwrap();
            q.cancel_all();
            assert!(q.admit(req.clone()));
            assert!(q.queued.contains(&10));
        }

        // Pre-seek worker finishes (even with a failure) and must not disturb generation 1.
        guard_old.finish(false);
        {
            let mut q = queue.lock().unwrap();
            assert!(q.queued.contains(&10));
            assert!(q.failed.is_empty());
            assert!(!q.admit(req));
        }

        // The generation-1 worker pops and retires frame 10 normally.
        let (popped_new, guard_new) = FrameQueue::pop(&queue).expect("gen-1 pop");
        assert_eq!(popped_new.key.frame, 10);
        guard_new.finish(true);
        assert!(!queue.lock().unwrap().queued.contains(&10));
    }
}
