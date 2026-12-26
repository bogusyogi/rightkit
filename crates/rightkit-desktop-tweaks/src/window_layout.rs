//! Window snapping: halves, thirds, fourths, maximise, resize, nudge, move between displays and
//! restore, over the work area of the window's monitor. [`frame`] and [`on_display`] are the
//! arithmetic; [`apply`] moves the foreground window of another process, keeping its visible
//! (DWM) frame on the target and remembering where it was for [`Action::Restore`]. The host
//! names the actions, chooses their shortcuts and registers them.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{LazyLock, Mutex, PoisonError};

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect, MonitorFromWindow,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    IsZoomed, SW_RESTORE, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow,
};
use windows::core::BOOL;

const RESIZE_STEP: f64 = 30.0;
const NUDGE_SHARE: f64 = 0.05;
const ALMOST_SHARE: f64 = 0.95;
const MIN_GROW_W: f64 = 200.0;
const MIN_GROW_H: f64 = 150.0;
const MEMORY_LIMIT: usize = 128;

static MEMORY: LazyLock<Mutex<HashMap<isize, Rect>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    fn from_rect(r: RECT) -> Self {
        Self {
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    CenterHalf,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    FirstThird,
    CenterThird,
    LastThird,
    FirstTwoThirds,
    CenterTwoThirds,
    LastTwoThirds,
    FirstFourth,
    SecondFourth,
    ThirdFourth,
    LastFourth,
    FirstThreeFourths,
    LastThreeFourths,
    Maximize,
    AlmostMaximize,
    MaximizeHeight,
    Larger,
    Smaller,
    Center,
    Restore,
    NextDisplay,
    PreviousDisplay,
    NudgeLeft,
    NudgeRight,
    NudgeUp,
    NudgeDown,
}

pub const ALL: [Action; 34] = [
    Action::LeftHalf,
    Action::RightHalf,
    Action::TopHalf,
    Action::BottomHalf,
    Action::CenterHalf,
    Action::TopLeft,
    Action::TopRight,
    Action::BottomLeft,
    Action::BottomRight,
    Action::FirstThird,
    Action::CenterThird,
    Action::LastThird,
    Action::FirstTwoThirds,
    Action::CenterTwoThirds,
    Action::LastTwoThirds,
    Action::FirstFourth,
    Action::SecondFourth,
    Action::ThirdFourth,
    Action::LastFourth,
    Action::FirstThreeFourths,
    Action::LastThreeFourths,
    Action::Maximize,
    Action::AlmostMaximize,
    Action::MaximizeHeight,
    Action::Larger,
    Action::Smaller,
    Action::Center,
    Action::Restore,
    Action::NextDisplay,
    Action::PreviousDisplay,
    Action::NudgeLeft,
    Action::NudgeRight,
    Action::NudgeUp,
    Action::NudgeDown,
];

impl Action {
    pub fn id(self) -> &'static str {
        match self {
            Action::LeftHalf => "leftHalf",
            Action::RightHalf => "rightHalf",
            Action::TopHalf => "topHalf",
            Action::BottomHalf => "bottomHalf",
            Action::CenterHalf => "centerHalf",
            Action::TopLeft => "topLeft",
            Action::TopRight => "topRight",
            Action::BottomLeft => "bottomLeft",
            Action::BottomRight => "bottomRight",
            Action::FirstThird => "firstThird",
            Action::CenterThird => "centerThird",
            Action::LastThird => "lastThird",
            Action::FirstTwoThirds => "firstTwoThirds",
            Action::CenterTwoThirds => "centerTwoThirds",
            Action::LastTwoThirds => "lastTwoThirds",
            Action::FirstFourth => "firstFourth",
            Action::SecondFourth => "secondFourth",
            Action::ThirdFourth => "thirdFourth",
            Action::LastFourth => "lastFourth",
            Action::FirstThreeFourths => "firstThreeFourths",
            Action::LastThreeFourths => "lastThreeFourths",
            Action::Maximize => "maximize",
            Action::AlmostMaximize => "almostMaximize",
            Action::MaximizeHeight => "maximizeHeight",
            Action::Larger => "larger",
            Action::Smaller => "smaller",
            Action::Center => "center",
            Action::Restore => "restore",
            Action::NextDisplay => "nextDisplay",
            Action::PreviousDisplay => "previousDisplay",
            Action::NudgeLeft => "nudgeLeft",
            Action::NudgeRight => "nudgeRight",
            Action::NudgeUp => "nudgeUp",
            Action::NudgeDown => "nudgeDown",
        }
    }

    /// The id of the group a settings list shows the action in.
    pub fn group(self) -> &'static str {
        match self {
            Action::LeftHalf
            | Action::RightHalf
            | Action::TopHalf
            | Action::BottomHalf
            | Action::CenterHalf
            | Action::TopLeft
            | Action::TopRight
            | Action::BottomLeft
            | Action::BottomRight => "halvesAndQuarters",
            Action::FirstThird
            | Action::CenterThird
            | Action::LastThird
            | Action::FirstTwoThirds
            | Action::CenterTwoThirds
            | Action::LastTwoThirds => "thirds",
            Action::FirstFourth
            | Action::SecondFourth
            | Action::ThirdFourth
            | Action::LastFourth
            | Action::FirstThreeFourths
            | Action::LastThreeFourths => "fourths",
            Action::Maximize | Action::AlmostMaximize | Action::MaximizeHeight => "maximize",
            Action::Larger | Action::Smaller | Action::Center | Action::Restore => {
                "sizeAndPosition"
            }
            Action::NextDisplay | Action::PreviousDisplay => "displays",
            Action::NudgeLeft | Action::NudgeRight | Action::NudgeUp | Action::NudgeDown => "nudge",
        }
    }

    pub fn from_id(id: &str) -> Option<Action> {
        ALL.iter().copied().find(|action| action.id() == id)
    }
}

