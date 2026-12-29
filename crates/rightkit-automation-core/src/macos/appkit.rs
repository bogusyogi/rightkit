//! NSWorkspace / NSRunningApplication / NSPasteboard through the Objective-C runtime.

use super::ffi::*;
use crate::model::*;
use crate::platform::ClipSnapshot;

const PLAIN: &str = "public.utf8-plain-text";

pub fn apps() -> Vec<AppInfo> {
    pump();
    pool(|| unsafe {
        let ws = msg0(class(c"NSWorkspace"), c"sharedWorkspace");
        let arr = msg0(ws, c"runningApplications");
        let n = msg_i64(arr, c"count");
        let mut out = vec![];
        for i in 0..n as usize {
            let a = msg_idx(arr, c"objectAtIndex:", i);
            // 0 = regular (Dock) apps; accessory/prohibited apps are not drivable UIs.
            if msg_i64(a, c"activationPolicy") != 0 || msg_bool(a, c"isTerminated") {
                continue;
            }
            if let Some(info) = info_of(a).filter(|i| alive(i.pid)) {
                out.push(info);
            }
        }
        out
    })
}

unsafe fn info_of(a: Id) -> Option<AppInfo> {
    let pid = msg_i64(a, c"processIdentifier") as i32;
    if pid <= 0 {
        return None;
    }
    let name = ns_to_string(msg0(a, c"localizedName")).unwrap_or_default();
    let bundle = ns_to_string(msg0(a, c"bundleIdentifier")).filter(|s| !s.is_empty());
    let path = ns_to_string(msg0(msg0(a, c"bundleURL"), c"path"));
    let launch = msg0(a, c"launchDate");
    let started =
        (!launch.is_null()).then(|| (msg_f64(launch, c"timeIntervalSince1970") * 1000.0) as u64);
    Some(AppInfo {
        pid,
        app_id: bundle.unwrap_or_else(|| name.to_ascii_lowercase()),
        name,
        path,
        started,
    })
}

/// The `NSRunningApplication` for `pid`, or null. Must run inside a [`pool`].
unsafe fn running(pid: i32) -> Id {
    let f: unsafe extern "C" fn(Id, Sel, i32) -> Id =
        std::mem::transmute(objc_msgSend as *const ());
    f(
        class(c"NSRunningApplication"),
        sel(c"runningApplicationWithProcessIdentifier:"),
        pid,
    )
}

pub fn app(pid: i32) -> Option<AppInfo> {
    pump();
    pool(|| unsafe {
        let a = running(pid);
        if a.is_null() || msg_bool(a, c"isTerminated") {
            None
        } else {
            info_of(a).filter(|i| alive(i.pid))
        }
    })
}

/// Like [`app`], but the application must carry a real, nonempty `bundleIdentifier` on the
/// very `NSRunningApplication` that was looked up. [`app`] falls back to the lowercased
/// localized name when there is none; that fallback is never accepted here, so the returned
/// `app_id` is always the application's bundle identity.
///
/// AppKit's `launchDate` is legitimately nil for a direct child that was not started through
/// LaunchServices. Only then, the kernel's own process birth time for that exact pid is used,
/// in the same milliseconds-since-epoch unit. The exact kernel `(tvsec, tvusec)` instant is read
/// before and after the AppKit lookup and must be identical; only then is it mapped to
/// milliseconds, so a recycled pid or a vanished process yields `started: None` (fail closed).
/// A positive AppKit launch date is always kept as is.
pub fn bundle_app(pid: i32) -> Option<AppInfo> {
    pump();
    pool(|| unsafe {
        let birth_before = kernel::birth(pid);
        let a = running(pid);
        if a.is_null() || msg_bool(a, c"isTerminated") {
            return None;
        }
        let bundle = ns_to_string(msg0(a, c"bundleIdentifier")).filter(|s| !s.is_empty())?;
        let mut info = info_of(a).filter(|i| i.pid == pid && alive(i.pid) && i.app_id == bundle)?;
        if info.started.is_none_or(|ms| ms == 0) {
            let birth_after = kernel::birth(pid);
            // Same live application still, and the same kernel process instance throughout.
            let same = !msg_bool(a, c"isTerminated")
                && msg_i64(a, c"processIdentifier") == i64::from(pid)
                && ns_to_string(msg0(a, c"bundleIdentifier")).as_deref() == Some(bundle.as_str());
            info.started = match (birth_before, birth_after) {
                (Some(before), Some(after)) if before == after && same => after.millis(),
                _ => None,
            };
        }
        Some(info)
    })
}

/// Kernel process facts through the public `proc_pidinfo(PROC_PIDTBSDINFO)`; no permission,
/// prompt, or Accessibility access is involved.
mod kernel {
    use std::ffi::c_void;
    use std::mem::{size_of, MaybeUninit};

