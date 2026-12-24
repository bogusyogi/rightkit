//! A temp file for an external writer, with ownership evidence a later sweep can verify.
//!
//! An encoder or another child process writes its output to a temp path beside the final file; the
//! caller then publishes it. If the process that owns the work is killed mid-write the temp stays.
//! [`crate::sweep_stale_temps`] cannot remove it, because a name shaped like a temp proves no
//! ownership (it may be an imported record). [`OwnedTemp`] makes the ownership provable:
//!
//! * [`OwnedTemp::create`] reserves the temp path `.<leaf>.rkowned-<pid>-<n>` beside `target` with an
//!   exclusive empty file, and writes the evidence next to it in `<temp>.rkowner`, created
//!   exclusively: a magic line, the caller's `owner` label, the name of this computer, a hash of
//!   its machine id, a hash of the boot session, the pid of the process that made the reservation,
//!   and the temp's own file name.
//! * [`OwnedTemp::path`] is handed to the child process (it may rewrite or replace the file).
//! * [`OwnedTemp::publish`] publishes it with [`crate::publish_file_with`] and removes the evidence.
//! * [`OwnedTemp::discard`] removes an unpublished temp and then its evidence. Dropping an
//!   unpublished temp attempts the same cleanup and keeps the evidence if removing the temp fails.
//! * [`sweep_owned_temps`] removes a temp only when all of this holds: there is a `.rkowner` record
//!   in the directory that this module wrote (magic line) for the same `owner` label; the temp name
//!   the record names is the record's own file name without the suffix and is a plain file name;
//!   the recorded computer is this one by both name and machine id, and the recorded boot session
//!   is the current one (a record lacking any of the three, or one this computer cannot compare,
//!   is left alone); the recorded pid is **confirmed dead** (a pid that is alive, ours, or whose
//!   liveness cannot be established keeps the temp); and, immediately before the unlink, the temp
//!   is a regular file and
//!   not a link (checked on an open handle on Unix). A name without a record is never touched.
//!   A record whose temp is already gone is removed.
//! * [`sweep_owned_temps_in_local_only_dir`] is the same sweep without the boot session, for a
//!   folder that only this computer writes: it also removes what was left before a reboot.
//!
//! The machine id is `/etc/machine-id` (Linux), the hardware UUID (macOS) or `MachineGuid`
//! (Windows). The boot session is `boot_id` and the pid namespace (Linux),
//! `kern.bootsessionuuid` (macOS) or the kernel's boot time (Windows). Other systems have neither
//! here. Cloned computers share name and machine id, so in a shared folder only the boot session
//! tells them apart, and a temp left from before a reboot is kept. Windows moves its boot time
//! when the clock is set, which also only keeps temps. Copies of one running virtual machine's
//! memory still pass for one.
//!
//! A pid can be reused by an unrelated process after the owner dies. That only keeps a temp that
//! could have been removed (the recorded pid then looks alive); it never removes one that is in use.

