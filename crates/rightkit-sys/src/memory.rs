//! OS memory-pressure sampling without external dependencies.
//!
//! - Windows: `GlobalMemoryStatusEx` (flags Warning at >=88% load or <1.5 GiB available,
//!   Critical at >=94% load or <768 MiB available).
//! - macOS: `sysctlbyname("kern.memorystatus_vm_pressure_level")` (`1` normal, `2` warning,
//!   `4` critical).
//! - Other platforms: reports [`MemoryPressure::Normal`].

/// Coarse system memory pressure level reported by the operating system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryPressure {
    Normal,
    Warning,
    Critical,
}

#[cfg(any(windows, test))]
const WIN_WARN_LOAD_PCT: u32 = 88;
#[cfg(any(windows, test))]
const WIN_CRIT_LOAD_PCT: u32 = 94;
#[cfg(any(windows, test))]
const WIN_WARN_AVAIL_BYTES: u64 = 1_536 * 1024 * 1024;
#[cfg(any(windows, test))]
const WIN_CRIT_AVAIL_BYTES: u64 = 768 * 1024 * 1024;

#[cfg(any(windows, test))]
fn classify_windows_memory(load_pct: u32, avail_phys_bytes: u64) -> MemoryPressure {
    if load_pct >= WIN_CRIT_LOAD_PCT || avail_phys_bytes < WIN_CRIT_AVAIL_BYTES {
        MemoryPressure::Critical
    } else if load_pct >= WIN_WARN_LOAD_PCT || avail_phys_bytes < WIN_WARN_AVAIL_BYTES {
        MemoryPressure::Warning
    } else {
        MemoryPressure::Normal
    }
}

#[cfg(any(target_os = "macos", test))]
fn classify_darwin_pressure(level: i32) -> MemoryPressure {
    if level >= 4 {
        MemoryPressure::Critical
    } else if level >= 2 {
        MemoryPressure::Warning
    } else {
        MemoryPressure::Normal
    }
}

/// Returns the current system memory pressure level.
#[cfg(windows)]
pub fn pressure() -> MemoryPressure {
    #[repr(C)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }

    let mut status = MemoryStatusEx {
        dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };
    // SAFETY: `status` is a valid, stack-allocated `MEMORYSTATUSEX` with `dw_length` set to its exact byte size.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    if ok == 0 {
        return MemoryPressure::Normal;
    }
    classify_windows_memory(status.dw_memory_load, status.ull_avail_phys)
}

/// Returns the current system memory pressure level.
#[cfg(target_os = "macos")]
pub fn pressure() -> MemoryPressure {
    let name = c"kern.memorystatus_vm_pressure_level";
    let mut level: i32 = 1;
    let mut size = std::mem::size_of::<i32>();
    // SAFETY: `name` is NUL-terminated; `level` and `size` are live stack pointers with exact byte size.
    let rc = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&mut level as *mut i32).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return MemoryPressure::Normal;
    }
    classify_darwin_pressure(level)
}

/// Returns the current system memory pressure level.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn pressure() -> MemoryPressure {
    MemoryPressure::Normal
}

/// Returns `true` when the OS reports warning or critical memory pressure.
pub fn is_memory_low() -> bool {
    !matches!(pressure(), MemoryPressure::Normal)
}

#[cfg(test)]
mod tests {
    use super::*;

    // rk-test: pure
    #[test]
    fn windows_thresholds_classify_normal_warning_and_critical() {
        let gib = 1024 * 1024 * 1024u64;
        assert_eq!(classify_windows_memory(45, 8 * gib), MemoryPressure::Normal);
        assert_eq!(
            classify_windows_memory(88, 8 * gib),
            MemoryPressure::Warning
        );
        assert_eq!(classify_windows_memory(50, gib), MemoryPressure::Warning);
        assert_eq!(
            classify_windows_memory(94, 8 * gib),
            MemoryPressure::Critical
        );
        assert_eq!(
            classify_windows_memory(50, 512 * 1024 * 1024),
            MemoryPressure::Critical
        );
    }

    // rk-test: pure
    #[test]
    fn darwin_levels_classify_normal_warning_and_critical() {
        assert_eq!(classify_darwin_pressure(1), MemoryPressure::Normal);
        assert_eq!(classify_darwin_pressure(2), MemoryPressure::Warning);
        assert_eq!(classify_darwin_pressure(4), MemoryPressure::Critical);
    }
}
