//! macOS: libproc, sysctl, getifaddrs, getfsstat and CoreFoundation's volume properties.

use super::{Disk, Error, NetworkData, Pid, Process, ProcessRefreshKind, Signal, Uid, unix};
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, OsStr, OsString, c_void};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

#[derive(Debug, Default)]
pub(super) struct Memory {
    pub total: u64,
    pub used: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

/// # Safety
/// `T` is plain data the kernel fills for this `flavor`.
unsafe fn pid_info<T>(pid: i32, flavor: libc::c_int) -> Option<T> {
    // SAFETY: a zeroed plain-data value of the size passed; only a full answer is accepted.
    unsafe {
        let mut info: T = std::mem::zeroed();
        let size = size_of::<T>() as libc::c_int;
        let written = libc::proc_pidinfo(pid, flavor, 0, (&raw mut info).cast(), size);
        (written == size).then_some(info)
    }
}

fn bsd_info(pid: i32) -> Option<libc::proc_bsdinfo> {
    // SAFETY: proc_bsdinfo is what PROC_PIDTBSDINFO fills.
    unsafe { pid_info(pid, libc::PROC_PIDTBSDINFO) }
}

fn path_of(pid: i32) -> Option<PathBuf> {
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer is live and its length is passed.
    let length =
        unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    buffer.truncate(usize::try_from(length).ok().filter(|l| *l > 0)?);
    Some(PathBuf::from(OsString::from_vec(buffer)))
}

fn process_args(pid: i32) -> Option<Vec<u8>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size = 0;
    // SAFETY: first call asks the size, the second fills a buffer of that size.
    unsafe {
        if libc::sysctl(mib.as_mut_ptr(), 3, null_mut(), &mut size, null_mut(), 0) != 0 {
            return None;
        }
        let mut buffer = vec![0u8; size];
        if libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buffer.as_mut_ptr().cast(),
            &mut size,
            null_mut(),
            0,
        ) != 0
        {
            return None;
        }
        buffer.truncate(size);
        (!buffer.is_empty()).then_some(buffer)
    }
}

fn skip_nul(mut data: &[u8]) -> &[u8] {
    while data.first() == Some(&0) {
        data = &data[1..];
    }
    data
}

fn take(data: &[u8]) -> (&[u8], &[u8]) {
    data.split_at(data.iter().position(|b| *b == 0).unwrap_or(data.len()))
}

/// `KERN_PROCARGS2`: argc, the path as executed, padding, the arguments, then the environment.
fn parse_args(buffer: &[u8]) -> (&[u8], Vec<OsString>, Vec<OsString>) {
    let mut count = buffer
        .first_chunk::<4>()
        .map_or(0, |b| i32::from_ne_bytes(*b));
    let (exe, mut data) = take(buffer.get(4..).unwrap_or_default());
    let mut cmd = Vec::new();
    let mut environ = Vec::new();
    if count > 0 {
        data = skip_nul(data);
    }
    while count > 0 && !data.is_empty() {
        let (argument, rest) = take(data);
        if !argument.is_empty() {
            cmd.push(OsStr::from_bytes(argument).to_os_string());
        }
        data = skip_nul(rest);
        count -= 1;
    }
    data = skip_nul(data);
    while !data.is_empty() {
        let (variable, rest) = take(data);
        if variable.is_empty() {
            break;
        }
        environ.push(OsStr::from_bytes(variable).to_os_string());
        data = skip_nul(rest);
    }
    (exe, cmd, environ)
}

/// Fills name, exe, arguments and environment. False when the system says nothing at all.
fn describe(process: &mut Process, pid: i32, kind: ProcessRefreshKind) -> bool {
    let want_exe = kind.exe.needs(process.exe.is_none());
    let want_cmd = kind.cmd.needs(process.cmd.is_empty());
    let want_environ = kind.environ.needs(process.environ.is_empty());
    let exe = match process_args(pid) {
        Some(buffer) => {
            let (exe, cmd, environ) = parse_args(&buffer);
            if want_cmd {
                process.cmd = cmd;
            }
            if want_environ {
                process.environ = environ;
            }
            PathBuf::from(OsStr::from_bytes(exe))
        }
        // Another user's process: only the path, if that.
        None => match path_of(pid) {
            Some(path) => path,
            None => return false,
        },
    };
    if process.name.is_empty() {
        process.name = exe.file_name().unwrap_or_default().to_os_string();
    }
    if want_exe {
        process.exe = Some(exe);
    }
    true
}

/// Machine time, the unit of a task's CPU time.
fn clock() -> u64 {
    // SAFETY: reads a counter.
    unsafe { mach_absolute_time() }
}

