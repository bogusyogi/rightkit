//! The process's own recorder: live samples, one minute [`Window`] from them with the process, gauge,
//! request, command and setting-change records, the roll-up to the coarser tiers, and the series
//! record a host logs each minute. The host names its process, folder, gauge groups and settings.

use std::collections::{BTreeMap, VecDeque};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rightkit_child_process::{PidUsage, ProcessThreads, ProcessUsage};
use rightkit_daemon::metrics::{HostMetrics, LATENCY_BOUNDS_MS, latency_bucket};
use rightkit_daemon::thread_window::thread_window;
use serde_json::{Value, json};

use crate::{CliRun, Gauge, Operation, Own, Process, Tier, Window, report};

/// How often a live sample is taken.
pub const SAMPLE_EVERY: Duration = Duration::from_secs(10);
/// Live samples per minute window.
const SAMPLES: u32 = 6;
const TOP_THREADS: usize = 5;
const LIVE_SAMPLES: usize = 360;
const MB: u64 = 1024 * 1024;
const CLI_TAIL_BYTES: u64 = 256 * 1024;

/// What the application supplies to [`run`].
pub struct RecorderHost {
    /// The name this process's figures are recorded under.
    pub process: &'static str,
    /// The state folder; records go to its [`crate::folder`].
    pub state: fn() -> PathBuf,
    /// The app's own figures for one series record: an object of named groups.
    pub gauges: fn() -> Value,
    /// Which of those groups become gauges, one per numeric field.
    pub groups: &'static [&'static str],
    /// Heap bytes and blocks by area name.
    pub heap_areas: fn() -> Vec<(&'static str, u64, u64)>,
    /// The allocator's bytes in use and held.
    pub heap_totals: fn() -> Option<(u64, u64)>,
    /// The settings as published now, from the state folder.
    pub knobs: fn(&Path) -> BTreeMap<String, Value>,
    /// The settings whose changes are recorded, in order.
    pub knob_keys: fn() -> Vec<&'static str>,
    pub series_event: &'static str,
    pub log: fn(&str, Value),
    pub step_failed: fn(&str, std::io::Error),
}

static LIVE: Mutex<VecDeque<Value>> = Mutex::new(VecDeque::new());

pub fn live() -> Value {
    let held = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    json!({ "samples": held.iter().cloned().collect::<Vec<_>>() })
}

fn read_self() -> Option<PidUsage> {
    rightkit_child_process::process_usage_of(NonZeroU32::new(std::process::id())?).ok()
}

fn since(earlier: Option<u64>, later: Option<u64>) -> Option<u64> {
    Some(later?.saturating_sub(earlier?))
}

fn cpu_ms(earlier: &ProcessUsage, later: &ProcessUsage) -> u64 {
    ((later.cpu_seconds - earlier.cpu_seconds).max(0.0) * 1000.0).round() as u64
}

fn micros(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_micros()).unwrap_or(u64::MAX)
}

#[derive(Default)]
struct Peaks {
    footprint: Option<u64>,
    threads: Option<u64>,
    handles: Option<u64>,
    inflight: Option<u64>,
    connections: Option<u64>,
}

struct Recorder {
    host_app: &'static RecorderHost,
    generation: String,
    since_ms: u64,
    ticked: Instant,
    measured: Duration,
    started: Option<ProcessUsage>,
    sampled: Option<ProcessUsage>,
    peaks: Peaks,
    host: HostMetrics,
    knobs: Option<BTreeMap<String, Value>>,
    rolled: Option<u64>,
    sampling_us: u64,
}

impl Recorder {
    fn new(host_app: &'static RecorderHost) -> Self {
        let now = crate::now_ms();
        let usage = read_self().map(|read| read.usage);
        Recorder {
            host_app,
            generation: format!("{}:{now}", std::process::id()),
            since_ms: now,
            ticked: Instant::now(),
            measured: Duration::ZERO,
            started: usage,
            sampled: usage,
            peaks: Peaks::default(),
            host: HostMetrics::default(),
            knobs: None,
            rolled: None,
            sampling_us: 0,
        }
    }

    fn sample(&mut self, host: Option<&HostMetrics>) {
        let began = Instant::now();
        let elapsed = began.duration_since(self.ticked).min(SAMPLE_EVERY * 2);
        self.measured = self.measured.saturating_add(elapsed);
        self.ticked = began;
        let read = read_self();
        let handles = rightkit_sys::process::handle_count();
        let footprint = read.map(|read| read.usage.footprint_bytes / MB);
        let threads = read.and_then(|read| read.thread_count).map(u64::from);
        self.peaks.footprint = self.peaks.footprint.max(footprint);
        self.peaks.threads = self.peaks.threads.max(threads);
        self.peaks.handles = self.peaks.handles.max(handles);
        if let Some(host) = host {
            self.peaks.inflight = self.peaks.inflight.max(Some(host.inflight as u64));
            self.peaks.connections = self.peaks.connections.max(Some(host.connections as u64));
        }
        let cpu = self
            .sampled
            .zip(read)
            .map(|(earlier, read)| cpu_ms(&earlier, &read.usage));
        self.sampled = read.map(|read| read.usage);
        let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        if live.len() == LIVE_SAMPLES {
            live.pop_front();
        }
        live.push_back(json!({
            "ts": crate::now_ms(),
            "cpuMs": cpu,
            "footprintMb": footprint,
            "rssMb": read.map(|read| read.usage.resident_bytes / MB),
            "threads": threads,
            "handles": handles,
        }));
        self.sampling_us = self.sampling_us.saturating_add(micros(began));
    }

