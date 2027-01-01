#[cfg(target_os = "linux")]
mod linux_view;
#[cfg(target_os = "macos")]
mod mac_view;
#[cfg(windows)]
mod win_view;

#[cfg(target_os = "linux")]
pub use linux_view::{
    apply_viewport, eval, focus_window, keys, mouse, mouse_batch, read_viewport,
    requires_exact_size, screenshot_masked, wait_slice, wheel,
};
#[cfg(target_os = "macos")]
pub use mac_view::{
    apply_viewport, dispatch_batch, edit_unless_key, eval, eval_with_timeout, focus_window, keys,
    keys_within, mute_tooltips, read_viewport, requires_exact_size, screenshot_masked, wait_slice,
    wheel,
};
#[cfg(all(target_os = "macos", feature = "live-window-test"))]
pub use mac_view::{tooltip_panel_shows, tooltip_state, tooltips_shown};
#[cfg(windows)]
pub use win_view::drop_file;
#[cfg(windows)]
pub use win_view::{
    apply_viewport, eval, focus_window, keys, mouse, mouse_batch, read_viewport, screenshot_masked,
    wait_slice, wheel,
};
