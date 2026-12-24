//! The Windows readers behind a machine card: processor times, memory, fixed and removable
//! drives (with the USB bus check), hardware adapters, the busiest GPU's 3D share through PDH, the
//! GPU temperature helper process and the ACPI thermal zone.
//!
//! The host gives its switches, its helper process and its log through [`Host`]. The slow readers
//! run on threads that sample faster while somebody watches ([`watched`]).

use crate::machine_gauges::{self as gauges, AdapterCounters as Iface};
pub use crate::machine_gauges::{MemInfo, NetRate, PressureHold, Reading, Volume as Drive};
use rightkit_child_process::OwnedChild;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDiskFreeSpaceExW,
    GetDriveTypeW, GetLogicalDrives, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PDH_NO_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
    PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::core::{Error, PCWSTR};

const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOVABLE: u32 = 2;

/// What the application supplies to the readers.
pub struct Host {
    /// Names the sampler threads: `<prefix>-sensors`, `<prefix>-drives` and so on.
    pub thread_prefix: &'static str,
    pub network_sampling: fn() -> bool,
    pub drive_sampling: fn() -> bool,
    pub gpu_temperature: fn() -> bool,
    /// Starts the helper that prints one `celsius fans power` line per reading until its input
    /// closes, with its output piped.
    pub gpu_helper: fn() -> Option<OwnedChild>,
    /// An event name with its fields.
    pub log: fn(&str, &[(&str, &str)]),
    /// A failed Win32 call: operation, error, context.
    pub win32_error: fn(&str, &Error, &str),
}

#[derive(Default)]
struct Latch(bool);

#[derive(PartialEq, Eq)]
enum Transition {
    Failed,
    Recovered,
    Unchanged,
}

impl Latch {
    const fn new() -> Self {
        Self(false)
    }

    fn observe(&mut self, failed: bool) -> Transition {
        match (std::mem::replace(&mut self.0, failed), failed) {
            (false, true) => Transition::Failed,
            (true, false) => Transition::Recovered,
            _ => Transition::Unchanged,
        }
    }
}