use crate::atomic::{publish_file_with, AtomicWriteOptions, SweepReport};
use crate::error::{FsError, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MAGIC: &str = "rightkit-owned-temp 1";
const RECORD_SUFFIX: &str = ".rkowner";
const MARKER: &str = ".rkowned-";
const MAX_RECORD_BYTES: u64 = 4096;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A reserved temp path for an external writer. See the module docs.
#[derive(Debug)]
#[must_use = "dropping an unpublished OwnedTemp attempts to remove its temp"]
pub struct OwnedTemp {
    target: PathBuf,
    temp: PathBuf,
    record: PathBuf,
    done: bool,
}

impl OwnedTemp {
    /// Reserve a temp beside `target` and record the evidence a later [`sweep_owned_temps`] with the
    /// same `owner` label can verify. `owner` must be non-empty, one line, without control
    /// characters. `target`'s final name must not be shaped like a temp name this crate generates
    /// ([`FsError::BadName`]); its directory must exist.
    pub fn create(target: &Path, owner: &str) -> Result<OwnedTemp> {
        if owner.is_empty() || owner.chars().any(char::is_control) {
            return Err(FsError::BadName(owner.to_string()));
        }
        let leaf = target
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| FsError::BadName(target.display().to_string()))?;
        crate::atomic::reject_reserved_name(leaf)?;
        let dir = match target.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        let short: String = leaf.chars().take(100).collect();
        let host = this_host().map_or_else(String::new, |h| format!("host={h}\n"));
        let machine = this_machine().map_or_else(String::new, |m| format!("machine={m}\n"));
        let boot = this_boot().map_or_else(String::new, |b| format!("boot={b}\n"));
        for _ in 0..16 {
            let name = format!(
                ".{short}{MARKER}{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            );
            let temp = dir.join(&name);
            let record = dir.join(format!("{name}{RECORD_SUFFIX}"));
            // The record first: a temp without a record is never swept, so a crash between the two
            // creates leaves only a record whose temp is absent, which the sweep removes.
            let mut record_file = match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&record)
            {
                Ok(f) => f,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(FsError::io(&record, e)),
            };
            let body = format!(
                "{MAGIC}\nowner={owner}\n{host}{machine}{boot}pid={}\ntemp={name}\n",
                std::process::id()
            );
            if let Err(e) = record_file
                .write_all(body.as_bytes())
                .and_then(|()| record_file.sync_all())
            {
                drop(record_file);
                let _ = fs::remove_file(&record);
                return Err(FsError::io(&record, e));
            }
            drop(record_file);
            match OpenOptions::new().write(true).create_new(true).open(&temp) {
                Ok(_) => {
                    return Ok(OwnedTemp {
                        target: target.to_path_buf(),
                        temp,
                        record,
                        done: false,
                    })
                }
                Err(e) => {
                    let _ = fs::remove_file(&record);
                    if e.kind() == io::ErrorKind::AlreadyExists {
                        continue;
                    }
                    return Err(FsError::io(&temp, e));
                }
            }
        }
        Err(FsError::AlreadyExists(target.to_path_buf()))
    }

    /// The temp path to hand to the writer. It exists (empty) until the writer replaces or fills it.
    pub fn path(&self) -> &Path {
        &self.temp
    }

    /// The final path this temp will be published at.
    pub fn target(&self) -> &Path {
        &self.target
    }

    /// Remove the unpublished temp and its ownership record. Close any writer first.
    /// If the temp cannot be removed, its record remains available to [`sweep_owned_temps`].
    pub fn discard(mut self) -> Result<()> {
        self.done = true;
        self.remove_unpublished()
    }

    fn remove_unpublished(&self) -> Result<()> {
        remove_file_if_present(&self.temp)?;
        remove_file_if_present(&self.record)
    }

    /// Publish the finished temp at the target, as [`publish_file_with`]; the writer must have
    /// closed it. On success the evidence record is removed. On failure nothing is removed here
    /// (the temp and its record remain, and dropping `self` cleans them up).
    pub fn publish(mut self, options: AtomicWriteOptions) -> Result<()> {
        let result = publish_file_with(&self.temp, &self.target, options);
        // `ReplacedBut...` errors mean the target holds the new content: the temp is consumed.
        if result.is_ok() || result.as_ref().is_err_and(FsError::target_replaced) {
            self.done = true;
            let _ = fs::remove_file(&self.record);
        }
        result
    }
}

impl Drop for OwnedTemp {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.remove_unpublished();
        }
    }
}

fn remove_file_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(FsError::io(path, e)),
    }
}

/// This computer's name as a record holds it; `None` when it cannot be read or tells no computer
/// apart.
fn this_host() -> Option<String> {
    host_identity(&crate::host_name())
}

/// `raw` as a record holds it. Any computer may be called `localhost...`, so two of them on a shared
/// folder would pass for one: such a name identifies none.
fn host_identity(raw: &str) -> Option<String> {
    let name: String = raw.chars().filter(|c| !c.is_control()).collect();
    let shared = name == "unknown" || name.to_ascii_lowercase().starts_with("localhost");
    (!shared).then_some(name)
}