    /// `struct proc_bsdinfo` from `<sys/proc_info.h>`: 136 bytes, `pbi_status` at offset 4,
    /// `pbi_pid` at offset 12, `pbi_start_tvsec` at offset 120, `pbi_start_tvusec` at 128.
    /// Fields this module never reads are opaque padding (`_`-prefixed), so no lint
    /// suppression is needed; the asserts below pin every field that is read.
    #[repr(C)]
    struct ProcBsdInfo {
        _pbi_flags: u32,
        pbi_status: u32,
        _pbi_xstatus: u32,
        pbi_pid: u32,
        /// `pbi_ppid` .. `rfu_1`: eight `u32` fields (offsets 16..48).
        _ids: [u8; 32],
        /// `pbi_comm[16]` and `pbi_name[32]` (offsets 48..96).
        _names: [u8; 48],
        /// `pbi_nfiles` .. `pbi_nice`: six 4-byte fields (offsets 96..120).
        _tty_and_nice: [u8; 24],
        pbi_start_tvsec: u64,
        pbi_start_tvusec: u64,
    }
    const _: () = assert!(size_of::<ProcBsdInfo>() == 136);
    const _: () = assert!(std::mem::offset_of!(ProcBsdInfo, pbi_pid) == 12);
    const _: () = assert!(std::mem::offset_of!(ProcBsdInfo, pbi_start_tvsec) == 120);
    const _: () = assert!(std::mem::offset_of!(ProcBsdInfo, pbi_start_tvusec) == 128);

    const PROC_PIDTBSDINFO: i32 = 3;
    /// `SZOMB` from `<sys/proc.h>`: exited, awaiting reap.
    const SZOMB: u32 = 5;

    extern "C" {
        fn proc_pidinfo(
            pid: i32,
            flavor: i32,
            arg: u64,
            buffer: *mut c_void,
            buffersize: i32,
        ) -> i32;
    }

    /// Exact kernel birth instant of a process: `(pbi_start_tvsec, pbi_start_tvusec)`, never
    /// truncated, so two readings are equal only when they are the same instant.
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub struct Birth {
        tvsec: u64,
        tvusec: u64,
    }

    impl Birth {
        /// Milliseconds since the Unix epoch, after the instants were compared exactly.
        /// `None` on overflow or a zero result.
        pub fn millis(self) -> Option<u64> {
            self.tvsec
                .checked_mul(1000)?
                .checked_add(self.tvusec / 1000)
                .filter(|ms| *ms > 0)
        }
    }

    /// Exact birth instant of the live process `pid`. `None` when the pid is invalid, the call
    /// fails or returns a short buffer, the kernel reports a different pid or a zombie, the
    /// microseconds are out of range, or the instant is zero.
    pub fn birth(pid: i32) -> Option<Birth> {
        let want = u32::try_from(pid).ok().filter(|p| *p > 0)?;
        let size = i32::try_from(size_of::<ProcBsdInfo>()).ok()?;
        let mut info = MaybeUninit::<ProcBsdInfo>::zeroed();
        // SAFETY: `info` is a writable buffer of exactly `size` bytes that the call fills.
        let written = unsafe {
            proc_pidinfo(
                pid,
                PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast::<c_void>(),
                size,
            )
        };
        if written != size {
            return None;
        }
        // SAFETY: the kernel filled the whole struct (`written == size`) and every field is a
        // plain integer or byte array, so any bit pattern is valid.
        let info = unsafe { info.assume_init() };
        if info.pbi_pid != want || info.pbi_status == SZOMB || info.pbi_start_tvusec >= 1_000_000 {
            return None;
        }
        (info.pbi_start_tvsec != 0 || info.pbi_start_tvusec != 0).then_some(Birth {
            tvsec: info.pbi_start_tvsec,
            tvusec: info.pbi_start_tvusec,
        })
    }
}

pub fn frontmost_pid() -> Option<i32> {
    pump();
    pool(|| unsafe {
        let ws = msg0(class(c"NSWorkspace"), c"sharedWorkspace");
        let a = msg0(ws, c"frontmostApplication");
        (!a.is_null()).then(|| msg_i64(a, c"processIdentifier") as i32)
    })
}

/// AXFrontmost on the app element, then NSRunningApplication activation.
pub fn activate(pid: i32) -> bool {
    let ax = super::ax::El::app(pid)
        .and_then(|e| e.set_bool("AXFrontmost", true))
        .is_ok();
    let ns = pool(|| unsafe {
        let f: unsafe extern "C" fn(Id, Sel, i32) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let a = f(
            class(c"NSRunningApplication"),
            sel(c"runningApplicationWithProcessIdentifier:"),
            pid,
        );
        !a.is_null() && msg_bool1_u64(a, c"activateWithOptions:", 1)
    });
    ax || ns
}

pub fn terminate(pid: i32) -> bool {
    pool(|| unsafe {
        let f: unsafe extern "C" fn(Id, Sel, i32) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let a = f(
            class(c"NSRunningApplication"),
            sel(c"runningApplicationWithProcessIdentifier:"),
            pid,
        );
        !a.is_null() && msg_bool(a, c"terminate")
    })
}