/// The busy share between two `(idle, kernel, user)` processor time readings; kernel time
/// includes idle time.
pub fn cpu_fraction(previous: Option<(u64, u64, u64)>, current: (u64, u64, u64)) -> Option<f32> {
    let (pi, pk, pu) = previous?;
    let total = current
        .1
        .saturating_sub(pk)
        .saturating_add(current.2.saturating_sub(pu));
    if total == 0 {
        return None;
    }
    let idle = current.0.saturating_sub(pi);
    let busy = total.saturating_sub(idle);
    Some((busy as f32 / total as f32).clamp(0.0, 1.0))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fan {
    Rpm(u32),
    Percent(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Temp {
    pub source: &'static str,
    pub celsius: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Machine {
    pub cpu: Option<f32>,
    pub cores: u32,
    pub memory: Option<MemInfo>,
    pub drives: Vec<Drive>,
    pub gpu: Reading<f32>,
    pub network: Reading<NetRate>,
    pub temperature: Reading<Vec<Temp>>,
    pub fans: Reading<Vec<Fan>>,
    pub gpu_milliwatts: Option<u32>,
}

impl Machine {
    pub fn memory_fraction(&self) -> Option<f32> {
        self.memory.map(|m| m.used_fraction())
    }

    pub fn system_drive(&self) -> Option<&Drive> {
        self.drives.iter().find(|d| d.system)
    }

    pub fn disk_fraction(&self) -> Option<f32> {
        self.system_drive().map(Drive::used_fraction)
    }

    /// The share used of the first external disk.
    pub fn external_fraction(&self) -> Option<f32> {
        self.drives
            .iter()
            .find(|d| d.external)
            .map(Drive::used_fraction)
    }

    /// The share used of the first further internal disk.
    pub fn second_internal_fraction(&self) -> Option<f32> {
        self.drives
            .iter()
            .find(|d| !d.system && !d.external)
            .map(Drive::used_fraction)
    }
}

pub struct Sampler {
    host: &'static Host,
    pressure: PressureHold,
    previous_times: Option<(u64, u64, u64)>,
    cpu: Latch,
    memory: Latch,
    disk: Latch,
}

impl Sampler {
    pub const fn new(host: &'static Host) -> Self {
        Self {
            host,
            pressure: PressureHold::new(),
            previous_times: None,
            cpu: Latch::new(),
            memory: Latch::new(),
            disk: Latch::new(),
        }
    }

    pub fn sample(&mut self) -> Machine {
        let host = self.host;
        let cpu = match read_cpu_times() {
            Ok(current) => {
                note(host, &mut self.cpu, "GetSystemTimes", "cpu");
                let value = cpu_fraction(self.previous_times, current);
                self.previous_times = Some(current);
                value
            }
            Err(error) => {
                if self.cpu.observe(true) == Transition::Failed {
                    (host.win32_error)("GetSystemTimes", &error, "cpu");
                }
                self.previous_times = None;
                None
            }
        };
        let memory = match read_memory() {
            Ok(info) => {
                note(host, &mut self.memory, "GlobalMemoryStatusEx", "memory");
                Some(info)
            }
            Err(error) => {
                if self.memory.observe(true) == Transition::Failed {
                    (host.win32_error)("GlobalMemoryStatusEx", &error, "memory");
                }
                None
            }
        };
        let pressure = memory.and_then(|m| m.pressure_after(self.pressure.level()));
        if self.pressure.report(pressure) {
            (host.log)(
                "memory_pressure",
                &[("level", pressure.unwrap_or("unknown"))],
            );
        }
        let drives = read_drives(host);
        let disk_failed = !drives.iter().any(|d| d.system);
        match self.disk.observe(disk_failed) {
            Transition::Failed => (host.log)(
                "sampler_failed",
                &[("op", "GetDiskFreeSpaceExW"), ("ctx", "system_drive")],
            ),
            Transition::Recovered => (host.log)(
                "sampler_recovered",
                &[("op", "GetDiskFreeSpaceExW"), ("ctx", "disk")],
            ),
            Transition::Unchanged => {}
        }
        start_extras(host);
        let extras = EXTRAS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Machine {
            cpu: cpu.map(|v| v.clamp(0.0, 1.0)),
            cores: std::thread::available_parallelism()
                .map(|n| n.get() as u32)
                .unwrap_or(0),
            memory,
            drives,
            gpu: extras.gpu,
            network: extras.network,
            temperature: with_cpu_temperature(host, extras.temperature),
            fans: extras.fans,
            gpu_milliwatts: extras.gpu_milliwatts,
        }
    }
}

#[derive(Clone)]
struct Extras {
    gpu: Reading<f32>,
    network: Reading<NetRate>,
    temperature: Reading<Vec<Temp>>,
    fans: Reading<Vec<Fan>>,
    gpu_milliwatts: Option<u32>,
}

static EXTRAS: Mutex<Extras> = Mutex::new(Extras {
    gpu: Reading::Pending,
    network: Reading::Pending,
    temperature: Reading::Pending,
    fans: Reading::Pending,
    gpu_milliwatts: None,
});
static EXTRAS_START: Once = Once::new();

fn start_extras(host: &'static Host) {
    EXTRAS_START.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name(format!("{}-sensors", host.thread_prefix))
            .spawn(move || extras_loop(host));
        if spawned.is_err() {
            (host.log)(
                "sampler_failed",
                &[("op", "spawn"), ("ctx", "sensors_thread")],
            );
            let mut extras = EXTRAS.lock().unwrap_or_else(PoisonError::into_inner);
            extras.gpu = Reading::Unavailable;
            extras.network = Reading::Unavailable;
            extras.temperature = Reading::Unavailable;
            extras.fans = Reading::Unavailable;
        }
    });
}

const EXTRAS_PACE: Duration = Duration::from_secs(2);
const EXTRAS_IDLE_PACE: Duration = Duration::from_secs(10);

static EXTRAS_THREAD: OnceLock<std::thread::Thread> = OnceLock::new();

fn extras_loop(host: &'static Host) {
    EXTRAS_THREAD.get_or_init(std::thread::current);
    let mut gpu_latch = Latch::new();
    let mut net_latch = Latch::new();
    let mut temp_latch = Latch::new();
    let mut previous: Option<(Instant, Vec<Iface>)> = None;
    let mut helper: Option<GpuHelper> = None;
    let mut helper_failed = false;
    let mut temperature = Reading::Unavailable;
    let mut fans: Reading<Vec<Fan>> = Reading::Unavailable;
    let mut gpu_milliwatts = None;
    let mut gpu_query: Option<GpuQuery> = None;
    let mut gpu_before: Reading<f32> = Reading::Pending;
    loop {
        let taken = Instant::now();
        let net_on = (host.network_sampling)();
        let current = if net_on {
            gauges::read_hardware_adapters().map(|adapters| {
                adapters
                    .into_iter()
                    .filter(|adapter| adapter.up)
                    .map(|adapter| adapter.counters)
                    .collect::<Vec<Iface>>()
            })
        } else {
            None
        };
        let network = match &current {
            Some(now) => {
                let rate = previous
                    .as_ref()
                    .and_then(|(at, before)| net_rate(before, now, taken.duration_since(*at)));
                match rate {
                    Some(rate) => Reading::Value(rate),
                    None if now.is_empty() => Reading::Unavailable,
                    None => Reading::Pending,
                }
            }
            None if !net_on => Reading::Pending,
            None => Reading::Unavailable,
        };
        let net_failed = net_on && matches!(network, Reading::Unavailable);
        log_transition(
            host,
            net_latch.observe(net_failed),
            "GetIfTable2",
            "network",
        );
        previous = current.map(|now| (taken, now));

        let gpu = match read_gpu(&mut gpu_query) {
            Ok(Some(share)) => Reading::Value(share),
            Ok(None) => gpu_before.clone(),
            Err(_) => Reading::Unavailable,
        };
        gpu_before = gpu.clone();
        log_transition(
            host,
            gpu_latch.observe(matches!(gpu, Reading::Unavailable)),
            "PdhGetFormattedCounterArrayW",
            "gpu",
        );
        let wanted = looked_at() && (host.gpu_temperature)();
        if wanted && helper.is_none() && !helper_failed {
            helper = GpuHelper::start(host);
            helper_failed = helper.is_none();
            if helper.is_some() {
                temperature = Reading::Pending;
                fans = Reading::Pending;
            }
        }
        if let Some(running) = &helper {
            if let Some(line) = running.latest() {
                temperature = match line.celsius {
                    Some(celsius) => Reading::Value(vec![Temp {
                        source: "GPU",
                        celsius,
                    }]),
                    None => Reading::Unavailable,
                };
                fans = if line.fans.is_empty() {
                    Reading::Unavailable
                } else {
                    Reading::Value(line.fans)
                };
                gpu_milliwatts = line.milliwatts;
            }
            if running.ended() {
                helper_failed = true;
            }
        }
        if helper.is_some() && (!wanted || helper_failed) {
            helper = None;
            temperature = Reading::Unavailable;
            fans = Reading::Unavailable;
            gpu_milliwatts = None;
        }
        log_transition(
            host,
            temp_latch.observe(helper_failed),
            "gpu-temperature",
            "gpu_temperature",
        );
        {
            let mut extras = EXTRAS.lock().unwrap_or_else(PoisonError::into_inner);
            extras.gpu = gpu;
            extras.network = network;
            extras.temperature = temperature.clone();
            extras.fans = fans.clone();
            extras.gpu_milliwatts = gpu_milliwatts;
        }
        std::thread::park_timeout(if looked_at() {
            EXTRAS_PACE
        } else {
            EXTRAS_IDLE_PACE
        });
    }
}

/// How the helper is run: `program`'s `gpu-temperature` verb, a reading every three seconds, with
/// its input and output piped.
pub fn gpu_helper_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut command = rightkit_child_process::command_std(program);
    command
        .args(["gpu-temperature", "--every", "3"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    command
}

fn log_transition(host: &Host, transition: Transition, op: &str, ctx: &str) {
    match transition {
        Transition::Failed => (host.log)("sampler_failed", &[("op", op), ("ctx", ctx)]),
        Transition::Recovered => (host.log)("sampler_recovered", &[("op", op), ("ctx", ctx)]),
        Transition::Unchanged => {}
    }
}

const LOOK_LASTS: Duration = Duration::from_secs(20);

static SEEN: Mutex<Option<Instant>> = Mutex::new(None);

/// Somebody is looking at the readings now: sample at the fast pace for a while.
pub fn watched() {
    let first_look = {
        let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
        let first_look = !seen.is_some_and(|at| at.elapsed() < LOOK_LASTS);
        *seen = Some(Instant::now());
        first_look
    };
    if let (true, Some(thread)) = (first_look, EXTRAS_THREAD.get()) {
        thread.unpark();
    }
    if let (true, Some(thread)) = (first_look, CPU_TEMPERATURE_THREAD.get()) {
        thread.unpark();
    }
}

fn looked_at() -> bool {
    SEEN.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some_and(|at| at.elapsed() < LOOK_LASTS)
}

const REAP_BOUND: Duration = Duration::from_secs(5);

#[derive(Clone)]
struct HelperLine {
    celsius: Option<f32>,
    fans: Vec<Fan>,
    milliwatts: Option<u32>,
}

impl HelperLine {
    fn parse(line: &str) -> Self {
        let mut parts = line.split_whitespace();
        let celsius = parts
            .next()
            .and_then(|t| t.parse::<f32>().ok())
            .filter(|celsius| (0.0..=150.0).contains(celsius));
        let fans = parts
            .next()
            .unwrap_or("-")
            .split(',')
            .filter_map(|token| {
                let n = token.get(1..)?.parse::<u32>().ok()?;
                match token.as_bytes().first()? {
                    b'r' if n <= 100_000 => Some(Fan::Rpm(n)),
                    b'p' if n <= 100 => Some(Fan::Percent(n)),
                    _ => None,
                }
            })
            .collect();
        let milliwatts = parts
            .next()
            .and_then(|token| token.strip_prefix('w')?.parse::<u32>().ok())
            .filter(|milliwatts| *milliwatts <= 2_000_000);
        Self {
            celsius,
            fans,
            milliwatts,
        }
    }
}

struct GpuHelper {
    host: &'static Host,
    child: OwnedChild,
    latest: Arc<Mutex<Option<HelperLine>>>,
    ended: Arc<AtomicBool>,
}

impl GpuHelper {
    fn start(host: &'static Host) -> Option<Self> {
        let mut child = (host.gpu_helper)()?;
        let output = child.take_stdout()?;
        let latest = Arc::new(Mutex::new(None));
        let ended = Arc::new(AtomicBool::new(false));
        let (kept, done) = (Arc::clone(&latest), Arc::clone(&ended));
        let reader = std::thread::Builder::new()
            .name(format!("{}-gpu-temperature", host.thread_prefix))
            .spawn(move || {
                for line in BufReader::new(output).lines().map_while(Result::ok) {
                    *kept.lock().unwrap_or_else(PoisonError::into_inner) =
                        Some(HelperLine::parse(&line));
                }
                done.store(true, Ordering::Relaxed);
            });
        if reader.is_err() {
            if let Err(error) = child.terminate_tree_bounded(REAP_BOUND) {
                note_reap_failure(host, &error);
            }
            return None;
        }
        Some(Self {
            host,
            child,
            latest,
            ended,
        })
    }

    fn latest(&self) -> Option<HelperLine> {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }
}

impl Drop for GpuHelper {
    fn drop(&mut self) {
        drop(self.child.take_stdin());
        if let Err(error) = self.child.terminate_tree_bounded(REAP_BOUND) {
            note_reap_failure(self.host, &error);
        }
    }
}

fn note_reap_failure(host: &Host, error: &std::io::Error) {
    (host.log)(
        "sampler_failed",
        &[("op", "terminate_gpu_helper"), ("ctx", &error.to_string())],
    );
}

fn net_rate(before: &[Iface], now: &[Iface], elapsed: Duration) -> Option<NetRate> {
    gauges::net_rate(before, now, elapsed)
}

struct GpuQuery {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    opened: Instant,
}

const GPU_QUERY_LIFE: Duration = Duration::from_secs(600);

impl GpuQuery {
    fn open() -> Result<Self, u32> {
        let mut query = PDH_HQUERY(std::ptr::null_mut());
        // SAFETY: a null data source is allowed (real-time data), and `query` is a valid
        // out-pointer for the new query handle.
        let status = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
        if status != 0 {
            return Err(status);
        }
        let mut opened = Self {
            query,
            counter: PDH_HCOUNTER(std::ptr::null_mut()),
            opened: Instant::now(),
        };
        let path: Vec<u16> = "\\GPU Engine(*engtype_3D)\\Utilization Percentage"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `query` is the open query handle owned by `opened`, `path` is NUL-terminated
        // and outlives the call, and `opened.counter` is a valid out-pointer.
        let status =
            unsafe { PdhAddEnglishCounterW(query, PCWSTR(path.as_ptr()), 0, &mut opened.counter) };
        if status != 0 {
            return Err(status);
        }
        // SAFETY: `query` is the open query handle owned by `opened`.
        let status = unsafe { PdhCollectQueryData(query) };
        if status != 0 {
            return Err(status);
        }
        Ok(opened)
    }
}

impl Drop for GpuQuery {
    fn drop(&mut self) {
        // SAFETY: `self.query` is a query handle opened by `PdhOpenQueryW` and closed only
        // here, when its owner is dropped.
        unsafe { PdhCloseQuery(self.query) };
    }
}

fn read_gpu(kept: &mut Option<GpuQuery>) -> Result<Option<f32>, u32> {
    if kept
        .as_ref()
        .is_some_and(|open| open.opened.elapsed() >= GPU_QUERY_LIFE)
    {
        *kept = None;
    }
    let Some(open) = kept.as_ref() else {
        *kept = Some(GpuQuery::open()?);
        return Ok(None);
    };
    let result = gpu_in(open.query, open.counter);
    if result.is_err() {
        *kept = None;
    }
    result.map(Some)
}

fn gpu_in(query: PDH_HQUERY, counter: PDH_HCOUNTER) -> Result<f32, u32> {
    // SAFETY: `query` is an open query handle, kept alive by the `GpuQuery` that owns it.
    let status = unsafe { PdhCollectQueryData(query) };
    if status != 0 {
        return Err(status);
    }
    let mut size = 0u32;
    let mut count = 0u32;
    // SAFETY: `counter` belongs to the open query; `size` and `count` are valid out-pointers
    // and a null buffer is the documented way to ask for the size needed.
    let status = unsafe {
        PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None)
    };
    if status == PDH_NO_DATA {
        return Ok(0.0);
    }
    if status != PDH_MORE_DATA {
        return Err(status);
    }
    let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
    let items = buffer.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
    // SAFETY: `items` points into `buffer`, which is 8-byte aligned and `size` bytes long as
    // PDH asked; `size` and `count` are valid out-pointers.
    let status = unsafe {
        PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, Some(items))
    };
    if status != 0 {
        return Err(status);
    }
    // SAFETY: PDH filled `count` items inside `buffer`, which outlives this borrow.
    let items = unsafe { std::slice::from_raw_parts(items, count as usize) };
    let mut per_adapter: HashMap<String, f64> = HashMap::new();
    for item in items {
        if item.FmtValue.CStatus > 1 {
            continue;
        }
        // SAFETY: `szName` points at the NUL-terminated name PDH stored after the items in
        // `buffer`, which is still alive.
        let name = unsafe { item.szName.to_string() }.unwrap_or_default();
        // SAFETY: the counter was formatted with `PDH_FMT_DOUBLE` and `CStatus` was checked
        // above, so `doubleValue` is the member PDH wrote.
        let value = unsafe { item.FmtValue.Anonymous.doubleValue };
        *per_adapter.entry(adapter_of(&name)).or_default() += value.max(0.0);
    }
    let busiest = per_adapter.values().copied().fold(0.0f64, f64::max);
    Ok((busiest / 100.0).clamp(0.0, 1.0) as f32)
}

fn adapter_of(instance: &str) -> String {
    let start = instance.find("luid_").unwrap_or(0);
    let tail = &instance[start..];
    let end = tail.find("_phys").unwrap_or(tail.len());
    tail[..end].to_string()
}

fn note(host: &Host, latch: &mut Latch, op: &str, ctx: &str) {
    if latch.observe(false) == Transition::Recovered {
        (host.log)("sampler_recovered", &[("op", op), ("ctx", ctx)]);
    }
}

fn read_cpu_times() -> Result<(u64, u64, u64), Error> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: the three FILETIME out-pointers are valid, distinct locals.
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }?;
    Ok((filetime(idle), filetime(kernel), filetime(user)))
}

