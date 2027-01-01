//! Windows: Toolhelp, the documented process and volume APIs, and IP Helper.

use super::{
    Disk, Error, IpNetwork, MINIMUM_CPU_UPDATE_INTERVAL, NetworkData, Pid, Process,
    ProcessRefreshKind, Signal, Uid,
};
use std::collections::{HashMap, HashSet};
use std::ffi::{OsString, c_void};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use windows::Wdk::System::Threading::{NtQueryInformationProcess, PROCESSINFOCLASS};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS, FILETIME, HANDLE, HLOCAL, LocalFree,
};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
    GetAdaptersAddresses, GetIfTable2, IP_ADAPTER_ADDRESSES_LH, MIB_IF_ROW2, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::MediaConnectStateDisconnected;
use windows::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6,
};
use windows::Win32::Security::{
    GetLengthSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, GetDiskFreeSpaceExW, GetDriveTypeW,
    GetVolumeInformationW, GetVolumePathNamesForVolumeNameW,
};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQueryEx};
use windows::Win32::System::ProcessStatus::{
    GetModuleFileNameExW, GetPerformanceInfo, GetProcessMemoryInfo, PERFORMANCE_INFORMATION,
    PROCESS_MEMORY_COUNTERS,
};
use windows::Win32::System::SystemInformation::{
    ComputerNamePhysicalDnsHostname, GetComputerNameExW, GetSystemInfo, GlobalMemoryStatusEx,
    MEMORYSTATUSEX, SYSTEM_INFO,
};
use windows::Win32::System::Threading::{
    GetProcessIoCounters, GetProcessTimes, GetSystemTimes, IO_COUNTERS, OpenProcess,
    OpenProcessToken, PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, PROCESS_VM_READ, TerminateProcess,
};
use windows::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE};
use windows::Win32::UI::Shell::CommandLineToArgvW;
use windows::core::{PCWSTR, PWSTR};

#[derive(Debug, Default)]
pub(super) struct Memory {
    pub total: u64,
    pub used: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle this value owns. Nothing can be done about a failed close.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Option<Handle> {
    if pid == 0 {
        return None;
    }
    // SAFETY: asks for a handle; the result is owned.
    unsafe { OpenProcess(access, false, pid) }.ok().map(Handle)
}

fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// (start time in Unix seconds, kernel plus user time in 100 ns)
fn times(process: &Handle) -> Option<(u64, u64)> {
    let (mut created, mut exited) = (FILETIME::default(), FILETIME::default());
    let (mut kernel, mut user) = (FILETIME::default(), FILETIME::default());
    // SAFETY: a live handle and four out-pointers.
    unsafe { GetProcessTimes(process.0, &mut created, &mut exited, &mut kernel, &mut user) }
        .ok()?;
    let start = (ticks(created) / 10_000_000).saturating_sub(11_644_473_600);
    Some((start, ticks(kernel) + ticks(user)))
}

/// (idle, kernel including idle, user) over all processors, in 100 ns.
fn system_times() -> Option<(u64, u64, u64)> {
    let (mut idle, mut kernel, mut user): (FILETIME, FILETIME, FILETIME) = Default::default();
    // SAFETY: three out-pointers.
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    Some((ticks(idle), ticks(kernel), ticks(user)))
}

pub(super) fn cpu_times() -> Option<(u64, u64)> {
    let (idle, kernel, user) = system_times()?;
    let total = kernel + user;
    Some((total.saturating_sub(idle), total))
}

fn wide_until_nul(text: &[u16]) -> OsString {
    let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    OsString::from_wide(&text[..end])
}

fn user_of(process: &Handle) -> Option<Uid> {
    let mut token = HANDLE::default();
    // SAFETY: a live handle and an out-pointer; the token is owned below.
    unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) }.ok()?;
    let token = Handle(token);
    let mut size = 0;
    // SAFETY: a null buffer asks for the size, which fails and fills `size`.
    let _ = unsafe { GetTokenInformation(token.0, TokenUser, None, 0, &mut size) };
    // u64 words keep the structure at the head aligned.
    let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
    if buffer.is_empty() {
        return None;
    }
    // SAFETY: the buffer holds `size` bytes.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size,
            &mut size,
        )
        .ok()?;
        let sid = (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let length = GetLengthSid(sid) as usize;
        Some(Uid(
            std::slice::from_raw_parts(sid.0.cast::<u8>(), length).to_vec()
        ))
    }
}