/// The bundle id `spec` will run as, decided before anything is launched. A bundle
/// id is itself; an `.app` path is resolved from its Info.plist (via `plutil`, which
/// reads XML and binary plists). Unresolvable specs fail closed.
pub fn resolve_launch(spec: &str) -> Result<String> {
    let target = spec.strip_prefix("hidden:").unwrap_or(spec);
    if !(target.contains('/') || target.ends_with(".app")) {
        return Ok(target.to_string());
    }
    let plist = std::path::Path::new(target).join("Contents/Info.plist");
    let out = std::process::Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleIdentifier", "raw", "-o", "-"])
        .arg(&plist)
        .output()
        .map_err(|e| Error::NotFound(format!("plutil: {e}")))?;
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || id.is_empty() {
        return Err(Error::NotFound(format!(
            "bundle id of {target} (is it an .app bundle?)"
        )));
    }
    Ok(id)
}

/// `open -g [-j] -n`: background, optionally hidden, always a NEW instance so
/// the run only ever terminates a process it started itself.
pub fn launch(spec: &str) -> Result<i32> {
    let (hidden, target) = match spec.strip_prefix("hidden:") {
        Some(t) => (true, t),
        None => (false, spec),
    };
    let before: std::collections::HashSet<i32> = apps().into_iter().map(|a| a.pid).collect();
    let mut cmd = std::process::Command::new("/usr/bin/open");
    cmd.arg("-g").arg("-n");
    if hidden {
        cmd.arg("-j");
    }
    if target.contains('/') || target.ends_with(".app") {
        cmd.arg(target);
    } else {
        cmd.args(["-b", target]);
    }
    let ok = cmd.status().map(|s| s.success()).unwrap_or(false);
    if !ok {
        return Err(Error::NotFound(format!("could not open {target}")));
    }
    for _ in 0..100 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let newest = apps().into_iter().find(|a| {
            !before.contains(&a.pid)
                && (a.app_id.eq_ignore_ascii_case(target)
                    || a.path.as_deref().is_some_and(|p| {
                        target.contains('/')
                            && p.trim_end_matches('/') == target.trim_end_matches('/')
                    }))
        });
        if let Some(a) = newest {
            return Ok(a.pid);
        }
    }
    Err(Error::NotFound(format!(
        "no new process appeared for {target} (already running apps are never adopted)"
    )))
}

// ---------------------------------------------------------------- pasteboard

/// A type that restoring the plain text may drop. The two nspasteboard.org notes say who wrote the
/// value; its concealed and transient marks must not be lost, so they make a paste refuse.
fn lossless_type(t: &str) -> bool {
    matches!(
        t,
        "public.utf8-plain-text"
            | "NSStringPboardType"
            | "public.utf16-external-plain-text"
            | "public.utf16-plain-text"
            | "com.apple.traditional-mac-plain-text"
            | "org.nspasteboard.AutoGeneratedType"
            | "org.nspasteboard.source"
    )
}

pub fn clip_change() -> u64 {
    pool(|| unsafe {
        msg_i64(
            msg0(class(c"NSPasteboard"), c"generalPasteboard"),
            c"changeCount",
        ) as u64
    })
}

pub fn clip_snapshot() -> Option<ClipSnapshot> {
    pool(|| unsafe {
        let pb = msg0(class(c"NSPasteboard"), c"generalPasteboard");
        let change = msg_i64(pb, c"changeCount") as u64;
        let types = msg0(pb, c"types");
        let n = if types.is_null() {
            0
        } else {
            msg_i64(types, c"count")
        };
        let mut lossless = true;
        for i in 0..n as usize {
            if let Some(t) = ns_to_string(msg_idx(types, c"objectAtIndex:", i)) {
                lossless &= lossless_type(&t);
            }
        }
        let text = ns_to_string(msg1(pb, c"stringForType:", ns_string(PLAIN)));
        Some(ClipSnapshot {
            text,
            lossless,
            change,
            formats: n as usize,
        })
    })
}

pub fn clip_write(text: &str) -> Option<u64> {
    pool(|| unsafe {
        let pb = msg0(class(c"NSPasteboard"), c"generalPasteboard");
        msg_i64(pb, c"clearContents");
        let ok = msg_bool2(pb, c"setString:forType:", ns_string(text), ns_string(PLAIN));
        ok.then(|| msg_i64(pb, c"changeCount") as u64)
    })
}

pub fn clip_restore(snap: &ClipSnapshot, expected: u64) -> bool {
    pool(|| unsafe {
        let pb = msg0(class(c"NSPasteboard"), c"generalPasteboard");
        if msg_i64(pb, c"changeCount") as u64 != expected {
            return false;
        }
        msg_i64(pb, c"clearContents");
        match &snap.text {
            Some(t) => msg_bool2(pb, c"setString:forType:", ns_string(t), ns_string(PLAIN)),
            None => true,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::lossless_type;

    #[test]
    fn a_secrecy_mark_makes_the_clipboard_lossy() {
        for mark in ["ConcealedType", "TransientType"] {
            assert!(
                !lossless_type(&format!("org.nspasteboard.{mark}")),
                "{mark}"
            );
        }
        for note in ["AutoGeneratedType", "source"] {
            assert!(lossless_type(&format!("org.nspasteboard.{note}")), "{note}");
        }
    }
}