fn filetime(value: FILETIME) -> u64 {
    ((value.dwHighDateTime as u64) << 32) | value.dwLowDateTime as u64
}

fn read_memory() -> Result<MemInfo, Error> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is a valid MEMORYSTATUSEX with `dwLength` set to its size.
    unsafe { GlobalMemoryStatusEx(&mut status) }?;
    Ok(MemInfo {
        total: status.ullTotalPhys,
        available: status.ullAvailPhys,
        commit_limit: status.ullTotalPageFile,
        commit_used: status
            .ullTotalPageFile
            .saturating_sub(status.ullAvailPageFile),
        stated_share: None,
    })
}

static DRIVES: Mutex<Option<Vec<Drive>>> = Mutex::new(None);
static DRIVES_START: Once = Once::new();
const DRIVES_EVERY: Duration = Duration::from_secs(30);
const DRIVES_OFF_RECHECK: Duration = Duration::from_secs(5);

pub fn read_drives(host: &'static Host) -> Vec<Drive> {
    DRIVES_START.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name(format!("{}-drives", host.thread_prefix))
            .spawn(move || {
                loop {
                    if !(host.drive_sampling)() {
                        std::thread::sleep(DRIVES_OFF_RECHECK);
                        continue;
                    }
                    let drives = scan_drives(host, false);
                    *DRIVES.lock().unwrap_or_else(PoisonError::into_inner) = Some(drives);
                    std::thread::sleep(DRIVES_EVERY);
                }
            });
        if spawned.is_err() {
            (host.log)(
                "sampler_failed",
                &[("op", "spawn"), ("ctx", "drives_thread")],
            );
        }
    });
    let read = DRIVES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    read.unwrap_or_else(|| {
        if (host.drive_sampling)() {
            scan_drives(host, true)
        } else {
            Vec::new()
        }
    })
}