pub fn frame(action: Action, work: Rect, current: Rect, scale: f32) -> Option<Rect> {
    let s = f64::from(scale);
    let (vx, vy) = (f64::from(work.x), f64::from(work.y));
    let (w, h) = (f64::from(work.w), f64::from(work.h));
    let c = current;
    let target = match action {
        Action::LeftHalf => whole(vx, vy, w / 2.0, h),
        Action::RightHalf => whole(vx + w / 2.0, vy, w / 2.0, h),
        Action::TopHalf => whole(vx, vy, w, h / 2.0),
        Action::BottomHalf => whole(vx, vy + h / 2.0, w, h / 2.0),
        Action::CenterHalf => whole(vx + w / 4.0, vy, w / 2.0, h),
        Action::TopLeft => whole(vx, vy, w / 2.0, h / 2.0),
        Action::TopRight => whole(vx + w / 2.0, vy, w / 2.0, h / 2.0),
        Action::BottomLeft => whole(vx, vy + h / 2.0, w / 2.0, h / 2.0),
        Action::BottomRight => whole(vx + w / 2.0, vy + h / 2.0, w / 2.0, h / 2.0),
        Action::FirstThird => whole(vx, vy, w / 3.0, h),
        Action::CenterThird => whole(vx + w / 3.0, vy, w / 3.0, h),
        Action::LastThird => whole(vx + 2.0 * w / 3.0, vy, w / 3.0, h),
        Action::FirstTwoThirds => whole(vx, vy, 2.0 * w / 3.0, h),
        Action::CenterTwoThirds => whole(vx + w / 6.0, vy, 2.0 * w / 3.0, h),
        Action::LastTwoThirds => whole(vx + w / 3.0, vy, 2.0 * w / 3.0, h),
        Action::FirstFourth => whole(vx, vy, w / 4.0, h),
        Action::SecondFourth => whole(vx + w / 4.0, vy, w / 4.0, h),
        Action::ThirdFourth => whole(vx + w / 2.0, vy, w / 4.0, h),
        Action::LastFourth => whole(vx + 3.0 * w / 4.0, vy, w / 4.0, h),
        Action::FirstThreeFourths => whole(vx, vy, 3.0 * w / 4.0, h),
        Action::LastThreeFourths => whole(vx + w / 4.0, vy, 3.0 * w / 4.0, h),
        Action::Maximize => work,
        Action::AlmostMaximize => {
            let (pw, ph) = (w * ALMOST_SHARE, h * ALMOST_SHARE);
            whole(vx + w / 2.0 - pw / 2.0, vy + h / 2.0 - ph / 2.0, pw, ph)
        }
        Action::MaximizeHeight => clamp(whole(f64::from(c.x), vy, f64::from(c.w), h), work),
        Action::Center => {
            let cw = f64::from(c.w).min(w);
            let ch = f64::from(c.h).min(h);
            whole(vx + w / 2.0 - cw / 2.0, vy + h / 2.0 - ch / 2.0, cw, ch)
        }
        Action::Larger => grown(c, RESIZE_STEP * s, work, s),
        Action::Smaller => grown(c, -RESIZE_STEP * s, work, s),
        Action::NudgeLeft => nudged(c, -w * NUDGE_SHARE, 0.0, work),
        Action::NudgeRight => nudged(c, w * NUDGE_SHARE, 0.0, work),
        Action::NudgeUp => nudged(c, 0.0, -h * NUDGE_SHARE, work),
        Action::NudgeDown => nudged(c, 0.0, h * NUDGE_SHARE, work),
        Action::Restore | Action::NextDisplay | Action::PreviousDisplay => return None,
    };
    Some(target)
}

