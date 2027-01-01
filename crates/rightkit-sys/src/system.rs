//! System information: processes, memory, CPU, host name, disks and network interfaces.
//!
//! This holds exactly what RightKit's crates read through `sysinfo` 0.40 and no more; each item keeps
//! that library's meaning (see `SYSTEM-MIGRATION.md`), so moving a caller changes the path only.
//! Where this differs on purpose it is stated on the item.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
mod windows_impl;
#[cfg(windows)]
use windows_impl as platform;
#[cfg(unix)]
mod unix;

/// Shortest time between two readings that give a meaningful CPU percentage.
pub const MINIMUM_CPU_UPDATE_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// This platform has no implementation for the request.
    Unsupported,
    Other(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unsupported => f.write_str("not supported on this platform"),
            Error::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Pid(u32);

impl Pid {
    pub fn from_u32(pid: u32) -> Self {
        Pid(pid)
    }

    pub fn as_u32(self) -> u32 {
        self.0
    }
}

impl fmt::Display for Pid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// The pid of this process.
pub fn current_pid() -> Result<Pid, Error> {
    Ok(Pid(std::process::id()))
}

/// The owner of a process: the real user id on Unix, the user's SID on Windows.
#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Uid(pub(crate) u32);

#[cfg(unix)]
impl Deref for Uid {
    type Target = u32;
    fn deref(&self) -> &u32 {
        &self.0
    }
}

/// The owner of a process: the real user id on Unix, the user's SID on Windows.
#[cfg(windows)]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Uid(pub(crate) Vec<u8>);

/// A signal to send to a process. Windows can only do [`Signal::Kill`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Kill,
    Term,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UpdateKind {
    #[default]
    Never,
    Always,
    OnlyIfNotSet,
}

impl UpdateKind {
    pub(crate) fn needs(self, unset: bool) -> bool {
        match self {
            UpdateKind::Never => false,
            UpdateKind::Always => true,
            UpdateKind::OnlyIfNotSet => unset,
        }
    }
}

/// What to read about each process. Identity, name, parent and start time are always read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessRefreshKind {
    pub(crate) cpu: bool,
    pub(crate) memory: bool,
    pub(crate) disk_usage: bool,
    pub(crate) user: UpdateKind,
    pub(crate) exe: UpdateKind,
    pub(crate) cmd: UpdateKind,
    pub(crate) environ: UpdateKind,
    /// Linux lists threads as entries too, as sysinfo does by default.
    pub(crate) tasks: bool,
}

impl ProcessRefreshKind {
    pub fn nothing() -> Self {
        Self {
            cpu: false,
            memory: false,
            disk_usage: false,
            user: UpdateKind::Never,
            exe: UpdateKind::Never,
            cmd: UpdateKind::Never,
            environ: UpdateKind::Never,
            tasks: true,
        }
    }

    pub fn everything() -> Self {
        Self {
            cpu: true,
            memory: true,
            disk_usage: true,
            user: UpdateKind::Always,
            exe: UpdateKind::Always,
            cmd: UpdateKind::Always,
            environ: UpdateKind::Always,
            tasks: true,
        }
    }

