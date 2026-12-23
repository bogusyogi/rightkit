use rightkit_overlay::OverlayStyle;

#[test]
fn capture_exclusion_is_off_in_the_presets() {
    for style in [
        OverlayStyle::PASSIVE,
        OverlayStyle::CLICK_THROUGH,
        OverlayStyle::KEYBOARD,
    ] {
        assert!(!style.exclude_from_capture);
    }
}

#[cfg(windows)]
#[test]
fn a_window_created_with_exclusion_reports_it() {
    use rightkit_overlay::windows::{create_overlay_window, set_capture_excluded};
    use rightkit_overlay::OverlayRect;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DestroyWindow, GetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    };

    let affinity = |hwnd: isize| {
        let mut value = u32::MAX;
        // SAFETY: `hwnd` is the live window created below and `value` outlives the call.
        assert!(unsafe { GetWindowDisplayAffinity(hwnd as _, &mut value) } != 0);
        value
    };
    // SAFETY: a null name returns the handle of the calling process's executable module.
    let hinstance = unsafe { GetModuleHandleW(std::ptr::null()) } as isize;
    let style = OverlayStyle {
        exclude_from_capture: true,
        ..OverlayStyle::PASSIVE
    };
    let rect = OverlayRect {
        x: 0,
        y: 0,
        width: 16,
        height: 16,
    };
    // The system "STATIC" class needs no registration.
    let hwnd = create_overlay_window(hinstance, "STATIC", "capture exclusion", rect, style);
    assert_ne!(hwnd, 0);
    assert_eq!(affinity(hwnd), WDA_EXCLUDEFROMCAPTURE);
    assert!(set_capture_excluded(hwnd, false));
    assert_eq!(affinity(hwnd), WDA_NONE);
    // SAFETY: this thread created the window.
    unsafe { DestroyWindow(hwnd as _) };
}