fn pids() -> Option<Vec<i32>> {
    // SAFETY: a null buffer asks for the count.
    let count = unsafe { libc::proc_listallpids(null_mut(), 0) };
    // Room for processes that start between the two calls.
    let mut pids = vec![0i32; usize::try_from(count).ok().filter(|c| *c > 0)? + 64];
    let bytes = (pids.len() * size_of::<i32>()) as libc::c_int;
    // SAFETY: the buffer is live and `bytes` is its size.
    let written = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(usize::try_from(written).ok().filter(|c| *c > 0)?);
    Some(pids)
}

pub(super) fn refresh(
    table: &mut HashMap<Pid, Process>,
    wanted: Option<&HashSet<Pid>>,
    kind: ProcessRefreshKind,
) -> Option<HashSet<Pid>> {
    let candidates: Vec<i32> = match wanted {
        Some(wanted) => wanted
            .iter()
            .filter_map(|p| unix::single_process(*p))
            .collect(),
        None => pids()?,
    };
    let processors = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut seen = HashSet::new();
    for raw in candidates {
        let Ok(number) = u32::try_from(raw) else {
            continue;
        };
        let pid = Pid::from_u32(number);
        let info = bsd_info(raw);
        let start = info.as_ref().map_or(0, |i| i.pbi_start_tvsec);
        if info.is_none() && path_of(raw).is_none() {
            continue;
        }
        let process = table.entry(pid).or_insert_with(|| Process::new(pid));
        if info.is_some() && process.start_time != start {
            *process = Process::new(pid);
            process.start_time = start;
        }
        if !describe(process, raw, kind) {
            table.remove(&pid);
            continue;
        }
        seen.insert(pid);
        let Some(info) = info else {
            continue;
        };
        process.parent = (info.pbi_ppid != 0).then(|| Pid::from_u32(info.pbi_ppid));
        process.user_id = Some(Uid(info.pbi_ruid));
        // SAFETY: proc_taskinfo is what PROC_PIDTASKINFO fills.
        let task: Option<libc::proc_taskinfo> = unsafe { pid_info(raw, libc::PROC_PIDTASKINFO) };
        if let Some(task) = task {
            if kind.memory {
                process.memory = task.pti_resident_size;
            }
            if kind.cpu {
                let time = task.pti_total_user.saturating_add(task.pti_total_system);
                process.set_cpu(time, clock(), processors);
            }
        }
        if kind.disk_usage {
            // SAFETY: rusage_info_v2 is what RUSAGE_INFO_V2 fills.
            unsafe {
                let mut usage: libc::rusage_info_v2 = std::mem::zeroed();
                if libc::proc_pid_rusage(raw, libc::RUSAGE_INFO_V2, (&raw mut usage).cast()) == 0 {
                    process.set_disk(usage.ri_diskio_bytesread, usage.ri_diskio_byteswritten);
                }
            }
        }
    }
    Some(seen)
}

pub(super) fn send(pid: Pid, started: u64, signal: Signal) -> Option<bool> {
    let now = unix::single_process(pid)
        .and_then(bsd_info)
        .map(|i| i.pbi_start_tvsec);
    unix::send_checked(pid, started, now, signal)
}

/// # Safety
/// `T` is plain data of the size this name answers with.
unsafe fn control<T>(mib: &mut [libc::c_int]) -> Option<T> {
    // SAFETY: a zeroed value and its size.
    unsafe {
        let mut value: T = std::mem::zeroed();
        let mut size = size_of::<T>();
        (libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            (&raw mut value).cast(),
            &mut size,
            null_mut(),
            0,
        ) == 0)
            .then_some(value)
    }
}