fn scan_drives(host: &Host, system_only: bool) -> Vec<Drive> {
    let system_letter = std::env::var_os("SystemDrive")
        .and_then(|d| d.to_string_lossy().chars().next())
        .map(|c| c.to_ascii_uppercase())
        .unwrap_or('C');
    // SAFETY: takes no arguments and only reads the logical-drive bitmask.
    let mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for index in 0..26u32 {
        if mask & (1 << index) == 0 {
            continue;
        }
        let letter = char::from(b'A' + index as u8);
        if system_only && letter != system_letter {
            continue;
        }
        let root = format!("{letter}:\\");
        let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is a NUL-terminated root path that outlives the call.
        let kind = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
        if kind != DRIVE_FIXED && kind != DRIVE_REMOVABLE {
            continue;
        }
        let mut free = 0u64;
        let mut total = 0u64;
        // SAFETY: `wide` is NUL-terminated and outlives the call; `free` and `total` are valid
        // out-pointers to distinct locals.
        let read = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                Some(&mut free),
                Some(&mut total),
                None,
            )
        };
        if read.is_ok() && total > 0 {
            drives.push(Drive {
                root,
                total,
                free,
                system: letter == system_letter,
                external: kind == DRIVE_REMOVABLE
                    || (letter != system_letter && on_usb_bus(host, letter)),
            });
        }
    }
    drives
}