fn exe_of(process: &Handle) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 32_768];
    // SAFETY: a live handle and a live buffer.
    let length = unsafe { GetModuleFileNameExW(Some(process.0), None, &mut buffer) } as usize;
    (length > 0).then(|| PathBuf::from(OsString::from_wide(&buffer[..length])))
}

const BASIC_INFORMATION: PROCESSINFOCLASS = PROCESSINFOCLASS(0);
const WOW64_INFORMATION: PROCESSINFOCLASS = PROCESSINFOCLASS(26);
const COMMAND_LINE_INFORMATION: PROCESSINFOCLASS = PROCESSINFOCLASS(60);

/// The head of a `UNICODE_STRING`.
#[repr(C)]
struct Text {
    length: u16,
    capacity: u16,
    buffer: *const u16,
}

fn command_line(process: &Handle) -> Vec<OsString> {
    let mut size = 0u32;
    // SAFETY: a null buffer asks for the size.
    let _ = unsafe {
        NtQueryInformationProcess(
            process.0,
            COMMAND_LINE_INFORMATION,
            std::ptr::null_mut(),
            0,
            &mut size,
        )
    };
    let mut buffer = vec![0u64; (size as usize).div_ceil(8) + 1];
    // SAFETY: the buffer holds at least `size` bytes.
    let status = unsafe {
        NtQueryInformationProcess(
            process.0,
            COMMAND_LINE_INFORMATION,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * 8) as u32,
            &mut size,
        )
    };
    if status.is_err() {
        return Vec::new();
    }
    // SAFETY: on success the buffer begins with a UNICODE_STRING whose text lies inside it.
    let text = unsafe {
        let head = &*buffer.as_ptr().cast::<Text>();
        if head.buffer.is_null() || head.length == 0 {
            return Vec::new();
        }
        std::slice::from_raw_parts(head.buffer, usize::from(head.length) / 2)
    };
    split_command_line(text)
}

fn split_command_line(text: &[u16]) -> Vec<OsString> {
    let line: Vec<u16> = text.iter().copied().chain([0]).collect();
    let mut count = 0;
    // SAFETY: `line` is NUL-terminated; the returned array holds `count` strings and is freed once.
    unsafe {
        let words = CommandLineToArgvW(PCWSTR(line.as_ptr()), &mut count);
        if words.is_null() {
            return Vec::new();
        }
        let out = std::slice::from_raw_parts(words, count.max(0) as usize)
            .iter()
            .map(|word: &PWSTR| OsString::from_wide(word.as_wide()))
            .collect();
        LocalFree(Some(HLOCAL(words.cast())));
        out
    }
}

fn read_at<T: Copy + Default>(process: &Handle, address: usize) -> Option<T> {
    let mut value = T::default();
    let mut read = 0;
    // SAFETY: `value` is plain data of the size asked for.
    unsafe {
        ReadProcessMemory(
            process.0,
            address as *const c_void,
            (&raw mut value).cast(),
            size_of::<T>(),
            Some(&mut read),
        )
    }
    .ok()?;
    (read == size_of::<T>()).then_some(value)
}

