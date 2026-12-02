#[cfg(target_os = "macos")]
mod mac_view;
#[cfg(windows)]
mod win_view;

#[cfg(target_os = "macos")]
pub use mac_view::{
    apply_viewport, eval, focus_window, keys, mouse, mouse_batch, read_viewport,
    requires_exact_size, screenshot_masked, wait_slice, wheel,
};
#[cfg(windows)]
pub use win_view::{
    apply_viewport, eval, focus_window, keys, mouse, mouse_batch, read_viewport, screenshot_masked,
    wait_slice, wheel,
};