const BUS_TYPE_USB: u32 = 7;
const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;

fn on_usb_bus(host: &Host, letter: char) -> bool {
    let path: Vec<u16> = format!("\\\\.\\{letter}:")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: NUL-terminated path; the handle is closed before returning.
    let Ok(handle) = (unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }) else {
        return false;
    };
    let query = [0u32; 3];
    let mut descriptor = [0u8; 1024];
    let answered = device_ioctl(
        handle,
        IOCTL_STORAGE_QUERY_PROPERTY,
        &query,
        &mut descriptor,
    );
    // SAFETY: the handle came from CreateFileW above and is not used again.
    if let Err(error) = unsafe { CloseHandle(handle) } {
        (host.win32_error)("CloseHandle", &error, "on_usb_bus");
    }
    answered
        && u32::from_le_bytes([
            descriptor[28],
            descriptor[29],
            descriptor[30],
            descriptor[31],
        ]) == BUS_TYPE_USB
}

fn device_ioctl<I, O>(handle: HANDLE, code: u32, input: &I, output: &mut O) -> bool {
    let mut returned = 0u32;
    // SAFETY: `handle` is an open device handle; both buffers are live, plain-data values of
    // exactly the sizes passed, and `returned` is a valid out-pointer.
    unsafe {
        DeviceIoControl(
            handle,
            code,
            Some((input as *const I).cast()),
            size_of::<I>() as u32,
            Some((output as *mut O).cast()),
            size_of::<O>() as u32,
            Some(&mut returned),
            None,
        )
    }
    .is_ok()
}