unsafe extern "C" {
    // The same unit as `proc_taskinfo`'s CPU times. libc's own declaration is deprecated.
    fn mach_absolute_time() -> u64;
    fn mach_host_self() -> u32;
    fn host_statistics64(host: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
    fn host_statistics(host: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
}

pub(super) fn memory() -> Option<Memory> {
    // SAFETY: HW_MEMSIZE answers a u64, VM_SWAPUSAGE an xsw_usage, and the statistics call fills at
    // most `count` words of the structure whose size `count` states.
    unsafe {
        let total: u64 = control(&mut [libc::CTL_HW, libc::HW_MEMSIZE])?;
        let swap: Option<libc::xsw_usage> = control(&mut [libc::CTL_VM, libc::VM_SWAPUSAGE]);
        let page = u64::try_from(libc::sysconf(libc::_SC_PAGESIZE)).ok()?;
        let mut stat: libc::vm_statistics64 = std::mem::zeroed();
        let mut count = libc::HOST_VM_INFO64_COUNT as u32;
        if host_statistics64(
            mach_host_self(),
            libc::HOST_VM_INFO64,
            (&raw mut stat).cast(),
            &mut count,
        ) != 0
        {
            return None;
        }
        let used = u64::from(stat.internal_page_count)
            .saturating_sub(u64::from(stat.purgeable_count))
            .saturating_add(u64::from(stat.wire_count))
            .saturating_add(u64::from(stat.compressor_page_count))
            .saturating_mul(page);
        Some(Memory {
            total,
            used,
            swap_total: swap.as_ref().map_or(0, |s| s.xsu_total),
            swap_used: swap
                .as_ref()
                .map_or(0, |s| s.xsu_total.saturating_sub(s.xsu_avail)),
        })
    }
}

/// Busy and total ticks over all processors.
pub(super) fn cpu_times() -> Option<(u64, u64)> {
    const HOST_CPU_LOAD_INFO: i32 = 3;
    // user, system, idle, nice
    let mut ticks = [0u32; 4];
    let mut count = 4;
    // SAFETY: `ticks` holds the four words `count` states.
    let result = unsafe {
        host_statistics(
            mach_host_self(),
            HOST_CPU_LOAD_INFO,
            ticks.as_mut_ptr().cast(),
            &mut count,
        )
    };
    let total: u64 = ticks.iter().map(|t| u64::from(*t)).sum();
    (result == 0).then(|| (total - u64::from(ticks[2]), total))
}

pub(super) fn host_name() -> Result<String, Error> {
    let mut buffer = [0u8; 256];
    let mut size = buffer.len();
    let mut mib = [libc::CTL_KERN, libc::KERN_HOSTNAME];
    // SAFETY: the buffer is live and `size` is its length.
    let result = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            buffer.as_mut_ptr().cast(),
            &mut size,
            null_mut(),
            0,
        )
    };
    CStr::from_bytes_until_nul(&buffer)
        .ok()
        .filter(|_| result == 0)
        .map(|s| s.to_string_lossy().into_owned())
        .ok_or_else(|| Error::Other("failed to retrieve host name".into()))
}

type Cf = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFURLVolumeNameKey: Cf;
    static kCFURLVolumeIsBrowsableKey: Cf;
    static kCFURLVolumeIsLocalKey: Cf;
    static kCFURLVolumeIsEjectableKey: Cf;
    static kCFURLVolumeIsRemovableKey: Cf;
    static kCFURLVolumeIsInternalKey: Cf;
    static kCFURLVolumeTotalCapacityKey: Cf;
    static kCFURLVolumeAvailableCapacityKey: Cf;
    static kCFURLVolumeAvailableCapacityForImportantUsageKey: Cf;
    static kCFTypeArrayCallBacks: c_void;
    fn CFRelease(value: Cf);
    fn CFArrayCreate(allocator: Cf, values: *const Cf, count: isize, callbacks: Cf) -> Cf;
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: Cf,
        buffer: *const u8,
        length: isize,
        directory: u8,
    ) -> Cf;
    fn CFURLCopyResourcePropertiesForKeys(url: Cf, keys: Cf, error: *mut Cf) -> Cf;
    fn CFDictionaryGetValueIfPresent(dictionary: Cf, key: Cf, value: *mut Cf) -> u8;
    fn CFBooleanGetValue(value: Cf) -> u8;
    fn CFNumberGetValue(value: Cf, kind: isize, out: *mut c_void) -> u8;
}

/// The asked properties of one volume; released on drop.
struct Properties(Cf);

impl Drop for Properties {
    fn drop(&mut self) {
        // SAFETY: a dictionary this value owns.
        unsafe { CFRelease(self.0) };
    }
}

impl Properties {
    fn of(path: &[u8], keys: &[Cf]) -> Option<Self> {
        // SAFETY: the path bytes and the keys are live; each created object is released once.
        unsafe {
            let url = CFURLCreateFromFileSystemRepresentation(
                null(),
                path.as_ptr(),
                path.len() as isize,
                0,
            );
            if url.is_null() {
                return None;
            }
            let array = CFArrayCreate(
                null(),
                keys.as_ptr(),
                keys.len() as isize,
                &raw const kCFTypeArrayCallBacks,
            );
            let dictionary = CFURLCopyResourcePropertiesForKeys(url, array, null_mut());
            CFRelease(array);
            CFRelease(url);
            (!dictionary.is_null()).then_some(Self(dictionary))
        }
    }

    fn get(&self, key: Cf) -> Option<Cf> {
        let mut value = null();
        // SAFETY: a live dictionary and a valid out-pointer.
        (unsafe { CFDictionaryGetValueIfPresent(self.0, key, &mut value) } != 0).then_some(value)
    }

    fn flag(&self, key: Cf) -> Option<bool> {
        // SAFETY: these keys hold booleans.
        self.get(key).map(|v| unsafe { CFBooleanGetValue(v) } != 0)
    }

