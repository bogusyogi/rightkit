//! Linux: `/proc`, `/sys` and `statvfs`.

use super::{Disk, Error, NetworkData, Pid, Process, ProcessRefreshKind, Signal, Uid, unix};
use std::collections::{HashMap, HashSet};
use std::ffi::{CString, OsStr, OsString};
use std::fs;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub(super) struct Memory {
    pub total: u64,
    pub used: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

struct Stat {
    name: OsString,
    parent: u32,
    ticks: u64,
    start_ticks: u64,
    resident_pages: u64,
}

/// `pid (comm) state ppid ...`; comm may itself hold spaces and brackets.
fn parse_stat(data: &[u8]) -> Option<Stat> {
    let open = data.iter().position(|b| *b == b'(')?;
    let close = data.iter().rposition(|b| *b == b')')?;
    let name = OsStr::from_bytes(data.get(open + 1..close)?).to_os_string();
    let fields: Vec<&str> = std::str::from_utf8(data.get(close + 1..)?)
        .ok()?
        .split_ascii_whitespace()
        .collect();
    // `fields[0]` is the state, field 3 of proc(5).
    let number = |i: usize| fields.get(i).and_then(|f| f.parse::<u64>().ok());
    Some(Stat {
        name,
        parent: number(1)? as u32,
        ticks: number(11)?.saturating_add(number(12)?),
        start_ticks: number(19)?,
        resident_pages: number(21).unwrap_or(0),
    })
}

fn sysconf(name: libc::c_int) -> u64 {
    // SAFETY: reads one system constant.
    u64::try_from(unsafe { libc::sysconf(name) }).unwrap_or(0)
}

/// Boot time in seconds since the epoch, the clock tick rate and the page size.
fn units() -> (u64, u64, u64) {
    let boot = fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|l| l.strip_prefix("btime "))
                .and_then(|v| v.trim().parse().ok())
        })
        .unwrap_or(0);
    (
        boot,
        sysconf(libc::_SC_CLK_TCK).max(1),
        sysconf(libc::_SC_PAGESIZE),
    )
}

/// Busy and total ticks over all processors.
pub(super) fn cpu_times() -> Option<(u64, u64)> {
    let text = fs::read_to_string("/proc/stat").ok()?;
    let line = text.lines().next()?.strip_prefix("cpu ")?;
    // user nice system idle iowait irq softirq steal; guest time is already inside user.
    let values: Vec<u64> = line
        .split_ascii_whitespace()
        .take(8)
        .filter_map(|v| v.parse().ok())
        .collect();
    let total: u64 = values.iter().sum();
    let idle: u64 = values.iter().skip(3).take(2).sum();
    Some((total.saturating_sub(idle), total))
}

fn processors() -> usize {
    fs::read_to_string("/proc/stat")
        .map(|t| {
            t.lines()
                .filter(|l| l.starts_with("cpu") && !l.starts_with("cpu "))
                .count()
        })
        .unwrap_or(1)
        .max(1)
}

fn split_nul(bytes: &[u8]) -> Vec<OsString> {
    bytes
        .split(|b| *b == 0)
        .filter(|part| !part.is_empty())
        .map(|part| OsStr::from_bytes(part).to_os_string())
        .collect()
}

/// (real uid, thread group id)
fn status_ids(dir: &Path) -> (Option<u32>, Option<u32>) {
    let text = fs::read_to_string(dir.join("status")).unwrap_or_default();
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.split_ascii_whitespace().next())
            .and_then(|v| v.parse().ok())
    };
    (field("Uid:"), field("Tgid:"))
}

struct Reading {
    kind: ProcessRefreshKind,
    boot: u64,
    tick: u64,
    page: u64,
    clock: u64,
    processors: usize,
}