    pub fn with_cpu(mut self) -> Self {
        self.cpu = true;
        self
    }
    pub fn with_memory(mut self) -> Self {
        self.memory = true;
        self
    }
    pub fn with_disk_usage(mut self) -> Self {
        self.disk_usage = true;
        self
    }
    pub fn with_user(mut self, kind: UpdateKind) -> Self {
        self.user = kind;
        self
    }
    pub fn with_exe(mut self, kind: UpdateKind) -> Self {
        self.exe = kind;
        self
    }
    pub fn with_cmd(mut self, kind: UpdateKind) -> Self {
        self.cmd = kind;
        self
    }
    pub fn with_environ(mut self, kind: UpdateKind) -> Self {
        self.environ = kind;
        self
    }
    pub fn with_tasks(mut self) -> Self {
        self.tasks = true;
        self
    }
    pub fn without_tasks(mut self) -> Self {
        self.tasks = false;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessesToUpdate<'a> {
    All,
    Some(&'a [Pid]),
}

/// Bytes a process read and wrote: since the previous reading, and in all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiskUsage {
    pub read_bytes: u64,
    pub written_bytes: u64,
    pub total_read_bytes: u64,
    pub total_written_bytes: u64,
}

#[derive(Debug)]
pub struct Process {
    pub(crate) pid: Pid,
    pub(crate) parent: Option<Pid>,
    pub(crate) name: OsString,
    pub(crate) exe: Option<PathBuf>,
    pub(crate) cmd: Vec<OsString>,
    pub(crate) environ: Vec<OsString>,
    pub(crate) start_time: u64,
    pub(crate) memory: u64,
    pub(crate) cpu_usage: f32,
    pub(crate) user_id: Option<Uid>,
    pub(crate) disk: DiskUsage,
    /// Previous CPU reading: this process's time, the reference clock, and when.
    pub(crate) cpu_sample: Option<(u64, u64, Instant)>,
}

impl Process {
    pub(crate) fn new(pid: Pid) -> Self {
        Self {
            pid,
            parent: None,
            name: OsString::new(),
            exe: None,
            cmd: Vec::new(),
            environ: Vec::new(),
            start_time: 0,
            memory: 0,
            cpu_usage: 0.0,
            user_id: None,
            disk: DiskUsage::default(),
            cpu_sample: None,
        }
    }

    pub(crate) fn set_disk(&mut self, read: u64, written: u64) {
        self.disk = DiskUsage {
            read_bytes: read.saturating_sub(self.disk.total_read_bytes),
            written_bytes: written.saturating_sub(self.disk.total_written_bytes),
            total_read_bytes: read,
            total_written_bytes: written,
        };
    }

    /// `time` and `clock` are in the same unit, `clock` counting one processor's time.
    pub(crate) fn set_cpu(&mut self, time: u64, clock: u64, processors: usize) {
        if let Some((old_time, old_clock, _)) = self.cpu_sample {
            let elapsed = clock.saturating_sub(old_clock);
            if elapsed > 0 {
                let used = time.saturating_sub(old_time);
                self.cpu_usage =
                    (used as f64 / elapsed as f64 * 100.0).min(processors as f64 * 100.0) as f32;
            }
        }
        self.cpu_sample = Some((time, clock, Instant::now()));
    }

    pub fn pid(&self) -> Pid {
        self.pid
    }
    pub fn parent(&self) -> Option<Pid> {
        self.parent
    }
    pub fn name(&self) -> &OsStr {
        &self.name
    }
    /// None when the system will not say (sysinfo on Windows gives an empty path there).
    pub fn exe(&self) -> Option<&Path> {
        self.exe.as_deref()
    }
    pub fn cmd(&self) -> &[OsString] {
        &self.cmd
    }
    pub fn environ(&self) -> &[OsString] {
        &self.environ
    }
    /// Seconds since the Unix epoch; 0 when the system will not say.
    pub fn start_time(&self) -> u64 {
        self.start_time
    }
    /// Resident memory in bytes.
    pub fn memory(&self) -> u64 {
        self.memory
    }
    /// Percent of one processor since the previous reading; 0 on the first.
    pub fn cpu_usage(&self) -> f32 {
        self.cpu_usage
    }
    pub fn user_id(&self) -> Option<&Uid> {
        self.user_id.as_ref()
    }
    pub fn disk_usage(&self) -> DiskUsage {
        self.disk
    }

    /// Ends the process. False when it could not be ended.
    pub fn kill(&self) -> bool {
        self.kill_with(Signal::Kill).unwrap_or(false)
    }