/// The environment block, found through the process's own parameters. 64-bit builds only.
fn environment(process: &Handle) -> Option<Vec<OsString>> {
    let mut wow = 0usize;
    let mut length = 0;
    // SAFETY: the class answers one pointer-sized value.
    unsafe {
        NtQueryInformationProcess(
            process.0,
            WOW64_INFORMATION,
            (&raw mut wow).cast(),
            size_of::<usize>() as u32,
            &mut length,
        )
    }
    .ok()
    .ok()?;
    let block = if wow != 0 {
        // 32-bit process: PEB32.ProcessParameters at 0x10, its Environment at 0x48.
        let parameters = read_at::<u32>(process, wow + 0x10)? as usize;
        read_at::<u32>(process, parameters + 0x48)? as usize
    } else {
        // PROCESS_BASIC_INFORMATION: the second word is the PEB's address.
        let mut basic = [0usize; 6];
        // SAFETY: six words are the size of the structure.
        unsafe {
            NtQueryInformationProcess(
                process.0,
                BASIC_INFORMATION,
                basic.as_mut_ptr().cast(),
                size_of_val(&basic) as u32,
                &mut length,
            )
        }
        .ok()
        .ok()?;
        // PEB.ProcessParameters at 0x20, its Environment at 0x80.
        let parameters = read_at::<usize>(process, basic[1] + 0x20)?;
        read_at::<usize>(process, parameters + 0x80)?
    };
    let mut region = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: an out-structure of the size passed.
    let filled = unsafe {
        VirtualQueryEx(
            process.0,
            Some(block as *const c_void),
            &mut region,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    if filled == 0 {
        return None;
    }
    let size = (region.BaseAddress as usize + region.RegionSize).checked_sub(block)?;
    let mut text = vec![0u16; size / 2];
    // SAFETY: `text` holds the bytes asked for.
    unsafe {
        ReadProcessMemory(
            process.0,
            block as *const c_void,
            text.as_mut_ptr().cast(),
            text.len() * 2,
            None,
        )
    }
    .ok()?;
    Some(
        text.split(|c| *c == 0)
            .take_while(|v| v.contains(&u16::from(b'=')))
            .map(OsString::from_wide)
            .collect(),
    )
}

fn processors() -> usize {
    let mut info = SYSTEM_INFO::default();
    // SAFETY: an out-structure.
    unsafe { GetSystemInfo(&mut info) };
    info.dwNumberOfProcessors.max(1) as usize
}

fn update(process: &mut Process, handle: &Handle, kind: ProcessRefreshKind, full: bool) {
    if kind.memory {
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        // SAFETY: the size passed is the structure's.
        let read = unsafe {
            GetProcessMemoryInfo(
                handle.0,
                &mut counters,
                size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            )
        };
        if read.is_ok() {
            process.memory = counters.WorkingSetSize as u64;
        }
    }
    if kind.disk_usage {
        let mut counters = IO_COUNTERS::default();
        // SAFETY: an out-structure.
        if unsafe { GetProcessIoCounters(handle.0, &mut counters) }.is_ok() {
            process.set_disk(counters.ReadTransferCount, counters.WriteTransferCount);
        }
    }
    if kind.user.needs(process.user_id.is_none())
        && let Some(user) = user_of(handle)
    {
        process.user_id = Some(user);
    }
    // The path needs no right to read the process: protected processes give it too.
    if kind.exe.needs(process.exe.is_none()) {
        process.exe = exe_of(handle);
    }
    // Arguments and environment do.
    if !full {
        return;
    }
    if kind.cmd.needs(process.cmd.is_empty()) {
        process.cmd = command_line(handle);
    }
    if kind.environ.needs(process.environ.is_empty()) {
        process.environ = environment(handle).unwrap_or_default();
    }
}

pub(super) fn refresh(
    table: &mut HashMap<Pid, Process>,
    wanted: Option<&HashSet<Pid>>,
    kind: ProcessRefreshKind,
) -> Option<HashSet<Pid>> {
    // SAFETY: a snapshot handle, owned.
    let snapshot = Handle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: a live snapshot and an entry that states its size.
    unsafe { Process32FirstW(snapshot.0, &mut entry) }.ok()?;
    let processors = processors();
    let mut seen = HashSet::new();
    loop {
        let pid = Pid::from_u32(entry.th32ProcessID);
        if wanted.is_none_or(|w| w.contains(&pid)) {
            let mut handle = open(pid.as_u32(), PROCESS_QUERY_INFORMATION | PROCESS_VM_READ);
            let full = handle.is_some();
            if handle.is_none() {
                handle = open(pid.as_u32(), PROCESS_QUERY_LIMITED_INFORMATION);
            }
            let read = handle.as_ref().and_then(times);
            let start = read.map_or(0, |(start, _)| start);
            let name = wide_until_nul(&entry.szExeFile);
            let process = table.entry(pid).or_insert_with(|| Process::new(pid));
            if process.start_time != start || process.name != name {
                *process = Process::new(pid);
                process.start_time = start;
                process.name = name;
            }
            process.parent =
                (entry.th32ParentProcessID != 0).then(|| Pid::from_u32(entry.th32ParentProcessID));
            if let Some(handle) = &handle {
                update(process, handle, kind, full);
            }
            let due = process
                .cpu_sample
                .is_none_or(|(_, _, at)| at.elapsed() >= MINIMUM_CPU_UPDATE_INTERVAL);
            if kind.cpu
                && due
                && let (Some((_, used)), Some((_, kernel, user))) = (read, system_times())
            {
                process.set_cpu(used, (kernel + user) / processors as u64, processors);
            }
            seen.insert(pid);
        }
        // SAFETY: as above; the end of the list is an error.
        if unsafe { Process32NextW(snapshot.0, &mut entry) }.is_err() {
            break;
        }
    }
    Some(seen)
}

/// Windows can only end a process; the start time is read from the same handle that ends it.
pub(super) fn send(pid: Pid, started: u64, signal: Signal) -> Option<bool> {
    if signal != Signal::Kill {
        return None;
    }
    let Some(handle) = open(
        pid.as_u32(),
        PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
    ) else {
        return Some(false);
    };
    if started != 0 && times(&handle).map(|(start, _)| start) != Some(started) {
        return Some(false);
    }
    // SAFETY: a live handle with the right to end the process.
    Some(unsafe { TerminateProcess(handle.0, 1) }.is_ok())
}

pub(super) fn memory() -> Option<Memory> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure states its size.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    let mut memory = Memory {
        total: status.ullTotalPhys,
        used: status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
        swap_total: 0,
        swap_used: 0,
    };
    let mut performance = PERFORMANCE_INFORMATION::default();
    // SAFETY: the size passed is the structure's.
    let read = unsafe {
        GetPerformanceInfo(
            &mut performance,
            size_of::<PERFORMANCE_INFORMATION>() as u32,
        )
    };
    if read.is_ok() {
        let page = performance.PageSize as u64;
        let physical = performance.PhysicalTotal as u64;
        let beyond = |pages: usize| page.saturating_mul((pages as u64).saturating_sub(physical));
        memory.swap_total = beyond(performance.CommitLimit);
        memory.swap_used = beyond(performance.CommitTotal);
    }
    Some(memory)
}

pub(super) fn host_name() -> Result<String, Error> {
    let failed = || Error::Other("failed to retrieve host name".into());
    let mut size = 0;
    // SAFETY: no buffer asks for the size.
    let _ = unsafe { GetComputerNameExW(ComputerNamePhysicalDnsHostname, None, &mut size) };
    let mut buffer = vec![0u16; size as usize + 1];
    // SAFETY: the buffer holds `size` characters.
    unsafe {
        GetComputerNameExW(
            ComputerNamePhysicalDnsHostname,
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut size,
        )
    }
    .map_err(|_| failed())?;
    wide_until_nul(&buffer).into_string().map_err(|_| failed())
}

/// The mount paths of one volume.
fn mount_paths(volume: &[u16]) -> Vec<Vec<u16>> {
    let mut buffer = vec![0u16; 261];
    for _ in 0..3 {
        let mut needed = 0;
        // SAFETY: `volume` is NUL-terminated and the buffer is live.
        let read = unsafe {
            GetVolumePathNamesForVolumeNameW(
                PCWSTR(volume.as_ptr()),
                Some(&mut buffer),
                &mut needed,
            )
        };
        if read.is_ok() {
            return buffer
                .split(|c| *c == 0)
                .take_while(|p| !p.is_empty())
                .map(<[u16]>::to_vec)
                .collect();
        }
        if needed as usize <= buffer.len() {
            break;
        }
        buffer = vec![0u16; needed as usize];
    }
    Vec::new()
}

/// Every volume's GUID path, NUL-terminated.
fn volumes() -> Vec<[u16; 261]> {
    let mut found = Vec::new();
    let mut name = [0u16; 261];
    // SAFETY: a live buffer; the search handle is closed below.
    let Ok(search) = (unsafe { FindFirstVolumeW(&mut name) }) else {
        return found;
    };
    loop {
        found.push(name);
        // SAFETY: a live search handle and buffer.
        if unsafe { FindNextVolumeW(search, &mut name) }.is_err() {
            break;
        }
    }
    // SAFETY: the handle is closed once.
    let _ = unsafe { FindVolumeClose(search) };
    found
}

/// Fixed and removable volumes that answer, one entry for each place they are mounted.
pub(super) fn disks() -> Result<Vec<Disk>, Error> {
    let mut disks: Vec<Disk> = Vec::new();
    for volume in volumes() {
        let paths = mount_paths(&volume);
        if paths.is_empty() {
            continue;
        }
        let name = PCWSTR(volume.as_ptr());
        // SAFETY: `volume` is NUL-terminated.
        let drive = unsafe { GetDriveTypeW(name) };
        if drive != DRIVE_FIXED && drive != DRIVE_REMOVABLE {
            continue;
        }
        // SAFETY: as above; nothing is read back.
        if unsafe { GetVolumeInformationW(name, None, None, None, None, None) }.is_err() {
            continue;
        }
        disks.extend(paths.iter().map(|path| Disk {
            mount_point: PathBuf::from(OsString::from_wide(path)),
            total_space: 0,
            available_space: 0,
            removable: drive == DRIVE_REMOVABLE,
        }));
    }
    Ok(disks)
}

/// Total size and total free space (not the caller's quota), as sysinfo reports them.
pub(super) fn disk_space(mount_point: &Path) -> Option<(u64, u64)> {
    let path: Vec<u16> = mount_point.as_os_str().encode_wide().chain([0]).collect();
    let (mut total, mut free) = (0, 0);
    // SAFETY: a NUL-terminated path and two out-pointers.
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(path.as_ptr()),
            None,
            Some(&mut total),
            Some(&mut free),
        )
    }
    .ok()?;
    Some((total, free))
}