/// Reads one process or thread folder into the table. `group` is set for a thread.
fn read_one(
    table: &mut HashMap<Pid, Process>,
    dir: &Path,
    pid: Pid,
    group: Option<Pid>,
    reading: &Reading,
) -> bool {
    let Some(stat) = fs::read(dir.join("stat")).ok().and_then(|d| parse_stat(&d)) else {
        return false;
    };
    let kind = reading.kind;
    let start = (stat.start_ticks / reading.tick).saturating_add(reading.boot);
    let process = table.entry(pid).or_insert_with(|| Process::new(pid));
    if process.start_time != start {
        *process = Process::new(pid);
        process.start_time = start;
        process.name = stat.name;
    }
    process.parent = group.or((stat.parent != 0).then(|| Pid::from_u32(stat.parent)));
    if kind.user.needs(process.user_id.is_none())
        && let Some(uid) = status_ids(dir).0
    {
        process.user_id = Some(Uid(uid));
    }
    if kind.exe.needs(process.exe.is_none())
        && let Ok(link) = fs::read_link(dir.join("exe"))
    {
        let bytes = link.into_os_string().into_vec();
        let bytes = bytes.strip_suffix(b" (deleted)").unwrap_or(&bytes);
        process.exe = Some(PathBuf::from(OsStr::from_bytes(bytes)));
    }
    for (update, file, target) in [
        (kind.cmd, "cmdline", &mut process.cmd),
        (kind.environ, "environ", &mut process.environ),
    ] {
        if update.needs(target.is_empty()) {
            let read = fs::read(dir.join(file))
                .map(|d| split_nul(&d))
                .unwrap_or_default();
            if !read.is_empty() {
                *target = read;
            }
        }
    }
    if kind.memory {
        let resident = fs::read_to_string(dir.join("statm"))
            .ok()
            .and_then(|t| t.split_ascii_whitespace().nth(1)?.parse::<u64>().ok())
            .unwrap_or(stat.resident_pages);
        process.memory = resident.saturating_mul(reading.page);
    }
    if kind.disk_usage
        && let Ok(io) = fs::read_to_string(dir.join("io"))
    {
        let field = |key: &str| {
            io.lines()
                .find_map(|l| l.strip_prefix(key))
                .and_then(|v| v.trim().parse::<u64>().ok())
        };
        if let (Some(read), Some(written)) = (field("read_bytes:"), field("write_bytes:")) {
            process.set_disk(read, written);
        }
    }
    if kind.cpu {
        process.set_cpu(stat.ticks, reading.clock, reading.processors);
    }
    true
}

fn numbered(dir: &Path) -> Option<Vec<u32>> {
    Some(
        fs::read_dir(dir)
            .ok()?
            .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
            .collect(),
    )
}

pub(super) fn refresh(
    table: &mut HashMap<Pid, Process>,
    wanted: Option<&HashSet<Pid>>,
    kind: ProcessRefreshKind,
) -> Option<HashSet<Pid>> {
    let (boot, tick, page) = units();
    let processors = processors();
    let clock = cpu_times().map_or(0, |(_, total)| total / processors as u64);
    let reading = Reading {
        kind,
        boot,
        tick,
        page,
        clock,
        processors,
    };
    let mut seen = HashSet::new();
    let root = Path::new("/proc");
    if let Some(wanted) = wanted {
        // `/proc/<tid>` answers for a thread too.
        for pid in wanted {
            let dir = root.join(pid.as_u32().to_string());
            let group = status_ids(&dir)
                .1
                .filter(|g| *g != pid.as_u32())
                .map(Pid::from_u32);
            if read_one(table, &dir, *pid, group, &reading) {
                seen.insert(*pid);
            }
        }
        return Some(seen);
    }
    for id in numbered(root)? {
        let pid = Pid::from_u32(id);
        let dir = root.join(id.to_string());
        if read_one(table, &dir, pid, None, &reading) {
            seen.insert(pid);
        }
        if !kind.tasks {
            continue;
        }
        let tasks = dir.join("task");
        for thread in numbered(&tasks).unwrap_or_default() {
            let tid = Pid::from_u32(thread);
            if thread != id
                && read_one(
                    table,
                    &tasks.join(thread.to_string()),
                    tid,
                    Some(pid),
                    &reading,
                )
            {
                seen.insert(tid);
            }
        }
    }
    Some(seen)
}

pub(super) fn send(pid: Pid, started: u64, signal: Signal) -> Option<bool> {
    let (boot, tick, _) = units();
    let now = fs::read(format!("/proc/{}/stat", pid.as_u32()))
        .ok()
        .and_then(|d| parse_stat(&d))
        .map(|s| (s.start_ticks / tick).saturating_add(boot));
    unix::send_checked(pid, started, now, signal)
}