    /// Sends `signal`; None when this platform has no such signal. Unlike sysinfo, nothing is sent
    /// when the pid has since gone to another process (its start time differs), nor to a pid that
    /// would address a process group.
    pub fn kill_with(&self, signal: Signal) -> Option<bool> {
        platform::send(self.pid, self.start_time, signal)
    }
}

#[derive(Debug, Default)]
pub struct System {
    processes: HashMap<Pid, Process>,
    memory: platform::Memory,
    cpu_times: (u64, u64),
    cpu_percent: f32,
}

impl System {
    /// An empty view; nothing is read until a `refresh_` call. Never fails today.
    pub fn new() -> Result<Self, Error> {
        Ok(Self::default())
    }

    /// Reads memory, CPU use, disk counters and the executable, as sysinfo's call of this name does.
    pub fn refresh_processes(&mut self, which: ProcessesToUpdate<'_>, remove_dead: bool) -> usize {
        let kind = ProcessRefreshKind::nothing()
            .with_memory()
            .with_cpu()
            .with_disk_usage()
            .with_exe(UpdateKind::OnlyIfNotSet);
        self.refresh_processes_specifics(which, remove_dead, kind)
    }

    /// Returns how many processes were read.
    pub fn refresh_processes_specifics(
        &mut self,
        which: ProcessesToUpdate<'_>,
        remove_dead: bool,
        kind: ProcessRefreshKind,
    ) -> usize {
        let wanted: Option<HashSet<Pid>> = match which {
            ProcessesToUpdate::All => None,
            ProcessesToUpdate::Some([]) => return 0,
            ProcessesToUpdate::Some(pids) => Some(pids.iter().copied().collect()),
        };
        // No listing from the system leaves the table as it was.
        let Some(seen) = platform::refresh(&mut self.processes, wanted.as_ref(), kind) else {
            return 0;
        };
        if remove_dead {
            self.processes.retain(|pid, _| {
                seen.contains(pid) || wanted.as_ref().is_some_and(|w| !w.contains(pid))
            });
        }
        seen.len()
    }

    pub fn processes(&self) -> &HashMap<Pid, Process> {
        &self.processes
    }

    pub fn process(&self, pid: Pid) -> Option<&Process> {
        self.processes.get(&pid)
    }

    pub fn host_name() -> Result<String, Error> {
        platform::host_name()
    }

    pub fn refresh_cpu_usage(&mut self) {
        if let Some((busy, total)) = platform::cpu_times() {
            let elapsed = total.saturating_sub(self.cpu_times.1);
            if elapsed > 0 {
                let used = busy.saturating_sub(self.cpu_times.0);
                self.cpu_percent = (used as f64 / elapsed as f64 * 100.0).min(100.0) as f32;
            }
            self.cpu_times = (busy, total);
        }
    }

    /// Percent of all processors between the last two [`System::refresh_cpu_usage`] calls.
    pub fn global_cpu_usage(&self) -> f32 {
        self.cpu_percent
    }

    pub fn refresh_memory(&mut self) {
        if let Some(memory) = platform::memory() {
            self.memory = memory;
        }
    }

    pub fn total_memory(&self) -> u64 {
        self.memory.total
    }
    pub fn used_memory(&self) -> u64 {
        self.memory.used
    }
    pub fn total_swap(&self) -> u64 {
        self.memory.swap_total
    }
    pub fn used_swap(&self) -> u64 {
        self.memory.swap_used
    }
}

/// Whether to ask each volume for its size and free space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskRefreshKind {
    storage: bool,
}

impl DiskRefreshKind {
    pub fn nothing() -> Self {
        Self { storage: false }
    }
    pub fn everything() -> Self {
        Self { storage: true }
    }
}

#[derive(Debug)]
pub struct Disk {
    pub(crate) mount_point: PathBuf,
    pub(crate) total_space: u64,
    pub(crate) available_space: u64,
    pub(crate) removable: bool,
}