    fn minute(&mut self, series: &Value, host: Option<HostMetrics>) {
        let began = Instant::now();
        let now = crate::now_ms();
        let dir = crate::folder(&(self.host_app.state)());
        let seconds = self.measured.as_secs();
        self.measured = self.measured.saturating_sub(Duration::from_secs(seconds));
        let mut window = Window {
            v: crate::SCHEMA,
            build: crate::build(),
            ts: self.since_ms,
            w: seconds,
            ..Window::default()
        };
        self.process(&mut window, seconds);
        self.gauges(&mut window, series, host.as_ref());
        if let Some(host) = host {
            self.requests(&mut window, host);
        }
        commands(self.host_app, &mut window, &dir, self.since_ms, now);
        self.mark_knobs(&dir, now);
        window.own = Some(Own {
            us: std::mem::take(&mut self.sampling_us).saturating_add(micros(began)),
            bytes: serde_json::to_vec(&window).map_or(0, |line| line.len() as u64),
        });
        if let Err(error) = crate::append(&Tier::Minute.store(&dir), &window) {
            write_failed(self.host_app, error);
        }
        self.since_ms = now;
        self.peaks = Peaks::default();
        let quarter = now / Tier::Quarter.width_ms();
        if self.rolled != Some(quarter) {
            self.rolled = Some(quarter);
            roll(self.host_app, dir, now);
        }
    }

    fn process(&mut self, window: &mut Window, seconds: u64) {
        let Some(read) = read_self() else {
            self.started = None;
            return;
        };
        let now = read.usage;
        let footprint = now.footprint_bytes / MB;
        let threads = read.thread_count.map(u64::from);
        let handles = rightkit_sys::process::handle_count();
        let earlier = self.started.replace(now);
        let delta = |pick: fn(&ProcessUsage) -> Option<u64>| {
            since(earlier.as_ref().and_then(pick), pick(&now))
        };
        window.p.insert(
            self.host_app.process.into(),
            Process {
                g: self.generation.clone(),
                w: seconds,
                cpu: earlier.map(|earlier| cpu_ms(&earlier, &now)),
                fp: Some([footprint, self.peaks.footprint.unwrap_or(0).max(footprint)]),
                rss: Some(now.resident_bytes / MB),
                rd: delta(|usage| usage.disk_read_bytes),
                wr: delta(|usage| usage.disk_write_bytes),
                wk: delta(|usage| usage.wakeups_total),
                thr: threads.map(|last| [last, self.peaks.threads.unwrap_or(0).max(last)]),
                h: handles.map(|last| [last, self.peaks.handles.unwrap_or(0).max(last)]),
            },
        );
    }

    fn gauges(&self, window: &mut Window, series: &Value, host: Option<&HostMetrics>) {
        let mut put = |name: String, last: u64, max: u64| {
            window.q.insert(
                name,
                Gauge {
                    l: last,
                    m: max.max(last),
                },
            );
        };
        for (area, bytes, blocks) in (self.host_app.heap_areas)() {
            put(format!("heap.{area}"), bytes, bytes);
            put(format!("blocks.{area}"), blocks, blocks);
        }
        if let Some((in_use, held)) = (self.host_app.heap_totals)() {
            put("allocator.inUse".into(), in_use, in_use);
            put("allocator.held".into(), held, held);
        }
        for group in self.host_app.groups {
            for (key, value) in series[*group].as_object().into_iter().flatten() {
                if let Some(value) = value.as_u64() {
                    put(format!("{group}.{key}"), value, value);
                }
            }
        }
        if let Some(host) = host {
            put(
                "daemon.inflight".into(),
                host.inflight as u64,
                self.peaks.inflight.unwrap_or(0),
            );
            put(
                "daemon.connections".into(),
                host.connections as u64,
                self.peaks.connections.unwrap_or(0),
            );
            let limit = host.connection_limit as u64;
            put("daemon.connectionLimit".into(), limit, limit);
            let refused = host
                .connections_refused
                .saturating_sub(self.host.connections_refused);
            put("daemon.refused".into(), refused, refused);
        }
    }