static CPU_TEMPERATURE: Mutex<Option<f32>> = Mutex::new(None);
static CPU_TEMPERATURE_START: Once = Once::new();
static CPU_TEMPERATURE_THREAD: std::sync::OnceLock<std::thread::Thread> =
    std::sync::OnceLock::new();

fn with_cpu_temperature(host: &'static Host, gpu: Reading<Vec<Temp>>) -> Reading<Vec<Temp>> {
    CPU_TEMPERATURE_START.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name(format!("{}-cpu-temp", host.thread_prefix))
            .spawn(move || cpu_temperature_loop(host));
        if spawned.is_err() {
            (host.log)(
                "sampler_failed",
                &[("op", "spawn"), ("ctx", "cpu_temperature_thread")],
            );
        }
    });
    let cpu = *CPU_TEMPERATURE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(celsius) = cpu else {
        return gpu;
    };
    let mut temps = vec![Temp {
        source: "CPU",
        celsius,
    }];
    if let Reading::Value(more) = gpu {
        temps.extend(more);
    }
    Reading::Value(temps)
}

/// Windows PowerShell in the system folder: a bare name could start a program of that name from
/// this app's folder or `PATH`.
fn system_powershell() -> Option<std::path::PathBuf> {
    let mut buffer = [0u16; 260];
    // SAFETY: Windows writes at most the buffer's length and returns how much it wrote.
    let length = unsafe {
        windows::Win32::System::SystemInformation::GetSystemDirectoryW(Some(&mut buffer))
    } as usize;
    let folder = String::from_utf16(buffer.get(..length)?).ok()?;
    (length > 0)
        .then(|| std::path::Path::new(&folder).join("WindowsPowerShell\\v1.0\\powershell.exe"))
}