impl Disk {
    pub fn mount_point(&self) -> &Path {
        &self.mount_point
    }
    pub fn total_space(&self) -> u64 {
        self.total_space
    }
    /// On macOS this counts purgeable space as free, as sysinfo does.
    pub fn available_space(&self) -> u64 {
        self.available_space
    }
    pub fn is_removable(&self) -> bool {
        self.removable
    }
    pub fn refresh_specifics(&mut self, kind: DiskRefreshKind) {
        if kind.storage
            && let Some((total, available)) = platform::disk_space(&self.mount_point)
        {
            self.total_space = total;
            self.available_space = available;
        }
    }
}

#[derive(Debug)]
pub struct Disks(Vec<Disk>);

impl Disks {
    pub fn new_with_refreshed_list() -> Result<Self, Error> {
        Self::new_with_refreshed_list_specifics(DiskRefreshKind::everything())
    }

    pub fn new_with_refreshed_list_specifics(kind: DiskRefreshKind) -> Result<Self, Error> {
        let mut disks = platform::disks()?;
        disks
            .iter_mut()
            .for_each(|disk| disk.refresh_specifics(kind));
        Ok(Self(disks))
    }
}

impl Deref for Disks {
    type Target = [Disk];
    fn deref(&self) -> &[Disk] {
        &self.0
    }
}

impl DerefMut for Disks {
    fn deref_mut(&mut self) -> &mut [Disk] {
        &mut self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IpNetwork {
    pub addr: std::net::IpAddr,
    pub prefix: u8,
}

#[derive(Debug, Default)]
pub struct NetworkData {
    pub(crate) received: u64,
    pub(crate) transmitted: u64,
    pub(crate) networks: Vec<IpNetwork>,
}

impl NetworkData {
    /// Bytes received since the interface came up.
    pub fn total_received(&self) -> u64 {
        self.received
    }
    /// Bytes sent since the interface came up.
    pub fn total_transmitted(&self) -> u64 {
        self.transmitted
    }
    pub fn ip_networks(&self) -> &[IpNetwork] {
        &self.networks
    }
}

/// Network interfaces by name (on Windows the name shown in Settings, and only connected hardware
/// with a physical address, as sysinfo lists them).
#[derive(Debug)]
pub struct Networks(HashMap<OsString, NetworkData>);

impl Networks {
    pub fn new_with_refreshed_list() -> Result<Self, Error> {
        platform::networks().map(Self)
    }
}

impl Deref for Networks {
    type Target = HashMap<OsString, NetworkData>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'a> IntoIterator for &'a Networks {
    type Item = (&'a OsString, &'a NetworkData);
    type IntoIter = std::collections::hash_map::Iter<'a, OsString, NetworkData>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command};

    fn sleeper() -> Child {
        let mut command = if cfg!(windows) {
            let mut c = Command::new("ping");
            c.args(["-n", "60", "127.0.0.1"]);
            c
        } else {
            let mut c = Command::new("sleep");
            c.arg("60");
            c
        };
        command
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("sleeper")
    }

    fn read(pid: u32) -> Process {
        let mut system = System::default();
        let pid = Pid::from_u32(pid);
        system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
        system.processes.remove(&pid).expect("listed")
    }

    #[test]
    fn a_pid_that_went_to_another_process_is_left_alone() {
        let mut child = sleeper();
        let mut listed = read(child.id());
        assert!(listed.start_time > 0);
        listed.start_time -= 100;
        assert_eq!(listed.kill_with(Signal::Kill), Some(false));
        assert!(child.try_wait().expect("wait").is_none(), "child was ended");
        listed.start_time += 100;
        assert!(listed.kill());
        child.wait().expect("ended");
    }

    #[cfg(unix)]
    #[test]
    fn a_group_address_is_never_signalled() {
        for pid in [0, u32::MAX, i32::MAX as u32 + 1] {
            let process = Process::new(Pid::from_u32(pid));
            assert_eq!(process.kill_with(Signal::Kill), Some(false));
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_has_no_term_signal() {
        let mut child = sleeper();
        assert_eq!(read(child.id()).kill_with(Signal::Term), None);
        child.kill().expect("kill");
        child.wait().expect("ended");
    }
}
