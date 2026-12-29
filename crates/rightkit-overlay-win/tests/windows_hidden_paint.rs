//! Non-interactive regression for an overlay that has never been shown.
//! Applying capture protection can invalidate its client area before the first frame.
#![cfg(windows)]

use std::ptr;
use std::time::{Duration, Instant};

use rightkit_overlay::windows::set_capture_excluded;
use rightkit_overlay_win::{OverlayConfig, OverlayWindow};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::GetUpdateRect;
use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;

#[test]
fn capture_protected_hidden_overlay_drains_pending_paint() {
    let mut config = OverlayConfig::passive("hidden-paint");
    config.click_through = true;
    let window = OverlayWindow::create(config).expect("create hidden overlay");
    let raw = window.handle().hwnd();
    assert_ne!(raw, 0);
    let hwnd = raw as HWND;
    // SAFETY: the owner lives until this test drops the window.
    assert_eq!(unsafe { IsWindowVisible(hwnd) }, 0);
    for excluded in [true, false, true] {
        assert!(set_capture_excluded(raw, excluded), "set capture policy");
        let deadline = Instant::now() + Duration::from_secs(2);
        // SAFETY: null requests a boolean only. Never erase or acknowledge paint from
        // this thread. A pending region must be cleared by the real owner procedure.
        while unsafe { GetUpdateRect(hwnd, ptr::null_mut(), 0) } != 0 {
            assert!(
                Instant::now() < deadline,
                "hidden overlay never cleared WM_PAINT with capture exclusion {excluded}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            window.handle().hwnd(),
            raw,
            "owner exited instead of idling"
        );
        // SAFETY: the same owner is alive. Capture policy must never show the window.
        assert_eq!(unsafe { IsWindowVisible(hwnd) }, 0);
    }
}
