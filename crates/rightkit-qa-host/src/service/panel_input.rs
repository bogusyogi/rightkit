//! Pointer input for a panel this process paints itself and never shows in a hidden session.
use super::native_window::NativeTarget;
use rightkit_daemon::ServiceError;
use serde_json::{json, Value};
use std::ffi::c_void;
use std::thread::sleep;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE,
};

const PACE: Duration = Duration::from_millis(40);
const MK_LBUTTON: usize = 0x0001;
const WM_MOUSELEAVE: u32 = 0x02A3;

fn bad(message: impl Into<String>) -> Box<ServiceError> {
    Box::new(ServiceError::new("bad_request", message))
}

fn failed(message: impl Into<String>) -> Box<ServiceError> {
    Box::new(ServiceError::new("control_error", message))
}

/// The client pixel at `target: {across, down}` in a panel of `width` by `height`.
fn spot(params: &Value, width: i32, height: i32) -> Result<(i32, i32), Box<ServiceError>> {
    let part = |name: &str| {
        params["target"][name]
            .as_f64()
            .filter(|part| (0.0..=1.0).contains(part))
            .ok_or_else(|| bad("a hidden panel needs 'target': {across, down}, each from 0 to 1"))
    };
    let at = |part: f64, size: i32| ((part * f64::from(size)) as i32).min(size - 1);
    let (across, down) = (part("across")?, part("down")?);
    if width < 1 || height < 1 || width > i32::from(i16::MAX) || height > i32::from(i16::MAX) {
        return Err(failed(format!("the panel measures {width} by {height}")));
    }
    Ok((at(across, width), at(down, height)))
}

fn post(hwnd: HWND, message: u32, held: usize, at: isize) -> Result<(), Box<ServiceError>> {
    // SAFETY: only queues a message for the window; the handle is a plain value and no pointer crosses the call.
    unsafe { PostMessageW(Some(hwnd), message, WPARAM(held), LPARAM(at)) }
        .map_err(|e| failed(format!("PostMessage {message:#x} was refused: {e}")))
}

pub fn run(
    t: &NativeTarget,
    find: fn() -> Option<isize>,
    params: &Value,
) -> Result<Value, Box<ServiceError>> {
    let action = params["action"].as_str().unwrap_or_default();
    if !matches!(action, "move" | "click" | "leave") {
        return Err(bad(
            "a hidden panel takes the actions move, click and leave",
        ));
    }
    let handle = find().ok_or_else(|| {
        Box::new(ServiceError::retryable(
            "window_not_found",
            format!("native window '{}' not found", t.label),
        ))
    })?;
    let hwnd = HWND(handle as *mut c_void);
    let (mut owner, mut area) = (0u32, RECT::default());
    // SAFETY: queries on a window handle value; both locals are live while the calls write to them.
    let (measured, shown) = unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
        (
            GetClientRect(hwnd, &mut area).is_ok(),
            IsWindowVisible(hwnd).as_bool(),
        )
    };
    if owner != std::process::id() || !measured {
        return Err(failed("the panel is not a live window of this process"));
    }
    if shown {
        return Err(failed("the panel is on screen; it is not a hidden panel"));
    }
    if action == "leave" {
        post(hwnd, WM_MOUSELEAVE, 0, 0)?;
        return Ok(json!({"ok": true, "target": t.label, "action": action}));
    }
    let (x, y) = spot(params, area.right, area.bottom)?;
    let at = ((y << 16) | x) as isize;
    post(hwnd, WM_MOUSEMOVE, 0, at)?;
    if action == "click" {
        sleep(PACE);
        post(hwnd, WM_LBUTTONDOWN, MK_LBUTTON, at)?;
        sleep(PACE);
        post(hwnd, WM_LBUTTONUP, 0, at)?;
    }
    Ok(json!({
        "ok": true,
        "target": t.label,
        "action": action,
        "client": {"x": x, "y": y},
        "size": {"width": area.right, "height": area.bottom},
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_of_the_panel_is_a_pixel_inside_it() {
        let at = |across: f64, down: f64| {
            spot(
                &json!({"target": {"across": across, "down": down}}),
                750,
                125,
            )
        };
        assert_eq!(at(0.5, 0.0).ok(), Some((375, 0)));
        assert_eq!(at(1.0, 1.0).ok(), Some((749, 124)));
        assert!(at(1.1, 0.5).is_err());
        assert!(spot(&json!({"target": {"x": 3, "y": 4}}), 750, 125).is_err());
        assert!(spot(&json!({"target": {"across": 0.5, "down": 0.5}}), 0, 0).is_err());
    }
}