fn cpu_temperature_loop(host: &Host) {
    const SCRIPT: &str = "$ErrorActionPreference='Stop'; \
        (Get-CimInstance -Namespace root/wmi -ClassName MSAcpi_ThermalZoneTemperature | \
        Measure-Object -Property CurrentTemperature -Maximum).Maximum";
    CPU_TEMPERATURE_THREAD.get_or_init(std::thread::current);
    loop {
        while !looked_at() {
            std::thread::park_timeout(Duration::from_secs(60));
        }
        let options = rightkit_child_process::RunOptions::new(Duration::from_secs(20))
            .stdout_cap(4096)
            .stderr_cap(0);
        let tenths_kelvin = system_powershell()
            .and_then(|program| {
                rightkit_child_process::run(
                    program,
                    ["-NoProfile", "-NonInteractive", "-Command", SCRIPT],
                    &options,
                )
                .ok()
            })
            .filter(|done| !done.timed_out && done.status.success())
            .and_then(|done| String::from_utf8(done.stdout.bytes).ok())
            .and_then(|t| t.trim().parse::<f32>().ok());
        let celsius = tenths_kelvin.map(|t| t / 10.0 - 273.15);
        match celsius.filter(|c| (1.0..150.0).contains(c)) {
            Some(c) => {
                *CPU_TEMPERATURE
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(c);
            }
            None => {
                *CPU_TEMPERATURE
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = None;
                (host.log)(
                    "sampler_failed",
                    &[
                        ("op", "MSAcpi_ThermalZoneTemperature"),
                        ("ctx", "cpu_temperature"),
                    ],
                );
                return;
            }
        }
        std::thread::sleep(CPU_TEMPERATURE_PACE);
    }
}

