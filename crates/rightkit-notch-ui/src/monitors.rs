//! The Win32 questions a docked panel asks: which monitors there are, their work area and
//! scale, the process's DPI mode, and moving a window to the desktop in front.
//!
//! `on_error` is called as `(operation, context)` right after a failed call, so the host can read
//! the thread's last error.

use crate::panels::{Bounds, MonitorSpec};
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MONITORINFOEXW, MonitorFromPoint,
    MonitorFromRect, MonitorFromWindow,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::{BOOL, Error, IUnknown, s, w};

fn monitor_info() -> MONITORINFOEXW {
    MONITORINFOEXW {
        monitorInfo: MONITORINFO {
            cbSize: size_of::<MONITORINFOEXW>() as u32,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// The monitor's device name, which is how a saved placement names it.
fn monitor_id(info: &MONITORINFOEXW) -> String {
    let end = info
        .szDevice
        .iter()
        .position(|c| *c == 0)
        .unwrap_or(info.szDevice.len());
    String::from_utf16_lossy(&info.szDevice[..end])
}

struct MonitorScan {
    found: Vec<MonitorSpec>,
    failed: bool,
    on_error: fn(&str, &str),
}

unsafe extern "system" fn enum_monitor(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    data: LPARAM,
) -> BOOL {
    // SAFETY: Win32 invokes this synchronously with a valid monitor, and `data` is the address of the
    // `MonitorScan` that `enumerate` passed and keeps alive for the whole call, with nothing else
    // using it meanwhile; `info` is a live MONITORINFOEXW with its size set. It only records data: no
    // windows are created or destroyed inside the callback.
    unsafe {
        let scan = &mut *(data.0 as *mut MonitorScan);
        let mut info = monitor_info();
        if GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool() {
            scan.found.push(MonitorSpec {
                id: monitor_id(&info),
                bounds: Bounds::from(info.monitorInfo.rcMonitor),
            });
        } else {
            scan.failed = true;
            (scan.on_error)("GetMonitorInfoW", "enum_monitor");
        }
    }
    true.into()
}

/// Every monitor, or `None` when any of them could not be read.
pub fn enumerate(on_error: fn(&str, &str)) -> Option<Vec<MonitorSpec>> {
    let mut scan = MonitorScan {
        found: Vec::new(),
        failed: false,
        on_error,
    };
    // SAFETY: `enum_monitor` runs synchronously inside the call, and the LPARAM is the address of `scan`,
    // a live local that nothing else touches until the call returns.
    let ok = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor),
            LPARAM(&mut scan as *mut _ as isize),
        )
    }
    .as_bool();
    if !ok {
        on_error("EnumDisplayMonitors", "enumerate_monitors");
        return None;
    }
    if scan.failed {
        return None;
    }
    Some(scan.found)
}

/// The work area of the monitor nearest `bounds`, or `bounds` itself when it cannot be read.
pub fn work_area(bounds: Bounds) -> Bounds {
    let rect: RECT = bounds.into();
    // SAFETY: plain queries on a rectangle; `info` has its size set, as the call requires.
    let work = unsafe {
        let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
        let mut info = monitor_info();
        GetMonitorInfoW(monitor, &mut info.monitorInfo)
            .as_bool()
            .then_some(info.monitorInfo.rcWork)
    };
    match work {
        Some(work) if work.right > work.left && work.bottom > work.top => Bounds::from(work),
        _ => bounds,
    }
}

/// The effective DPI of the monitor nearest `bounds`; 96 when it cannot be read.
pub fn dpi(bounds: Bounds) -> u32 {
    let rect: RECT = bounds.into();
    // SAFETY: a plain query on a rectangle.
    let monitor = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST) };
    let (mut x, mut y) = (0u32, 0u32);
    // SAFETY: `x` and `y` are live locals that the call writes; an invalid monitor makes it return an error.
    match unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) } {
        Ok(()) if x > 0 => x,
        _ => 96,
    }
}

pub fn primary_id() -> Option<String> {
    // SAFETY: a plain query; the origin resolves to the primary monitor by default.
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    id_of(monitor)
}

pub fn foreground_id() -> Option<String> {
    // SAFETY: plain queries; a null window or one on no monitor gives a null monitor.
    let monitor = unsafe {
        let front = GetForegroundWindow();
        if front.0.is_null() {
            return None;
        }
        MonitorFromWindow(front, MONITOR_DEFAULTTONULL)
    };
    if monitor.is_invalid() {
        return None;
    }
    id_of(monitor)
}

