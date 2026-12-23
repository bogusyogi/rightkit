//! The native hub window's morph from and to the pill (macOS): the main-thread check of
//! `appkit_window` in front of the pill view's two hub entry points.

#![cfg(all(target_os = "macos", feature = "tauri"))]

use rightkit_dictation_pill::appkit_window::main_thread_window;
use rightkit_dictation_pill::native_view::NativeView;

/// Animate the hub window from the pill. Refused off the AppKit main thread or without a window.
pub fn animate_hub_from_pill<R: tauri::Runtime>(
    view: &NativeView,
    window: &tauri::WebviewWindow<R>,
) -> Result<(), String> {
    let pointer = main_thread_window(window.ns_window())?;
    // SAFETY: `pointer` is this live window's NSWindow from `ns_window()`; `window` is borrowed
    // for the whole synchronous call, so the window outlives it; the call is on the AppKit main
    // thread (checked above); the Swift side retains the window before its asynchronous hop.
    unsafe { view.animate_hub_from_pill(pointer) };
    Ok(())
}

/// Animate the hub window to the pill. Refused off the AppKit main thread or without a window.
pub fn animate_hub_to_pill<R: tauri::Runtime>(
    view: &NativeView,
    window: &tauri::Window<R>,
) -> Result<(), String> {
    let pointer = main_thread_window(window.ns_window())?;
    // SAFETY: same contract as `animate_hub_from_pill`: a live NSWindow borrowed for the whole
    // synchronous call, on the AppKit main thread, retained by Swift before its asynchronous hop.
    unsafe { view.animate_hub_to_pill(pointer) };
    Ok(())
}