    fn requests(&mut self, window: &mut Window, host: HostMetrics) {
        for (method, now) in &host.methods {
            let earlier = self.host.methods.get(method).cloned().unwrap_or_default();
            let count = now.requests.saturating_sub(earlier.requests);
            if count == 0 {
                continue;
            }
            let errors = now
                .errors
                .iter()
                .map(|(code, total)| {
                    let before = earlier.errors.get(code).copied().unwrap_or(0);
                    (code.clone(), total.saturating_sub(before))
                })
                .filter(|(_, count)| *count > 0)
                .collect();
            window.o.insert(
                method.clone(),
                Operation {
                    n: count,
                    e: errors,
                    b: now
                        .latency_buckets
                        .iter()
                        .zip(earlier.latency_buckets.iter())
                        .map(|(total, before)| total.saturating_sub(*before))
                        .collect(),
                    s: now.total_micros.saturating_sub(earlier.total_micros) / 1000,
                    x: (now.max_micros > earlier.max_micros).then_some(now.max_micros / 1000),
                },
            );
        }
        self.host = host;
    }

    fn mark_knobs(&mut self, dir: &std::path::Path, now: u64) {
        let current = (self.host_app.knobs)(&(self.host_app.state)());
        if let Some(earlier) = &self.knobs {
            for key in (self.host_app.knob_keys)() {
                let (from, to) = (earlier.get(key), current.get(key));
                if from == to {
                    continue;
                }
                (self.host_app.log)(
                    "settings.changed",
                    json!({ "key": key, "from": from, "to": to }),
                );
                let record =
                    json!({ "kind": "knob", "key": key, "from": from, "to": to, "ts": now });
                if let Err(error) = crate::append(&crate::runs_store(dir), &record) {
                    write_failed(self.host_app, error);
                }
            }
        }
        self.knobs = Some(current);
    }
}

fn commands(
    host_app: &RecorderHost,
    window: &mut Window,
    dir: &std::path::Path,
    from: u64,
    to: u64,
) {
    let tail = match crate::cli_store(dir).tail_bytes(CLI_TAIL_BYTES) {
        Ok(tail) => tail,
        Err(error) => {
            (host_app.step_failed)("measure.read_failed", error);
            return;
        }
    };
    let text = String::from_utf8_lossy(&tail);
    let runs = text
        .lines()
        .filter_map(|line| serde_json::from_str::<CliRun>(line).ok())
        .filter(|run| run.ts >= from && run.ts < to);
    for run in runs {
        let mut buckets = vec![0; LATENCY_BOUNDS_MS.len() + 1];
        buckets[latency_bucket(run.ms)] = 1;
        let errors = (run.exit != 0)
            .then(|| (format!("exit{}", run.exit), 1))
            .into_iter()
            .collect();
        window
            .o
            .entry(format!("cli.{}", run.cmd))
            .or_default()
            .merge(&Operation {
                n: 1,
                e: errors,
                b: buckets,
                s: run.ms,
                x: Some(run.ms),
            });
    }
}

fn roll(host_app: &RecorderHost, dir: PathBuf, now: u64) {
    for (from, to) in [(Tier::Minute, Tier::Quarter), (Tier::Quarter, Tier::Hour)] {
        if let Err(error) = report::roll(&dir, from, to, now) {
            write_failed(host_app, error);
        }
    }
}

fn write_failed(host_app: &RecorderHost, error: std::io::Error) {
    (host_app.step_failed)("measure.write_failed", error);
}

/// Samples every [`SAMPLE_EVERY`] and writes one minute window and one series record every six
/// samples. Never returns; the host gives it a thread of its own.
pub fn run(host_app: &'static RecorderHost, host: impl Fn() -> Option<HostMetrics>) -> ! {
    let started = Instant::now();
    let mut previous: Option<(Instant, ProcessThreads)> = None;
    let mut recorder = Recorder::new(host_app);
    loop {
        for _ in 0..SAMPLES {
            rightkit_wait::named("memory_series run pause").settle(SAMPLE_EVERY);
            recorder.sample(host().as_ref());
        }
        let snapshot = rightkit_child_process::process_usage_with_threads().ok();
        let now = Instant::now();
        let mut entry = line(host_app, started, snapshot.as_ref());
        if let (Some((at, earlier)), Some(current)) = (previous.as_ref(), snapshot.as_ref()) {
            entry["window"] = thread_window(earlier, current, now.duration_since(*at), TOP_THREADS);
        }
        recorder.minute(&entry, host());
        (host_app.log)(host_app.series_event, entry);
        previous = snapshot.map(|current| (now, current));
    }
}

fn line(host_app: &RecorderHost, started: Instant, snapshot: Option<&ProcessThreads>) -> Value {
    let (footprint_mb, rss_mb, threads) = match snapshot {
        Some(snapshot) => (
            Some(snapshot.usage.footprint_bytes / MB),
            Some(snapshot.usage.resident_bytes / MB),
            Some(snapshot.threads.len()),
        ),
        None => match rightkit_child_process::process_usage() {
            Ok(usage) => (
                Some(usage.footprint_bytes / MB),
                Some(usage.resident_bytes / MB),
                None,
            ),
            Err(_) => (None, None, None),
        },
    };
    let mut entry = json!({
        "uptimeS": started.elapsed().as_secs(),
        "footprintMb": footprint_mb,
        "rssMb": rss_mb,
        "threads": threads,
        "handles": rightkit_sys::process::handle_count(),
    });
    if let (Some(fields), Value::Object(groups)) = (entry.as_object_mut(), (host_app.gauges)()) {
        fields.extend(groups);
    }
    entry
}