const CPU_TEMPERATURE_PACE: Duration = Duration::from_secs(120);

/// The published JSON object of one machine sample and battery reading: what is unavailable is
/// left out, a number that is not finite is written as 0. `fan_name` words the n-th fan, from 1.
pub fn published_json(
    machine: Option<&Machine>,
    battery: Reading<crate::monitor::WindowsBattery>,
    fan_name: impl Fn(usize) -> String,
) -> String {
    let number = |value: f64| if value.is_finite() { value } else { 0.0 };
    let quoted = |text: &str| {
        let mut out = String::new();
        rightkit_app_settings::push_json_string(&mut out, text);
        out
    };
    let mut parts: Vec<String> = Vec::new();
    if let Some(machine) = machine {
        if let Reading::Value(rate) = &machine.network {
            let kind = quoted(&rate.kind);
            parts.push(format!(
                "\"network\":{{\"interface\":{kind},\"kind\":{kind},\"down\":{},\"up\":{}}}",
                number(rate.down),
                number(rate.up)
            ));
        }
        if let Reading::Value(fans) = &machine.fans
            && !fans.is_empty()
        {
            let rows: Vec<String> = fans
                .iter()
                .enumerate()
                .map(|(n, fan)| {
                    let name = quoted(&fan_name(n + 1));
                    match fan {
                        Fan::Rpm(rpm) => format!("{{\"name\":{name},\"rpm\":{rpm}}}"),
                        Fan::Percent(pct) => format!("{{\"name\":{name},\"percent\":{pct}}}"),
                    }
                })
                .collect();
            parts.push(format!("\"fans\":[{}]", rows.join(",")));
        }
        if let Reading::Value(temps) = &machine.temperature
            && !temps.is_empty()
        {
            let rows: Vec<String> = temps
                .iter()
                .map(|t| {
                    format!(
                        "{{\"name\":{},\"celsius\":{:.1}}}",
                        quoted(t.source),
                        number(f64::from(t.celsius))
                    )
                })
                .collect();
            parts.push(format!("\"temperatures\":[{}]", rows.join(",")));
        }
        if let Some(pressure) = machine.memory.as_ref().and_then(|m| m.pressure()) {
            parts.push(format!("\"memoryPressure\":\"{pressure}\""));
        }
    }
    if let Reading::Value(battery) = battery {
        let mut extra = String::new();
        if let Some(watts) = battery.watts {
            extra.push_str(&format!(",\"watts\":{:.1}", number(f64::from(watts))));
        }
        if let Some(celsius) = battery.celsius {
            extra.push_str(&format!(",\"celsius\":{:.1}", number(f64::from(celsius))));
        }
        if let Some(minutes) = battery.minutes {
            extra.push_str(&format!(",\"minutes\":{minutes},\"toFull\":false"));
        }
        if let Some(health) = battery.health {
            extra.push_str(&format!(",\"health\":{:.3}", number(f64::from(health))));
        }
        if let Some(cycles) = battery.cycles {
            extra.push_str(&format!(",\"cycles\":{cycles}"));
        }
        parts.push(format!(
            "\"battery\":{{\"percent\":{},\"charging\":{}{extra}}}",
            battery.percent, battery.charging
        ));
    }
    format!("{{{}}}", parts.join(","))
}

#[cfg(test)]
mod latch_tests {
    use super::{Latch, Transition};

    #[test]
    fn latch_reports_edges_only() {
        let mut latch = Latch::new();
        assert!(latch.observe(false) == Transition::Unchanged);
        assert!(latch.observe(true) == Transition::Failed);
        assert!(latch.observe(true) == Transition::Unchanged);
        assert!(latch.observe(false) == Transition::Recovered);
        assert!(latch.observe(false) == Transition::Unchanged);
    }
}

#[cfg(test)]
mod helper_command_tests {
    use super::gpu_helper_command;

    #[test]
    fn the_helper_is_asked_for_a_reading_every_three_seconds() {
        let command = gpu_helper_command("helper.exe");
        assert_eq!(command.get_program(), "helper.exe");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, ["gpu-temperature", "--every", "3"]);
    }
}