/// This computer's machine id as a record holds it; `None` when it has no readable one.
fn this_machine() -> Option<String> {
    machine_identity(&machine_id()?)
}

/// The current boot session as a record holds it; `None` when any part cannot be read.
fn this_boot() -> Option<String> {
    Some(hashed("boot", &boot_session()?))
}

/// The hash of the machine id `raw`. `None` for anything but 32 hex digits (dashes aside), and for
/// all zeros: such a value identifies none.
fn machine_identity(raw: &str) -> Option<String> {
    let id = raw.trim().replace('-', "").to_ascii_lowercase();
    let valid = id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit());
    (valid && !id.bytes().all(|b| b == b'0')).then(|| hashed("machine", &id))
}

/// A SHA-256 of `value`, so what names this computer or boot never reaches a shared folder.
fn hashed(kind: &str, value: &str) -> String {
    let digest = Sha256::digest(format!("rightkit-owned-temp {kind} {value}").as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(target_os = "linux")]
fn machine_id() -> Option<String> {
    fs::read_to_string("/etc/machine-id").ok()
}

#[cfg(target_os = "macos")]
fn machine_id() -> Option<String> {
    let mut uuid = [0u8; 16];
    let wait = libc::timespec {
        tv_sec: 5,
        tv_nsec: 0,
    };
    // SAFETY: `uuid` holds the 16 bytes the call writes, and `wait` outlives the call.
    if unsafe { libc::gethostuuid(uuid.as_mut_ptr(), &wait) } != 0 {
        return None;
    }
    Some(uuid.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(windows)]
fn machine_id() -> Option<String> {
    use std::ffi::c_void;
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(
            key: *mut c_void,
            subkey: *const u16,
            value: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut c_void,
            len: *mut u32,
        ) -> i32;
    }
    // The predefined handle is the 32-bit value sign-extended.
    const HKEY_LOCAL_MACHINE: isize = 0x8000_0002_u32 as i32 as isize;
    const RRF_RT_REG_SZ: u32 = 0x2;
    const RRF_SUBKEY_WOW6464KEY: u32 = 0x0001_0000;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let subkey = wide(r"SOFTWARE\Microsoft\Cryptography");
    let value = wide("MachineGuid");
    let mut data = [0u16; 64];
    let mut len = std::mem::size_of_val(&data) as u32;
    // SAFETY: the name buffers are NUL-terminated and `data` holds `len` writable bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE as *mut c_void,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            std::ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if status != 0 {
        return None;
    }
    let text = String::from_utf16_lossy(&data);
    Some(text.split('\0').next()?.to_string())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn machine_id() -> Option<String> {
    None
}

/// The boot id and this process's pid namespace: containers can share everything else, yet a pid
/// means something only inside its namespace.
#[cfg(target_os = "linux")]
fn boot_session() -> Option<String> {
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let boot = boot.trim();
    let pids = fs::read_link("/proc/self/ns/pid").ok()?;
    (!boot.is_empty()).then_some(())?;
    Some(format!("{boot} {}", pids.to_str()?))
}

#[cfg(target_os = "macos")]
fn boot_session() -> Option<String> {
    let mut data = [0u8; 64];
    let mut len = data.len();
    // SAFETY: the name is NUL-terminated and `data` holds `len` writable bytes.
    let status = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            data.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 {
        return None;
    }
    let text = std::str::from_utf8(data.get(..len)?).ok()?;
    let text = text.trim_end_matches('\0');
    (!text.is_empty()).then(|| text.to_string())
}

/// The kernel's boot time, in 100 ns units. It stays put within a boot unless the clock is set,
/// and then records stop matching, which only keeps temps.
#[cfg(windows)]
fn boot_session() -> Option<String> {
    use std::ffi::c_void;
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQuerySystemInformation(
            class: i32,
            data: *mut c_void,
            len: u32,
            returned: *mut u32,
        ) -> i32;
    }
    const SYSTEM_TIME_OF_DAY_INFORMATION: i32 = 3;
    // The structure is 48 bytes and starts with the boot time.
    let mut data = [0u64; 6];
    // SAFETY: `data` holds the 48 writable bytes passed as its length.
    let status = unsafe {
        NtQuerySystemInformation(
            SYSTEM_TIME_OF_DAY_INFORMATION,
            data.as_mut_ptr().cast(),
            std::mem::size_of_val(&data) as u32,
            std::ptr::null_mut(),
        )
    };
    (status == 0 && data[0] != 0).then(|| data[0].to_string())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn boot_session() -> Option<String> {
    None
}

/// What a record file said, if it was one of ours.
struct Record {
    owner: String,
    host: Option<String>,
    machine: Option<String>,
    boot: Option<String>,
    pid: u32,
    temp: String,
}

fn read_record(path: &Path) -> Option<Record> {
    let file = fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_RECORD_BYTES).read_to_string(&mut text).ok()?;
    let mut lines = text.lines();
    if lines.next()? != MAGIC {
        return None;
    }
    let (mut owner, mut host, mut machine, mut boot) = (None, None, None, None);
    let (mut pid, mut temp) = (None, None);
    for line in lines {
        if let Some(v) = line.strip_prefix("owner=") {
            owner = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("host=") {
            host = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("machine=") {
            machine = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("boot=") {
            boot = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("pid=") {
            pid = v.parse::<u32>().ok();
        } else if let Some(v) = line.strip_prefix("temp=") {
            temp = Some(v.to_string());
        }
    }
    Some(Record {
        owner: owner?,
        host,
        machine,
        boot,
        pid: pid?,
        temp: temp?,
    })
}

/// Remove the temps in `dir` that [`OwnedTemp::create`] reserved with this `owner` label and whose
/// recorded process is confirmed dead. See the module docs for every condition. The report's
/// `removed` counts temps removed; `retained_live` counts temps kept because the recorded process is
/// this one or alive, `retained_unknown` those whose liveness could not be established, records
/// from another, an unnamed or an unidentified computer or from another boot included.
/// `retained_other` counts temps kept for any other reason (a record that does not match its name, a
/// temp that is not a regular file). A missing `dir` is an empty report.
pub fn sweep_owned_temps(dir: &Path, owner: &str) -> Result<SweepReport> {
    sweep(dir, owner, true)
}

/// [`sweep_owned_temps`] for a folder that **only this computer writes**, such as a per-user
/// app-data folder: the computer's name and machine id must still match, the boot session need
/// not, so a temp left by a crash before a reboot is removed too.
///
/// Never use it on a folder another computer can write: a cloned computer shares name and machine
/// id, and its live temp would be removed. Nor on one that processes in separate pid namespaces
/// (containers, sandboxes) share, since their pids cannot be compared.
pub fn sweep_owned_temps_in_local_only_dir(dir: &Path, owner: &str) -> Result<SweepReport> {
    sweep(dir, owner, false)
}

fn sweep(dir: &Path, owner: &str, require_same_boot: bool) -> Result<SweepReport> {
    let mut report = SweepReport {
        retained_counted: true,
        ..SweepReport::default()
    };
    let host = this_host();
    let machine = this_machine();
    let boot = this_boot();
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(report),
        Err(e) => return Err(FsError::io(dir, e)),
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = file_name.strip_suffix(RECORD_SUFFIX) else {
            continue;
        };
        let record_path = entry.path();
        let Some(record) = read_record(&record_path) else {
            continue;
        };
        if record.owner != owner {
            continue;
        }
        // The record may only name the temp that carries its own name.
        if record.temp != stem || !stem.contains(MARKER) || stem.contains(['/', '\\']) {
            report.retained_other += 1;
            continue;
        }
        // A pid means something only on the computer that recorded it: in a shared folder another
        // computer's running writer would look dead here. Computers can share a name, so the
        // machine id must match too, and clones share both, which the boot session tells apart.
        // Anything missing is the same doubt.
        let same_host = record.host.is_some() && record.host == host;
        let same_machine = record.machine.is_some() && record.machine == machine;
        let same_boot = record.boot.is_some() && record.boot == boot;
        if !(same_host && same_machine && (same_boot || !require_same_boot)) {
            report.retained_unknown += 1;
            continue;
        }
        if record.pid == std::process::id() {
            report.retained_live += 1;
            continue;
        }
        match crate::process_liveness(record.pid) {
            crate::ProcessLiveness::Alive => {
                report.retained_live += 1;
                continue;
            }
            crate::ProcessLiveness::Unknown => {
                report.retained_unknown += 1;
                continue;
            }
            crate::ProcessLiveness::Dead => {}
        }
        let temp_path = dir.join(stem);
        match remove_regular_file(&temp_path) {
            Ok(Removal::Removed) => {
                report.removed += 1;
                let _ = fs::remove_file(&record_path);
            }
            Ok(Removal::Absent) => {
                let _ = fs::remove_file(&record_path);
            }
            Ok(Removal::NotRegular) | Err(_) => report.retained_other += 1,
        }
    }
    Ok(report)
}

enum Removal {
    Removed,
    Absent,
    NotRegular,
}

/// Unlink `path` only if it is a regular file and not a link, checked immediately before the
/// unlink. On Unix the check is on a handle opened without following links, and the unlink happens
/// only when the name still refers to that same file.
fn remove_regular_file(path: &Path) -> Result<Removal> {
    let before = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Removal::Absent),
        Err(e) => return Err(FsError::io(path, e)),
    };
    if before.file_type().is_symlink() || !before.is_file() {
        return Ok(Removal::NotRegular);
    }
    let file = match crate::handle::open_read_nofollow(path, &crate::handle::ReadOptions::new()) {
        Ok(f) => f,
        Err(FsError::Symlink(_) | FsError::NotAFile(_)) => return Ok(Removal::NotRegular),
        Err(e) if e.is_not_found() => return Ok(Removal::Absent),
        Err(e) => return Err(e),
    };
    let opened = crate::file_key::FileKey::of_file(&file, path)?;
    // The name must still be the file we opened.
    match crate::file_key::FileKey::of_path(path) {
        Ok(now) if now == opened => {}
        Ok(_) => return Ok(Removal::NotRegular),
        Err(e) if e.is_not_found() => return Ok(Removal::Absent),
        Err(e) => return Err(e),
    }
    drop(file);
    crate::transient::retry_transient(|| fs::remove_file(path))
        .map_err(|e| FsError::io(path, e))?;
    Ok(Removal::Removed)
}

#[cfg(test)]
mod tests {
    use super::{boot_session, host_identity, machine_identity, this_boot, this_machine};

    #[test]
    fn a_localhost_name_identifies_no_computer() {
        for name in ["localhost", "Localhost", "localhost.localdomain", "unknown"] {
            assert_eq!(host_identity(name), None, "{name}");
        }
        assert_eq!(
            host_identity("build-mac.local").as_deref(),
            Some("build-mac.local")
        );
    }

    #[test]
    fn a_machine_identity_is_a_hash_of_a_real_id() {
        let id = "0123456789abcdef0123456789abcdef";
        let zeros = "0".repeat(32);
        for bad in ["", "uninitialized\n", "abc", zeros.as_str()] {
            assert_eq!(machine_identity(bad), None, "{bad:?}");
        }
        let plain = machine_identity(&format!("{id}\n")).unwrap();
        assert_eq!(
            machine_identity("01234567-89AB-CDEF-0123-456789ABCDEF").as_ref(),
            Some(&plain)
        );
        assert_eq!(plain.len(), 64);
        assert!(!plain.contains(id));
    }

    /// The sweep tests expect removal only where a record has these, so a system call that failed
    /// would pass them by keeping every temp. A Linux container may lack a machine id.
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[test]
    fn this_boot_is_identified_and_stays_the_same() {
        let session = boot_session();
        assert!(session.is_some());
        assert_eq!(boot_session(), session);
        assert!(this_boot().is_some());
        #[cfg(not(target_os = "linux"))]
        assert!(this_machine().is_some());
        assert_eq!(this_machine(), this_machine());
    }
}