pub fn on_display(current: Rect, from: Rect, to: Rect) -> Rect {
    if from.w <= 0 || from.h <= 0 {
        return clamp(current, to);
    }
    let sx = f64::from(to.w) / f64::from(from.w);
    let sy = f64::from(to.h) / f64::from(from.h);
    let w = (f64::from(current.w) * sx).min(f64::from(to.w));
    let h = (f64::from(current.h) * sy).min(f64::from(to.h));
    let x = f64::from(to.x) + f64::from(current.x - from.x) * sx;
    let y = f64::from(to.y) + f64::from(current.y - from.y) * sy;
    clamp(whole(x, y, w, h), to)
}

fn whole(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect {
        x: x.round() as i32,
        y: y.round() as i32,
        w: w.round() as i32,
        h: h.round() as i32,
    }
}

fn grown(c: Rect, delta: f64, v: Rect, s: f64) -> Rect {
    let (w, h) = (f64::from(v.w), f64::from(v.h));
    let min_w = (MIN_GROW_W * s).min(w);
    let min_h = (MIN_GROW_H * s).min(h);
    let width = (f64::from(c.w) + 2.0 * delta).max(min_w).min(w);
    let height = (f64::from(c.h) + 2.0 * delta).max(min_h).min(h);
    let x = f64::from(c.x) + f64::from(c.w) / 2.0 - width / 2.0;
    let y = f64::from(c.y) + f64::from(c.h) / 2.0 - height / 2.0;
    clamp(whole(x, y, width, height), v)
}

fn nudged(c: Rect, dx: f64, dy: f64, v: Rect) -> Rect {
    clamp(
        whole(
            f64::from(c.x) + dx,
            f64::from(c.y) + dy,
            f64::from(c.w),
            f64::from(c.h),
        ),
        v,
    )
}

fn clamp(r: Rect, v: Rect) -> Rect {
    let w = r.w.min(v.w);
    let h = r.h.min(v.h);
    let x = r.x.max(v.x).min(v.x + v.w - w);
    let y = r.y.max(v.y).min(v.y + v.h - h);
    Rect { x, y, w, h }
}

/// `saved` where it still shows on some monitor, else moved onto `here`: the monitor it was on may
/// be gone.
fn onto_a_monitor(saved: Rect, here: HMONITOR) -> Rect {
    let area = RECT {
        left: saved.x,
        top: saved.y,
        right: saved.x + saved.w,
        bottom: saved.y + saved.h,
    };
    // SAFETY: a plain query about a rectangle this function owns.
    if !unsafe { MonitorFromRect(&area, MONITOR_DEFAULTTONULL) }.is_invalid() {
        return saved;
    }
    screen_of(here).map_or(saved, |(_, work)| clamp(saved, work))
}

fn near(a: Rect, b: Rect) -> bool {
    (a.x - b.x).abs() < 3 && (a.y - b.y).abs() < 3 && (a.w - b.w).abs() < 3 && (a.h - b.h).abs() < 3
}