fn id_of(monitor: HMONITOR) -> Option<String> {
    let mut info = monitor_info();
    // SAFETY: `info` is a MONITORINFOEXW with its size set, as the call requires.
    unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) }
        .as_bool()
        .then(|| monitor_id(&info))
}

/// Moves `targets` to the virtual desktop of the foreground window. `on_com_failed` gets the
/// HRESULT when COM cannot be started on this thread.
pub fn move_to_foreground_desktop(targets: &[HWND], on_com_failed: fn(i32)) -> Result<(), Error> {
    static COM_STARTED: AtomicBool = AtomicBool::new(false);
    // SAFETY: plain COM calls on the UI thread; the interface is released on drop and the
    // GUID outlives the calls.
    unsafe {
        if !COM_STARTED.swap(true, Ordering::Relaxed) {
            let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            if started.is_err() {
                on_com_failed(started.0);
            }
        }
        let manager: IVirtualDesktopManager =
            CoCreateInstance(&VirtualDesktopManager, None::<&IUnknown>, CLSCTX_ALL)?;
        let front = GetForegroundWindow();
        if front.0.is_null() {
            return Err(Error::from(E_FAIL));
        }
        let desktop = manager.GetWindowDesktopId(front)?;
        let mut result = Ok(());
        for target in targets {
            if let Err(error) = manager.MoveWindowToDesktop(*target, &desktop) {
                result = Err(error);
            }
        }
        result
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DpiMode {
    PerMonitorV2,
    SystemAware,
    Unaware,
}

impl DpiMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PerMonitorV2 => "per_monitor_v2",
            Self::SystemAware => "system_aware",
            Self::Unaware => "unaware",
        }
    }
}

/// Makes the process per-monitor DPI aware, or system aware where that is refused.
pub fn configure_dpi_awareness(on_error: fn(&str, &str)) -> DpiMode {
    type SetContext = unsafe extern "system" fn(isize) -> BOOL;
    type SetAware = unsafe extern "system" fn() -> BOOL;
    const PER_MONITOR_AWARE_V2: isize = -4;
    // SAFETY: GetModuleHandleW and GetProcAddress get NUL-terminated literals (`w!`, `s!`) that outlive the
    // calls. Each transmute casts the address GetProcAddress returned for exactly that user32 export to
    // its documented system-ABI signature (`SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT) -> BOOL`,
    // the handle-sized context passed as an isize; `SetProcessDPIAware() -> BOOL`), and is called only
    // after that cast, on this thread.
    unsafe {
        let user32 = match GetModuleHandleW(w!("user32.dll")) {
            Ok(module) => module,
            Err(_) => {
                on_error("GetModuleHandleW", "dpi user32");
                return DpiMode::Unaware;
            }
        };
        if let Some(proc) = GetProcAddress(user32, s!("SetProcessDpiAwarenessContext")) {
            let set: SetContext = std::mem::transmute(proc);
            if set(PER_MONITOR_AWARE_V2).as_bool() {
                return DpiMode::PerMonitorV2;
            }
            on_error("SetProcessDpiAwarenessContext", "dpi per_monitor_v2");
        }
        if let Some(proc) = GetProcAddress(user32, s!("SetProcessDPIAware")) {
            let set: SetAware = std::mem::transmute(proc);
            if set().as_bool() {
                return DpiMode::SystemAware;
            }
            on_error("SetProcessDPIAware", "dpi system");
        }
    }
    DpiMode::Unaware
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_id_stops_at_nul() {
        let mut info = MONITORINFOEXW::default();
        for (i, c) in "\\\\.\\DISPLAY2".encode_utf16().enumerate() {
            info.szDevice[i] = c;
        }
        assert_eq!(monitor_id(&info), "\\\\.\\DISPLAY2");
    }

    #[test]
    fn monitor_id_empty_when_unset() {
        assert_eq!(monitor_id(&MONITORINFOEXW::default()), "");
    }

    #[test]
    fn monitor_id_full_length_without_nul() {
        let mut info = MONITORINFOEXW::default();
        info.szDevice.fill(b'A' as u16);
        assert_eq!(monitor_id(&info).len(), info.szDevice.len());
    }
}