pub(super) fn networks() -> Result<HashMap<OsString, NetworkData>, Error> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: an out-pointer; the table is freed below.
    if unsafe { GetIfTable2(&mut table) } != ERROR_SUCCESS {
        return Err(Error::Other("no network interface table".into()));
    }
    // SAFETY: the table holds `NumEntries` rows from `Table` on.
    let rows = unsafe {
        std::slice::from_raw_parts(
            (&raw const (*table).Table).cast::<MIB_IF_ROW2>(),
            (*table).NumEntries as usize,
        )
    };
    let connected = rows.iter().filter(|row| {
        (row.TransmitLinkSpeed != 0 || row.ReceiveLinkSpeed != 0)
            && row.MediaConnectState != MediaConnectStateDisconnected
            && row.PhysicalAddressLength != 0
    });
    // sysinfo drops every interface whose GUID, without its first part, is shared.
    let tail = |g: &windows::core::GUID| (g.data2, g.data3, g.data4);
    let mut groups = HashMap::new();
    for row in connected.clone() {
        *groups.entry(tail(&row.InterfaceGuid)).or_insert(0) += 1;
    }
    let mut found: HashMap<OsString, NetworkData> = connected
        .filter(|row| groups[&tail(&row.InterfaceGuid)] == 1)
        .map(|row| {
            let data = NetworkData {
                received: row.InOctets,
                transmitted: row.OutOctets,
                networks: Vec::new(),
            };
            (wide_until_nul(&row.Alias), data)
        })
        .collect();
    // SAFETY: the table from GetIfTable2, freed once, after its last use.
    unsafe { FreeMibTable(table.cast()) };
    add_addresses(&mut found);
    Ok(found)
}