pub(super) fn memory() -> Option<Memory> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
            .and_then(|v| v.split_ascii_whitespace().next()?.parse::<u64>().ok())
            .map(|kib| kib.saturating_mul(1024))
    };
    let total = field("MemTotal")?;
    let available = field("MemAvailable").unwrap_or_else(|| {
        (field("MemFree").unwrap_or(0)
            + field("Buffers").unwrap_or(0)
            + field("Cached").unwrap_or(0)
            + field("SReclaimable").unwrap_or(0))
        .saturating_sub(field("Shmem").unwrap_or(0))
    });
    let swap_total = field("SwapTotal").unwrap_or(0);
    Some(Memory {
        total,
        used: total.saturating_sub(available),
        swap_total,
        swap_used: swap_total.saturating_sub(field("SwapFree").unwrap_or(0)),
    })
}

pub(super) fn host_name() -> Result<String, Error> {
    fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|s| s.trim_end_matches('\n').to_owned())
        .map_err(|e| Error::Other(format!("failed to retrieve host name: {e}")))
}

fn unescape(field: &str) -> String {
    field
        .replace("\\134", "\\")
        .replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
}

fn listed(source: &str, mount: &str, file_system: &str) -> bool {
    let hidden = matches!(
        file_system,
        "rootfs"
            | "sysfs"
            | "proc"
            | "devtmpfs"
            | "cgroup"
            | "cgroup2"
            | "pstore"
            | "squashfs"
            | "rpc_pipefs"
            | "iso9660"
            | "devpts"
            | "hugetlbfs"
            | "mqueue"
            | "tmpfs"
            | "cifs"
            | "nfs"
            | "nfs4"
            | "autofs"
    );
    !(hidden
        || mount.starts_with("/sys")
        || mount.starts_with("/proc")
        || (mount.starts_with("/run") && !mount.starts_with("/run/media"))
        || source.starts_with("sunrpc"))
}

pub(super) fn disks() -> Result<Vec<Disk>, Error> {
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let usb: Vec<PathBuf> = fs::read_dir("/dev/disk/by-id/")
        .map(|dir| {
            dir.filter_map(|e| {
                let path = e.ok()?.path();
                let is_usb = path.file_name()?.to_str()?.starts_with("usb-");
                is_usb.then(|| path.canonicalize().ok())?
            })
            .collect()
        })
        .unwrap_or_default();
    let mut seen = HashSet::new();
    let mut disks = Vec::new();
    for line in mounts.lines() {
        let mut fields = line.split_ascii_whitespace();
        let (Some(source), Some(mount), Some(file_system)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let mount = unescape(mount);
        if listed(source, &mount, file_system)
            && seen.insert((source.to_owned(), mount.clone(), file_system.to_owned()))
        {
            disks.push(Disk {
                removable: usb.iter().any(|d| d.as_os_str() == source),
                mount_point: PathBuf::from(mount),
                total_space: 0,
                available_space: 0,
            });
        }
    }
    Ok(disks)
}

/// `statvfs` field widths vary by architecture.
fn widen(value: impl Into<u64>) -> u64 {
    value.into()
}

pub(super) fn disk_space(mount_point: &Path) -> Option<(u64, u64)> {
    let path = CString::new(mount_point.as_os_str().as_bytes()).ok()?;
    // SAFETY: `statvfs` is plain data, and `path` is a live C string.
    let stat = unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(path.as_ptr(), &mut stat) == 0).then_some(stat)?
    };
    let (size, blocks, free) = (
        widen(stat.f_frsize),
        widen(stat.f_blocks),
        widen(stat.f_bavail),
    );
    let total = size.saturating_mul(blocks);
    (total != 0).then(|| (total, size.saturating_mul(free)))
}

pub(super) fn networks() -> Result<HashMap<OsString, NetworkData>, Error> {
    let mut found = HashMap::new();
    for entry in fs::read_dir("/sys/class/net/")
        .into_iter()
        .flatten()
        .flatten()
    {
        let count = |file: &str| {
            fs::read_to_string(entry.path().join("statistics").join(file))
                .ok()
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0)
        };
        found.insert(
            entry.file_name(),
            NetworkData {
                received: count("rx_bytes"),
                transmitted: count("tx_bytes"),
                networks: Vec::new(),
            },
        );
    }
    unix::add_addresses(&mut found);
    Ok(found)
}