    fn number(&self, key: Cf) -> Option<u64> {
        const SIGNED_64: isize = 4;
        let value = self.get(key)?;
        let mut out = 0i64;
        // SAFETY: these keys hold numbers; `out` is the 64 bits the kind states.
        (unsafe { CFNumberGetValue(value, SIGNED_64, (&raw mut out).cast()) } != 0)
            .then_some(out as u64)
    }
}

pub(super) fn disks() -> Result<Vec<Disk>, Error> {
    // SAFETY: a null buffer asks for the count.
    let count = unsafe { libc::getfsstat(null_mut(), 0, libc::MNT_NOWAIT) };
    let Some(count) = usize::try_from(count).ok().filter(|c| *c > 0) else {
        return Ok(Vec::new());
    };
    // SAFETY: statfs is plain data; the buffer size passed is the buffer's.
    let volumes = unsafe {
        let mut volumes: Vec<libc::statfs> = vec![std::mem::zeroed(); count];
        let bytes = (count * size_of::<libc::statfs>()) as libc::c_int;
        let written = libc::getfsstat(volumes.as_mut_ptr(), bytes, libc::MNT_NOWAIT);
        volumes.truncate(usize::try_from(written).unwrap_or(0));
        volumes
    };
    // SAFETY: constant CFStrings exported by CoreFoundation.
    let keys = unsafe {
        [
            kCFURLVolumeNameKey,
            kCFURLVolumeIsBrowsableKey,
            kCFURLVolumeIsLocalKey,
            kCFURLVolumeIsEjectableKey,
            kCFURLVolumeIsRemovableKey,
            kCFURLVolumeIsInternalKey,
        ]
    };
    let mut disks = Vec::new();
    for volume in volumes {
        // SAFETY: the kernel NUL-terminates the mount path.
        let path = unsafe { CStr::from_ptr(volume.f_mntonname.as_ptr()) }.to_bytes();
        let Some(found) = Properties::of(path, &keys) else {
            continue;
        };
        let [name, browsable, local, ejectable, removable, internal] = keys;
        if !found.flag(browsable).unwrap_or(false)
            || !found.flag(local).unwrap_or(true)
            || found.get(name).is_none()
        {
            continue;
        }
        disks.push(Disk {
            mount_point: PathBuf::from(OsStr::from_bytes(path)),
            total_space: 0,
            available_space: 0,
            removable: found.flag(ejectable).unwrap_or(false)
                || found.flag(removable).unwrap_or(false)
                || !found.flag(internal).unwrap_or(false),
        });
    }
    Ok(disks)
}

pub(super) fn disk_space(mount_point: &Path) -> Option<(u64, u64)> {
    // SAFETY: constant CFStrings exported by CoreFoundation.
    let (total, important, plain) = unsafe {
        (
            kCFURLVolumeTotalCapacityKey,
            kCFURLVolumeAvailableCapacityForImportantUsageKey,
            kCFURLVolumeAvailableCapacityKey,
        )
    };
    let found = Properties::of(
        mount_point.as_os_str().as_bytes(),
        &[total, important, plain],
    )?;
    let available = found
        .number(important)
        .filter(|bytes| *bytes != 0)
        .or_else(|| found.number(plain))?;
    Some((found.number(total)?, available))
}

/// 64-bit interface counters; the routing listing's are cut down by the system.
fn counters(index: u32) -> Option<(u64, u64)> {
    const NETLINK_GENERIC: libc::c_int = 0;
    const IFMIB_IFDATA: libc::c_int = 2;
    const IFDATA_GENERAL: libc::c_int = 1;
    let mut mib = [
        libc::CTL_NET,
        libc::PF_LINK,
        NETLINK_GENERIC,
        IFMIB_IFDATA,
        index as libc::c_int,
        IFDATA_GENERAL,
    ];
    // SAFETY: ifmibdata is what IFDATA_GENERAL answers.
    let data: libc::ifmibdata = unsafe { control(&mut mib) }?;
    let counts = data.ifmd_data;
    Some((counts.ifi_ibytes, counts.ifi_obytes))
}

pub(super) fn networks() -> Result<HashMap<OsString, NetworkData>, Error> {
    let mut found = HashMap::new();
    // SAFETY: the list is read until its zero entry and freed once.
    unsafe {
        let list = libc::if_nameindex();
        if list.is_null() {
            return Err(Error::Other("no network interface list".into()));
        }
        let mut at = list;
        while (*at).if_index != 0 && !(*at).if_name.is_null() {
            let name = OsStr::from_bytes(CStr::from_ptr((*at).if_name).to_bytes());
            let (received, transmitted) = counters((*at).if_index).unwrap_or((0, 0));
            found.insert(
                name.to_os_string(),
                NetworkData {
                    received,
                    transmitted,
                    networks: Vec::new(),
                },
            );
            at = at.add(1);
        }
        libc::if_freenameindex(list);
    }
    unix::add_addresses(&mut found);
    Ok(found)
}