fn add_addresses(interfaces: &mut HashMap<OsString, NetworkData>) {
    let mut size = 15 * 1024u32;
    for _ in 0..3 {
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        let head = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: the buffer holds `size` bytes.
        let result = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC.0),
                GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_DNS_SERVER,
                None,
                Some(head),
                &mut size,
            )
        };
        if result == ERROR_BUFFER_OVERFLOW.0 {
            continue;
        }
        if result != ERROR_SUCCESS.0 {
            return;
        }
        let mut at = head.cast_const();
        while !at.is_null() {
            // SAFETY: a node of the list inside `buffer`.
            let adapter = unsafe { &*at };
            at = adapter.Next;
            // SAFETY: a NUL-terminated name inside `buffer`.
            let name = OsString::from_wide(unsafe { adapter.FriendlyName.as_wide() });
            let Some(data) = interfaces.get_mut(&name) else {
                continue;
            };
            let mut unicast = adapter.FirstUnicastAddress;
            while !unicast.is_null() {
                // SAFETY: a node of the adapter's address list inside `buffer`.
                let entry = unsafe { &*unicast };
                unicast = entry.Next;
                let socket = entry.Address.lpSockaddr;
                if socket.is_null() {
                    continue;
                }
                // SAFETY: the family says which address structure this is.
                let addr: Option<IpAddr> = unsafe {
                    match (*socket).sa_family {
                        AF_INET => {
                            let v4 = socket.cast::<SOCKADDR_IN>().read_unaligned();
                            Some(Ipv4Addr::from(v4.sin_addr.S_un.S_addr.to_ne_bytes()).into())
                        }
                        AF_INET6 => {
                            let v6 = socket.cast::<SOCKADDR_IN6>().read_unaligned();
                            Some(Ipv6Addr::from(v6.sin6_addr.u.Byte).into())
                        }
                        _ => None,
                    }
                };
                if let Some(addr) = addr {
                    let network = IpNetwork {
                        addr,
                        prefix: entry.OnLinkPrefixLength,
                    };
                    if !data.networks.contains(&network) {
                        data.networks.push(network);
                    }
                }
            }
        }
        return;
    }
}
