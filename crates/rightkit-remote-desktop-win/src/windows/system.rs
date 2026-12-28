//! Displays, DPI awareness, the console session and the input desktop.

use ::windows::Win32::Foundation::HANDLE;
use ::windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use ::windows::Win32::Graphics::Gdi::HMONITOR;
use ::windows::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSGetActiveConsoleSessionId};
use ::windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_CONTROL_FLAGS,
    DESKTOP_READOBJECTS, UOI_NAME,
};
use ::windows::Win32::System::Threading::GetCurrentProcessId;
use ::windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use ::windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use super::failed;
use crate::{Error, Monitor, Rect};

/// Makes this thread see physical pixels until dropped.
pub struct Aware(DPI_AWARENESS_CONTEXT);

impl Aware {
    pub fn enter() -> Self {
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for Aware {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

/// The displays attached to the desktop, with their system handles.
pub fn displays() -> Result<Vec<(HMONITOR, Monitor)>, Error> {
    let _aware = Aware::enter();
    let factory: IDXGIFactory1 =
        unsafe { CreateDXGIFactory1() }.map_err(failed("CreateDXGIFactory1"))?;
    let mut found: Vec<(HMONITOR, Monitor)> = Vec::new();
    let mut adapter_index = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(adapter_index) } {
        adapter_index += 1;
        let mut output_index = 0;
        while let Ok(output) = unsafe { adapter.EnumOutputs(output_index) } {
            output_index += 1;
            let Ok(desc) = (unsafe { output.GetDesc() }) else {
                continue;
            };
            if !desc.AttachedToDesktop.as_bool() || found.iter().any(|(h, _)| *h == desc.Monitor) {
                continue;
            }
            let r = desc.DesktopCoordinates;
            let (mut dpi, mut dpi_y) = (96, 96);
            let _ =
                unsafe { GetDpiForMonitor(desc.Monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y) };
            let end = desc
                .DeviceName
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(desc.DeviceName.len());
            found.push((
                desc.Monitor,
                Monitor {
                    name: String::from_utf16_lossy(&desc.DeviceName[..end]),
                    rect: Rect {
                        x: r.left,
                        y: r.top,
                        width: (r.right - r.left).max(0) as u32,
                        height: (r.bottom - r.top).max(0) as u32,
                    },
                    dpi,
                    primary: r.left == 0 && r.top == 0,
                },
            ));
        }
    }
    Ok(found)
}

/// The rectangle spanning every display. The caller's thread must be [`Aware`].
pub fn virtual_desktop() -> Rect {
    unsafe {
        Rect {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1) as u32,
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1) as u32,
        }
    }
}

pub fn on_console() -> bool {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.is_ok()
        && session == unsafe { WTSGetActiveConsoleSessionId() }
}

/// Whether the desktop receiving input is the user's own, not the lock screen or secure desktop.
pub fn on_user_desktop() -> bool {
    let Ok(desktop) =
        (unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) })
    else {
        return false;
    };
    let mut name = [0u16; 64];
    let read = unsafe {
        GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            size_of_val(&name) as u32,
            None,
        )
    };
    let _ = unsafe { CloseDesktop(desktop) };
    let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
    read.is_ok() && String::from_utf16_lossy(&name[..end]).eq_ignore_ascii_case("Default")
}