#[derive(Clone, Copy)]
struct Borders {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

pub fn apply(action: Action) {
    // SAFETY: a plain query with no arguments; the handle is checked before any use.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() || !movable(hwnd) {
        return;
    }
    // SAFETY: IsZoomed only reads the window's show state on the checked handle.
    if unsafe { IsZoomed(hwnd) }.as_bool() {
        // SAFETY: restores the checked handle's show state; the result is not needed.
        let _was_visible = unsafe { ShowWindow(hwnd, SW_RESTORE) };
    }
    let Some((current, borders)) = bounds_of(hwnd) else {
        return;
    };
    // SAFETY: a plain query for the monitor nearest the window; never null with this flag.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let key = hwnd.0 as isize;
    let (target, memorize) = match action {
        Action::Restore => {
            let Some(saved) = recall(key) else {
                return;
            };
            forget(key);
            (onto_a_monitor(saved, monitor), false)
        }
        Action::NextDisplay | Action::PreviousDisplay => {
            let Some(target) = display_target(monitor, action, current) else {
                return;
            };
            (target, true)
        }
        _ => {
            let Some((_, work)) = screen_of(monitor) else {
                return;
            };
            let Some(target) = frame(action, work, current, scale_of(monitor)) else {
                return;
            };
            (target, true)
        }
    };
    if memorize && !near(current, target) {
        remember(key, current);
    }
    let _ = place(hwnd, target, borders);
}

fn movable(hwnd: HWND) -> bool {
    // SAFETY: read-only window queries on a handle from GetForegroundWindow.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid != GetCurrentProcessId()
    }
}

fn bounds_of(hwnd: HWND) -> Option<(Rect, Borders)> {
    let mut outer = RECT::default();
    // SAFETY: `outer` outlives the call.
    unsafe { GetWindowRect(hwnd, &mut outer) }.ok()?;
    let mut visible = RECT::default();
    // SAFETY: `visible` outlives the call and has the size the attribute needs.
    let framed = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut visible as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    if !framed {
        visible = outer;
    }
    let borders = Borders {
        left: visible.left - outer.left,
        top: visible.top - outer.top,
        right: outer.right - visible.right,
        bottom: outer.bottom - visible.bottom,
    };
    Some((Rect::from_rect(visible), borders))
}

fn place(hwnd: HWND, target: Rect, b: Borders) -> bool {
    // SAFETY: moves and sizes the checked window only; no z-order change, no activation.
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            target.x - b.left,
            target.y - b.top,
            target.w + b.left + b.right,
            target.h + b.top + b.bottom,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    }
    .is_ok()
}

fn screen_of(monitor: HMONITOR) -> Option<(Rect, Rect)> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` has its size set, as the call requires.
    let ok = unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool();
    ok.then(|| {
        (
            Rect::from_rect(info.rcMonitor),
            Rect::from_rect(info.rcWork),
        )
    })
}

fn scale_of(monitor: HMONITOR) -> f32 {
    let (mut x, mut y) = (0u32, 0u32);
    // SAFETY: both out pointers are valid for the call.
    match unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) } {
        Ok(()) if x > 0 => x as f32 / 96.0,
        _ => 1.0,
    }
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    data: LPARAM,
) -> BOOL {
    // SAFETY: EnumDisplayMonitors calls this synchronously; `data` is the caller's Vec.
    unsafe {
        (*(data.0 as *mut Vec<HMONITOR>)).push(monitor);
    }
    true.into()
}

fn display_target(here: HMONITOR, action: Action, current: Rect) -> Option<Rect> {
    let mut found: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback runs only during this call, and `found` outlives it.
    let _enumerated = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect_monitor),
            LPARAM(&mut found as *mut Vec<HMONITOR> as isize),
        )
    };
    let mut screens: Vec<(HMONITOR, Rect, Rect)> = found
        .into_iter()
        .filter_map(|m| screen_of(m).map(|(full, work)| (m, full, work)))
        .collect();
    screens.sort_by_key(|(_, full, _)| (full.x, full.y));
    if screens.len() < 2 {
        return None;
    }
    let index = screens.iter().position(|(m, _, _)| m.0 == here.0)?;
    let count = screens.len();
    let step = if action == Action::NextDisplay {
        1
    } else {
        count - 1
    };
    let from = screens[index].2;
    let to = screens[(index + step) % count].2;
    Some(on_display(current, from, to))
}

fn remember(key: isize, frame: Rect) {
    let mut memory = MEMORY.lock().unwrap_or_else(PoisonError::into_inner);
    if memory.len() >= MEMORY_LIMIT && !memory.contains_key(&key) {
        // One entry goes, not all; the map keeps no order, so the one dropped is arbitrary.
        if let Some(old) = memory.keys().next().copied() {
            memory.remove(&old);
        }
    }
    memory.insert(key, frame);
}

fn recall(key: isize) -> Option<Rect> {
    MEMORY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
        .copied()
}

fn forget(key: isize) {
    MEMORY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&key);
}
