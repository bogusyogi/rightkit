//! The interactive screenshot surface: a per-monitor picker for a region or a window, the
//! toolbar, and the thumbnail shown after a capture. It runs on its own thread with a message
//! loop. The host supplies every colour, metric and word as a [`Theme`] and answers through
//! [`Host`].

use super::{snapshot, still};
use crate::region::{scale_into, RectI};
use ::windows::core::{Error, PCWSTR};
use ::windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use ::windows::Win32::Graphics::Dwm::DwmFlush;
use ::windows::Win32::Graphics::Gdi::ValidateRect;
use ::windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use ::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use ::windows::Win32::System::SystemInformation::GetLocalTime;
use ::windows::Win32::System::Threading::GetCurrentThreadId;
use ::windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use ::windows::Win32::UI::WindowsAndMessaging::*;
use rightkit_win_ui::canvas::{Canvas, Mask};
use rightkit_win_ui::raii::{hwnd_from_key, hwnd_key, ClassGuard, OwnedWindow};
use rightkit_win_ui::screen;
use rightkit_win_ui::surface::{present, Surface, TextPainter};
use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, OnceLock};
use std::thread::{self, JoinHandle};

/// An `0xRRGGBB` colour with its opacity.
#[derive(Clone, Copy, Debug)]
pub struct Paint {
    pub rgb: u32,
    pub alpha: f32,
}

/// Window class names and titles. The class names are registered by the picker thread.
#[derive(Clone, Copy)]
pub struct Windows {
    pub overlay_class: PCWSTR,
    pub toolbar_class: PCWSTR,
    pub thumb_class: PCWSTR,
    pub plain_class: PCWSTR,
    pub overlay_title: &'static str,
    pub size_title: &'static str,
    pub toolbar_title: &'static str,
    pub thumb_title: &'static str,
    pub owner_title: &'static str,
    pub thread_name: &'static str,
}

// SAFETY: the class names point at constant strings that are only ever read.
unsafe impl Sync for Windows {}

/// The premultiplied `0xAARRGGBB` washes of the picker.
#[derive(Clone, Copy, Debug)]
pub struct Picker {
    /// Laid over every monitor while something is selected.
    pub dim: u32,
    /// The one-pixel frame round the selection.
    pub edge: u32,
}

/// The size label beside the pointer. Lengths are logical pixels.
#[derive(Clone, Copy, Debug)]
pub struct SizeLabel {
    pub font: f32,
    pub pad: (f32, f32),
    pub radius: f32,
    pub background: Paint,
    pub text: u32,
    /// Distance right of and below the pointer.
    pub offset: (f32, f32),
    /// Distance kept from the pointer when the label flips to stay on screen.
    pub flip_gap: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct ToolbarTheme {
    pub entire: &'static str,
    pub window: &'static str,
    pub region: &'static str,
    pub save_to: &'static str,
    pub desktop: &'static str,
    pub clipboard: &'static str,
    pub cancel: &'static str,
    pub font: f32,
    pub pad: f32,
    pub gap: f32,
    pub inner: f32,
    pub group: f32,
    pub caption_pad: f32,
    pub height: f32,
    /// Distance above the bottom of the work area.
    pub lift: f32,
    pub radius: f32,
    pub button_radius: f32,
    pub button_inset: f32,
    pub background: Paint,
    pub button: u32,
    pub button_hover: u32,
    pub button_selected: u32,
    pub text: u32,
    pub caption_text: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct ThumbTheme {
    pub saved_and_copied: &'static str,
    pub saved: &'static str,
    pub shown_ms: u32,
    pub max: (f32, f32),
    pub pad: f32,
    pub caption_height: f32,
    pub radius: f32,
    pub font: f32,
    pub margin: f32,
    pub background: Paint,
    pub text: u32,
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub windows: Windows,
    pub picker: Picker,
    pub label: SizeLabel,
    pub toolbar: ToolbarTheme,
    pub thumb: ThumbTheme,
}

/// The local wall-clock time a saved file is named after.
#[derive(Clone, Copy, Debug)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

/// The host's settings, wording and follow-up. Every method is called on the picker thread.
pub trait Host: Send + Sync + 'static {
    /// The file name, without extension, for a screenshot taken at `at`.
    fn file_stem(&self, at: LocalTime) -> String;
    /// Seconds to wait between choosing and capturing.
    fn timer_seconds(&self) -> u32;
    /// Whether the pointer is drawn into the capture.
    fn include_pointer(&self) -> bool;
    /// Whether this capture is also handed to [`Host::snip`].
    fn wants_snip(&self) -> bool;
    /// Where the file for a capture that was not saved is written.
    fn snip_dir(&self) -> Option<PathBuf>;
    /// The capture as a file for the host's own use; `None` when no file could be written.
    fn snip(&self, file: Option<PathBuf>);
    fn info(&self, event: &str, fields: &[(&str, &str)]);
    fn win32_error(&self, op: &str, error: &Error, context: &str);
}

static CONFIG: OnceLock<(&'static Theme, &'static dyn Host)> = OnceLock::new();

fn theme() -> Option<&'static Theme> {
    CONFIG.get().map(|c| c.0)
}

fn host() -> Option<&'static dyn Host> {
    CONFIG.get().map(|c| c.1)
}

fn info(event: &str, fields: &[(&str, &str)]) {
    if let Some(host) = host() {
        host.info(event, fields);
    }
}

fn win32_error(op: &str, error: &Error, context: &str) {
    if let Some(host) = host() {
        host.win32_error(op, error, context);
    }
}

const WM_REQUEST: u32 = WM_APP + 1;
const WM_KEY_ESCAPE: u32 = WM_APP + 2;
const WM_KEY_SPACE: u32 = WM_APP + 3;
const WM_FINISH: u32 = WM_APP + 4;
const THUMB_TIMER: usize = 1;
const MIN_SELECTION: i32 = 4;

/// Nearly clear: the lowest alpha that still takes the pointer.
const IDLE: u32 = 0x0100_0000;
const HOLE: u32 = 0x0100_0000;

#[derive(Clone, Copy, Debug)]
pub enum Request {
    Region,
    Toolbar,
    Screen,
    Window,
}

static THREAD_ID: AtomicU32 = AtomicU32::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static SAVE_TO_DESKTOP: AtomicBool = AtomicBool::new(false);

pub fn set_save_to_desktop(value: bool) {
    SAVE_TO_DESKTOP.store(value, Ordering::Relaxed);
}

pub fn save_to_desktop() -> bool {
    SAVE_TO_DESKTOP.load(Ordering::Relaxed)
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

fn best_effort<T>(op: &str, result: ::windows::core::Result<T>) {
    if let Err(error) = result {
        win32_error(op, &error, "");
    }
}

fn quiet<T>(result: ::windows::core::Result<T>) {
    drop(result);
}

fn post(message: u32, wparam: usize) {
    let id = THREAD_ID.load(Ordering::Relaxed);
    if id != 0 {
        // SAFETY: PostThreadMessageW takes plain values and no pointers; an id that names no live
        // thread only makes it fail.
        quiet(unsafe { PostThreadMessageW(id, message, WPARAM(wparam), LPARAM(0)) });
    }
}

pub fn request(request: Request) {
    if active() {
        return;
    }
    post(
        WM_REQUEST,
        match request {
            Request::Region => 0,
            Request::Toolbar => 1,
            Request::Screen => 2,
            Request::Window => 3,
        },
    );
}

/// For a keyboard hook: while a capture is active, Escape and Space act on it and must not
/// reach the program underneath. True when `vk` was one of them.
pub fn capture_key(vk: u32, repeat: bool) -> bool {
    const ESCAPE: u32 = 0x1B;
    const SPACE: u32 = 0x20;
    if (vk != ESCAPE && vk != SPACE) || !active() {
        return false;
    }
    if !repeat {
        if vk == ESCAPE {
            key_escape();
        } else {
            key_space();
        }
    }
    true
}

pub fn key_escape() {
    post(WM_KEY_ESCAPE, 0);
}

pub fn key_space() {
    post(WM_KEY_SPACE, 0);
}

fn cursor() -> (i32, i32) {
    let mut point = POINT::default();
    // SAFETY: `point` is a live, writable POINT.
    if unsafe { GetCursorPos(&mut point) }.is_err() {
        return (0, 0);
    }
    (point.x, point.y)
}

fn virtual_screen() -> RectI {
    RectI::from_rect(screen::virtual_rect())
}

struct MonitorGeo {
    monitor: RectI,
    work: RectI,
    scale: f32,
}

fn monitor_geo(point: (i32, i32)) -> MonitorGeo {
    let fallback = virtual_screen();
    let area = |a: rightkit_overlay::WorkArea| RectI {
        l: a.left as i32,
        t: a.top as i32,
        r: a.right as i32,
        b: a.bottom as i32,
    };
    match rightkit_overlay::windows::monitor_at(point.0, point.1) {
        Some(monitor) => MonitorGeo {
            monitor: area(monitor.bounds),
            work: area(monitor.work),
            scale: monitor.scale() as f32,
        },
        None => MonitorGeo {
            monitor: fallback,
            work: fallback,
            scale: 1.0,
        },
    }
}

#[derive(Clone, Copy)]
enum Finish {
    Cancel,
    Capture(RectI),
    CaptureWindow(RectI, isize),
    Pick { window_mode: bool },
}

struct Session {
    prev_fg: isize,
    toolbar: Option<Toolbar>,
    pick: Option<Pick>,
}

struct Thumb {
    _window: OwnedWindow,
    path: Option<PathBuf>,
}

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
    static PAINTER: RefCell<Option<TextPainter>> = const { RefCell::new(None) };
    static THUMB: RefCell<Option<Thumb>> = const { RefCell::new(None) };
    static PENDING: Cell<Option<Finish>> = const { Cell::new(None) };
    static OWNER: Cell<isize> = const { Cell::new(0) };
}

fn with_session<R>(f: impl FnOnce(&mut Session) -> R) -> Option<R> {
    SESSION.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

fn take_session() -> Option<Session> {
    SESSION.with(|cell| {
        cell.try_borrow_mut()
            .ok()
            .and_then(|mut guard| guard.take())
    })
}

fn take_thumb() -> Option<Thumb> {
    THUMB.with(|cell| {
        cell.try_borrow_mut()
            .ok()
            .and_then(|mut guard| guard.take())
    })
}

fn text(label: &str, px: i32, bold: bool) -> Option<Mask> {
    PAINTER.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard
            .as_mut()
            .and_then(|painter| painter.render(label, px, bold))
    })
}

fn queue(finish: Finish) {
    PENDING.set(Some(finish));
    post(WM_FINISH, 0);
}

fn fill_rect(pixels: &mut [u32], width: usize, height: usize, rect: RectI, value: u32) {
    let clamp_x = |v: i32| v.clamp(0, width as i32) as usize;
    let clamp_y = |v: i32| v.clamp(0, height as i32) as usize;
    let (x0, x1) = (clamp_x(rect.l), clamp_x(rect.r));
    if x0 >= x1 {
        return;
    }
    for y in clamp_y(rect.t)..clamp_y(rect.b) {
        pixels[y * width + x0..y * width + x1].fill(value);
    }
}

struct Overlay {
    window: OwnedWindow,
    surface: Surface,
    rect: RectI,
    dimmed: bool,
    hole: Option<RectI>,
}

impl Overlay {
    fn new(rect: RectI, instance: HINSTANCE) -> Option<Self> {
        let theme = theme()?;
        let window = match OwnedWindow::overlay(
            theme.windows.overlay_class,
            theme.windows.overlay_title,
            (rect.l, rect.t, rect.w(), rect.h()),
            rightkit_overlay::OverlayStyle::PASSIVE,
            instance,
        ) {
            Ok(window) => window,
            Err(error) => {
                win32_error("CreateWindowExW", &error, "shot_overlay");
                return None;
            }
        };
        let surface = Surface::new(rect.w() as usize, rect.h() as usize)?;
        let mut overlay = Self {
            window,
            surface,
            rect,
            dimmed: true,
            hole: None,
        };
        overlay.paint(None, false);
        rightkit_overlay::windows::show_noactivate(overlay.window.hwnd().0 as isize);
        Some(overlay)
    }

    fn paint(&mut self, hole: Option<RectI>, dim: bool) {
        let local = hole.map(|r| r.shifted(-self.rect.l, -self.rect.t));
        let (width, height) = (self.surface.width, self.surface.height);
        let everything = dim != self.dimmed;
        if !everything && local == self.hole {
            return;
        }
        let bounds = RectI {
            l: 0,
            t: 0,
            r: width as i32,
            b: height as i32,
        };
        let touches =
            |r: Option<RectI>| r.is_some_and(|r| r.inflate(2).intersect(bounds).is_some());
        if !everything && !touches(local) && !touches(self.hole) {
            self.hole = local;
            return;
        }
        let Some(picker) = theme().map(|t| t.picker) else {
            return;
        };
        let base = if dim { picker.dim } else { IDLE };
        let previous = self.hole;
        let pixels = self.surface.pixels_mut();
        if everything {
            pixels.fill(base);
        } else if let Some(old) = previous {
            fill_rect(pixels, width, height, old.inflate(2), base);
        }
        if let Some(rect) = local {
            fill_rect(pixels, width, height, rect.inflate(1), picker.edge);
            fill_rect(pixels, width, height, rect, HOLE);
        }
        self.dimmed = dim;
        self.hole = local;
        if let Err(error) = self.surface.present(self.window.hwnd(), None, 255) {
            win32_error("UpdateLayeredWindow", &error, "shot_overlay");
        }
    }
}

struct Pick {
    overlays: Vec<Overlay>,
    label: OwnedWindow,
    label_shown: bool,
    scale: f32,
    window_mode: bool,
    drag: Option<(i32, i32)>,
    cursor: (i32, i32),
    hover: Option<RectI>,
    hover_window: isize,
}

fn window_at(point: (i32, i32)) -> Option<(RectI, isize)> {
    screen::window_at(point).map(|(rect, window)| (RectI::from_rect(rect), window))
}

impl Pick {
    fn new(window_mode: bool, instance: HINSTANCE) -> Option<Self> {
        let theme = theme()?;
        let monitors: Vec<RectI> = screen::monitor_rects()
            .into_iter()
            .map(RectI::from_rect)
            .collect();
        if monitors.is_empty() {
            info("screenshot_no_monitors", &[]);
            return None;
        }
        let overlays: Vec<Overlay> = monitors
            .iter()
            .filter_map(|rect| Overlay::new(*rect, instance))
            .collect();
        if overlays.is_empty() {
            return None;
        }
        let label = match OwnedWindow::overlay(
            theme.windows.plain_class,
            theme.windows.size_title,
            (0, 0, 1, 1),
            rightkit_overlay::OverlayStyle::CLICK_THROUGH,
            instance,
        ) {
            Ok(window) => window,
            Err(error) => {
                win32_error("CreateWindowExW", &error, "shot_label");
                return None;
            }
        };
        let here = cursor();
        let mut pick = Self {
            overlays,
            label,
            label_shown: false,
            scale: monitor_geo(here).scale,
            window_mode,
            drag: None,
            cursor: here,
            hover: None,
            hover_window: 0,
        };
        if window_mode {
            pick.hover_at(here);
        }
        pick.refresh();
        Some(pick)
    }

    fn hover_at(&mut self, point: (i32, i32)) {
        let found = window_at(point);
        self.hover = found.map(|(rect, _)| rect);
        self.hover_window = found.map_or(0, |(_, window)| window);
    }

    fn selection(&self) -> Option<RectI> {
        if self.window_mode {
            self.hover
        } else {
            self.drag.map(|start| RectI::between(start, self.cursor))
        }
    }

    fn refresh(&mut self) {
        let hole = self.selection();
        let dim = hole.is_some();
        for overlay in &mut self.overlays {
            overlay.paint(hole, dim);
        }
        match hole {
            Some(rect) => self.show_label(rect),
            None => {
                if self.label_shown {
                    rightkit_overlay::windows::hide(self.label.hwnd().0 as isize);
                    self.label_shown = false;
                }
            }
        }
    }

    fn show_label(&mut self, rect: RectI) {
        let Some(label) = theme().map(|t| t.label) else {
            return;
        };
        let s = self.scale;
        let caption = format!("{} \u{00D7} {}", rect.w(), rect.h());
        let Some(mask) = text(&caption, (label.font * s).round() as i32, false) else {
            return;
        };
        let (pad_x, pad_y) = ((label.pad.0 * s) as i32, (label.pad.1 * s) as i32);
        let (width, height) = (
            mask.width as i32 + 2 * pad_x,
            mask.height as i32 + 2 * pad_y,
        );
        let mut canvas = Canvas::new(width as usize, height as usize);
        canvas.fill_round_rect(
            0.0,
            0.0,
            width as f32,
            height as f32,
            [label.radius * s; 4],
            label.background.rgb,
            label.background.alpha,
        );
        canvas.draw_mask(&mask, pad_x, pad_y, label.text, 1.0);
        let screen = monitor_geo(self.cursor).monitor;
        let mut x = self.cursor.0 + (label.offset.0 * s) as i32;
        let mut y = self.cursor.1 + (label.offset.1 * s) as i32;
        if x + width > screen.r {
            x = self.cursor.0 - width - (label.flip_gap * s) as i32;
        }
        if y + height > screen.b {
            y = self.cursor.1 - height - (label.flip_gap * s) as i32;
        }
        if let Err(error) = present(self.label.hwnd(), &canvas, Some((x, y))) {
            win32_error("UpdateLayeredWindow", &error, "shot_label");
            return;
        }
        if !self.label_shown {
            rightkit_overlay::windows::show_noactivate(self.label.hwnd().0 as isize);
            self.label_shown = true;
        }
    }
}

fn pick_down() {
    with_session(|session| {
        if let Some(pick) = session.pick.as_mut().filter(|pick| !pick.window_mode) {
            pick.cursor = cursor();
            pick.drag = Some(pick.cursor);
            pick.refresh();
        }
    });
}

fn pick_move() {
    with_session(|session| {
        let Some(pick) = session.pick.as_mut() else {
            return;
        };
        let here = cursor();
        if here == pick.cursor {
            return;
        }
        pick.cursor = here;
        if pick.window_mode {
            pick.hover_at(here);
            pick.refresh();
        } else if pick.drag.is_some() {
            pick.refresh();
        }
    });
}

fn pick_up() {
    let outcome = with_session(|session| {
        let pick = session.pick.as_mut()?;
        let here = cursor();
        pick.cursor = here;
        if pick.window_mode {
            pick.hover_at(here);
            let window = pick.hover_window;
            return pick.hover.map(|rect| Finish::CaptureWindow(rect, window));
        }
        let start = pick.drag.take()?;
        let rect = RectI::between(start, here);
        if rect.w() >= MIN_SELECTION && rect.h() >= MIN_SELECTION {
            Some(Finish::Capture(rect))
        } else {
            pick.refresh();
            None
        }
    })
    .flatten();
    // SAFETY: lets go of any capture this thread holds; no pointers.
    quiet(unsafe { ReleaseCapture() });
    if let Some(finish) = outcome {
        queue(finish);
    }
}

fn pick_capture_lost() {
    with_session(|session| {
        if let Some(pick) = session.pick.as_mut() {
            if pick.drag.take().is_some() {
                pick.refresh();
            }
        }
    });
}

fn toggle_mode() {
    // SAFETY: lets go of any capture this thread holds; no pointers.
    quiet(unsafe { ReleaseCapture() });
    with_session(|session| {
        if let Some(pick) = session.pick.as_mut() {
            pick.window_mode = !pick.window_mode;
            pick.drag = None;
            pick.cursor = cursor();
            if pick.window_mode {
                pick.hover_at(pick.cursor);
            } else {
                pick.hover = None;
                pick.hover_window = 0;
            }
            pick.refresh();
        }
    });
}

fn set_pick_cursor() {
    let window_mode = with_session(|session| session.pick.as_ref().map(|p| p.window_mode))
        .flatten()
        .unwrap_or(false);
    let id = if window_mode { IDC_HAND } else { IDC_CROSS };
    // SAFETY: loads a shared system cursor; no pointer of ours is involved.
    if let Ok(cursor) = unsafe { LoadCursorW(None, id) } {
        // SAFETY: sets the cursor to the shared handle just loaded.
        let _ = unsafe { SetCursor(Some(cursor)) };
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Entire,
    Window,
    Region,
    ToDesktop,
    ToClipboard,
    Cancel,
    Caption,
}

struct Button {
    action: Action,
    mask: Mask,
    x: i32,
    w: i32,
}

struct Toolbar {
    window: OwnedWindow,
    buttons: Vec<Button>,
    hover: Option<usize>,
    width: i32,
    height: i32,
    scale: f32,
    monitor: RectI,
}

impl Toolbar {
    fn new(instance: HINSTANCE) -> Option<Self> {
        let theme = theme()?;
        let bar = theme.toolbar;
        let here = cursor();
        let geo = monitor_geo(here);
        let s = geo.scale;
        let px = (bar.font * s).round() as i32;
        let pad = (bar.pad * s) as i32;
        let gap = (bar.gap * s) as i32;
        let inner = (bar.inner * s) as i32;
        let group = (bar.group * s) as i32;
        let labels = [
            (bar.entire, Action::Entire),
            (bar.window, Action::Window),
            (bar.region, Action::Region),
            (bar.save_to, Action::Caption),
            (bar.desktop, Action::ToDesktop),
            (bar.clipboard, Action::ToClipboard),
            (bar.cancel, Action::Cancel),
        ];
        let mut buttons = Vec::with_capacity(labels.len());
        let mut x = pad;
        for (label, action) in labels {
            let mask = text(label, px, false)?;
            if matches!(action, Action::Caption | Action::Cancel) {
                x += group - gap;
            }
            let w = if action == Action::Caption {
                mask.width as i32 + (bar.caption_pad * s) as i32
            } else {
                mask.width as i32 + 2 * inner
            };
            buttons.push(Button { action, mask, x, w });
            x += w + gap;
        }
        let width = x - gap + pad;
        let height = (bar.height * s) as i32;
        let left = geo.work.l + (geo.work.w() - width) / 2;
        let top = geo.work.b - height - (bar.lift * s) as i32;
        let window = match OwnedWindow::overlay(
            theme.windows.toolbar_class,
            theme.windows.toolbar_title,
            (left, top, width, height),
            rightkit_overlay::OverlayStyle::PASSIVE,
            instance,
        ) {
            Ok(window) => window,
            Err(error) => {
                win32_error("CreateWindowExW", &error, "shot_toolbar");
                return None;
            }
        };
        let toolbar = Self {
            window,
            buttons,
            hover: None,
            width,
            height,
            scale: s,
            monitor: geo.monitor,
        };
        toolbar.redraw();
        rightkit_overlay::windows::show_noactivate(toolbar.window.hwnd().0 as isize);
        Some(toolbar)
    }

    fn button_band(&self) -> (f32, f32) {
        let top = theme().map_or(0.0, |t| t.toolbar.button_inset) * self.scale;
        (top, self.height as f32 - 2.0 * top)
    }

    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        let (top, height) = self.button_band();
        if !(top..=top + height).contains(&(y as f32)) {
            return None;
        }
        self.buttons
            .iter()
            .position(|b| b.action != Action::Caption && (b.x..b.x + b.w).contains(&x))
    }

    fn redraw(&self) {
        let Some(bar) = theme().map(|t| t.toolbar) else {
            return;
        };
        let s = self.scale;
        let mut canvas = Canvas::new(self.width as usize, self.height as usize);
        canvas.fill_round_rect(
            0.0,
            0.0,
            self.width as f32,
            self.height as f32,
            [bar.radius * s; 4],
            bar.background.rgb,
            bar.background.alpha,
        );
        let (top, height) = self.button_band();
        let to_desktop = save_to_desktop();
        for (index, button) in self.buttons.iter().enumerate() {
            let caption = button.action == Action::Caption;
            if !caption {
                let selected = match button.action {
                    Action::ToDesktop => to_desktop,
                    Action::ToClipboard => !to_desktop,
                    _ => false,
                };
                let fill = if selected {
                    bar.button_selected
                } else if self.hover == Some(index) {
                    bar.button_hover
                } else {
                    bar.button
                };
                canvas.fill_round_rect(
                    button.x as f32,
                    top,
                    button.w as f32,
                    height,
                    [bar.button_radius * s; 4],
                    fill,
                    1.0,
                );
            }
            let color = if caption { bar.caption_text } else { bar.text };
            let text_x = button.x + (button.w - button.mask.width as i32) / 2;
            let text_y = (self.height - button.mask.height as i32) / 2;
            canvas.draw_mask(&button.mask, text_x, text_y, color, 1.0);
        }
        if let Err(error) = present(self.window.hwnd(), &canvas, None) {
            win32_error("UpdateLayeredWindow", &error, "shot_toolbar");
        }
    }
}

fn toolbar_hover(x: i32, y: i32) {
    with_session(|session| {
        if let Some(toolbar) = session.toolbar.as_mut() {
            let hit = toolbar.hit(x, y);
            if hit != toolbar.hover {
                toolbar.hover = hit;
                toolbar.redraw();
            }
        }
    });
}

fn toolbar_click(x: i32, y: i32) {
    let picked = with_session(|session| {
        let toolbar = session.toolbar.as_ref()?;
        let index = toolbar.hit(x, y)?;
        Some((toolbar.buttons[index].action, toolbar.monitor))
    })
    .flatten();
    let Some((action, monitor)) = picked else {
        return;
    };
    match action {
        Action::Entire => queue(Finish::Capture(monitor)),
        Action::Window => queue(Finish::Pick { window_mode: true }),
        Action::Region => queue(Finish::Pick { window_mode: false }),
        Action::Cancel => queue(Finish::Cancel),
        Action::ToDesktop | Action::ToClipboard => {
            set_save_to_desktop(action == Action::ToDesktop);
            with_session(|session| {
                if let Some(toolbar) = session.toolbar.as_ref() {
                    toolbar.redraw();
                }
            });
        }
        Action::Caption => {}
    }
}

fn module_instance() -> Option<HINSTANCE> {
    // SAFETY: a plain query of this module's handle.
    unsafe { GetModuleHandleW(None) }.ok().map(Into::into)
}

fn install(session: Session) {
    SESSION.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            *guard = Some(session);
        }
    });
    ACTIVE.store(true, Ordering::Relaxed);
}

fn begin(request: Request) {
    let busy = SESSION.with(|cell| {
        cell.try_borrow()
            .map(|guard| guard.is_some())
            .unwrap_or(true)
    });
    if busy {
        return;
    }
    let Some(instance) = module_instance() else {
        return;
    };
    if let Request::Screen = request {
        let mut point = POINT::default();
        // SAFETY: `point` is a live, writable POINT.
        let at = if unsafe { GetCursorPos(&mut point) }.is_ok() {
            (point.x, point.y)
        } else {
            (0, 0)
        };
        ACTIVE.store(true, Ordering::Relaxed);
        wait_for_timer();
        ACTIVE.store(false, Ordering::Relaxed);
        capture_and_deliver(monitor_geo(at).monitor);
        return;
    }
    // SAFETY: a plain query of the foreground window.
    let prev_fg = hwnd_key(unsafe { GetForegroundWindow() });
    let (toolbar, pick) = match request {
        Request::Region | Request::Screen => (None, Pick::new(false, instance)),
        Request::Window => (None, Pick::new(true, instance)),
        Request::Toolbar => (Toolbar::new(instance), None),
    };
    if toolbar.is_none() && pick.is_none() {
        info("screenshot_session_failed", &[]);
        return;
    }
    install(Session {
        prev_fg,
        toolbar,
        pick,
    });
}

fn restore_foreground(previous: isize) {
    if previous == 0 {
        return;
    }
    let target = hwnd_from_key(previous);
    // SAFETY: a plain query of the foreground window.
    let current = hwnd_key(unsafe { GetForegroundWindow() });
    // SAFETY: IsWindow takes any handle value and answers whether it names a live window.
    if current != previous && unsafe { IsWindow(Some(target)) }.as_bool() {
        // SAFETY: SetForegroundWindow takes a handle value only; IsWindow just confirmed it.
        let _brought_forward = unsafe { SetForegroundWindow(target) };
    }
}

fn wait_for_timer() {
    let seconds = host().map_or(0, |h| h.timer_seconds());
    if seconds > 0 {
        rightkit_wait::named("the screenshot timer")
            .settle(std::time::Duration::from_secs(u64::from(seconds)));
    }
}

fn finish(outcome: Finish) {
    let Some(session) = take_session() else {
        return;
    };
    let previous = session.prev_fg;
    drop(session);
    match outcome {
        Finish::Cancel => {
            ACTIVE.store(false, Ordering::Relaxed);
            restore_foreground(previous);
        }
        Finish::Pick { window_mode } => {
            let pick = module_instance().and_then(|instance| Pick::new(window_mode, instance));
            match pick {
                Some(pick) => install(Session {
                    prev_fg: previous,
                    toolbar: None,
                    pick: Some(pick),
                }),
                None => ACTIVE.store(false, Ordering::Relaxed),
            }
        }
        Finish::Capture(rect) => {
            wait_for_timer();
            ACTIVE.store(false, Ordering::Relaxed);
            capture_and_deliver(rect);
            restore_foreground(previous);
        }
        Finish::CaptureWindow(rect, window) => {
            wait_for_timer();
            ACTIVE.store(false, Ordering::Relaxed);
            capture_window_and_deliver(rect, window);
            restore_foreground(previous);
        }
    }
}

fn on_thread_message(message: &MSG) {
    match message.message {
        WM_REQUEST => begin(match message.wParam.0 {
            1 => Request::Toolbar,
            2 => Request::Screen,
            3 => Request::Window,
            _ => Request::Region,
        }),
        WM_KEY_ESCAPE => finish(Finish::Cancel),
        WM_KEY_SPACE => toggle_mode(),
        WM_FINISH => {
            if let Some(outcome) = PENDING.take() {
                finish(outcome);
            }
        }
        _ => {}
    }
}

fn capture_and_deliver(requested: RectI) {
    let Some(rect) = requested.intersect(virtual_screen()) else {
        return;
    };
    // SAFETY: DwmFlush takes no arguments.
    unsafe {
        best_effort("DwmFlush", DwmFlush());
        best_effort("DwmFlush", DwmFlush());
    }
    rightkit_wait::named("the desktop composing without the overlays")
        .settle(std::time::Duration::from_millis(30));
    let Some(mut shot) = screen::copy_region(rect.l, rect.t, rect.w(), rect.h()) else {
        info("screenshot_failed", &[("stage", "capture")]);
        return;
    };
    if host().is_some_and(|h| h.include_pointer()) {
        screen::draw_pointer(&shot, rect.l, rect.t);
    }
    for pixel in shot.pixels_mut() {
        *pixel |= 0xFF00_0000;
    }
    deliver(shot, rect);
}

fn capture_pixels(window: isize, pointer: bool) -> Option<snapshot::WindowImage> {
    match snapshot::capture_window_pixels(window, pointer) {
        Ok(image) => Some(image),
        Err(error) => {
            let code = format!("{:#010x}", error.code().0);
            info("shot_wgc_failed", &[("code", code.as_str())]);
            None
        }
    }
}

fn capture_window_and_deliver(requested: RectI, window: isize) {
    let pointer = host().is_some_and(|h| h.include_pointer());
    let captured = (window != 0)
        .then(|| capture_pixels(window, pointer))
        .flatten()
        .and_then(|captured| {
            let shot = Surface::new(captured.width, captured.height)?;
            Some((captured, shot))
        });
    if let Some((captured, mut shot)) = captured {
        shot.pixels_mut().copy_from_slice(&captured.pixels);
        for pixel in shot.pixels_mut() {
            *pixel |= 0xFF00_0000;
        }
        let rect = requested.intersect(virtual_screen()).unwrap_or(requested);
        info("screenshot_window", &[("source", "graphics_capture")]);
        deliver(shot, rect);
        return;
    }
    info("screenshot_window", &[("source", "screen_copy")]);
    capture_and_deliver(requested);
}

fn snip_file(shot: &mut Surface, saved: Option<&Path>) -> Option<PathBuf> {
    if let Some(saved) = saved {
        return Some(saved.to_path_buf());
    }
    let dir = host()?.snip_dir()?;
    fs::create_dir_all(&dir).ok()?;
    let path = unique_path(&dir);
    let (width, height) = (shot.width as u32, shot.height as u32);
    still::encode_png(width, height, shot.pixels_mut(), &path).ok()?;
    Some(path)
}

fn hand_off(shot: &mut Surface, saved: Option<&Path>) {
    let Some(host) = host().filter(|h| h.wants_snip()) else {
        return;
    };
    host.snip(snip_file(shot, saved));
}

fn deliver(mut shot: Surface, rect: RectI) {
    let path = if save_to_desktop() {
        save_png(&mut shot)
    } else {
        None
    };
    hand_off(&mut shot, path.as_deref());
    let copied = copy_to_clipboard(&mut shot);
    info(
        "screenshot",
        &[
            ("saved", if path.is_some() { "yes" } else { "no" }),
            ("clipboard", if copied { "yes" } else { "no" }),
        ],
    );
    show_thumb(&mut shot, path, copied, rect);
}

fn unique_path(dir: &Path) -> PathBuf {
    // SAFETY: a plain query with no pointers kept.
    let now = unsafe { GetLocalTime() };
    let at = LocalTime {
        year: now.wYear,
        month: now.wMonth,
        day: now.wDay,
        hour: now.wHour,
        minute: now.wMinute,
        second: now.wSecond,
    };
    let stem = host().map(|h| h.file_stem(at)).unwrap_or_default();
    still::unique_path(dir, &stem, "png")
}

fn save_png(shot: &mut Surface) -> Option<PathBuf> {
    let Some(dir) = still::desktop_dir() else {
        info("screenshot_failed", &[("stage", "desktop_folder")]);
        return None;
    };
    let path = unique_path(&dir);
    let (width, height) = (shot.width as u32, shot.height as u32);
    match still::encode_png(width, height, shot.pixels_mut(), &path) {
        Ok(()) => Some(path),
        Err(error) => {
            win32_error("WicEncodePng", &error, "shot_save");
            if let Err(error) = fs::remove_file(&path) {
                info(
                    "screenshot_cleanup_failed",
                    &[("error", &error.to_string())],
                );
            }
            None
        }
    }
}

fn copy_to_clipboard(shot: &mut Surface) -> bool {
    let (width, height) = (shot.width, shot.height);
    let pixels: &[u32] = shot.pixels_mut();
    match still::copy_dib_to_clipboard(OWNER.get(), width, height, pixels) {
        Ok(()) => true,
        Err(failure) => {
            match (failure.stage, failure.error) {
                ("open", _) => info("clipboard_failed", &[("stage", "open")]),
                (stage, Some(error)) => {
                    let op = match stage {
                        "empty" => "EmptyClipboard",
                        "alloc" => "GlobalAlloc",
                        _ => "SetClipboardData",
                    };
                    win32_error(op, &error, "shot_clipboard");
                }
                _ => {}
            }
            false
        }
    }
}

fn show_thumb(shot: &mut Surface, path: Option<PathBuf>, copied: bool, rect: RectI) {
    drop(take_thumb());
    let Some(theme) = theme() else {
        return;
    };
    let card = theme.thumb;
    let caption = match (path.is_some(), copied) {
        (true, true) => card.saved_and_copied,
        (true, false) => card.saved,
        (false, _) => return,
    };
    let Some(instance) = module_instance() else {
        return;
    };
    let geo = monitor_geo(((rect.l + rect.r) / 2, (rect.t + rect.b) / 2));
    let s = geo.scale;
    let (source_w, source_h) = (shot.width, shot.height);
    let ratio = ((card.max.0 * s) / source_w as f32)
        .min((card.max.1 * s) / source_h as f32)
        .min(1.0);
    let image_w = ((source_w as f32 * ratio).round() as usize).max(1);
    let image_h = ((source_h as f32 * ratio).round() as usize).max(1);
    let pad = (card.pad * s) as usize;
    let caption_h = (card.caption_height * s) as usize;
    let (card_w, card_h) = (image_w + 2 * pad, image_h + 2 * pad + caption_h);
    let mut canvas = Canvas::new(card_w, card_h);
    canvas.fill_round_rect(
        0.0,
        0.0,
        card_w as f32,
        card_h as f32,
        [card.radius * s; 4],
        card.background.rgb,
        card.background.alpha,
    );
    let source: &[u32] = shot.pixels_mut();
    scale_into(
        &mut canvas.pixels,
        canvas.width,
        (source, source_w, source_h),
        (pad, pad, image_w, image_h),
    );
    if let Some(mask) = text(caption, (card.font * s).round() as i32, false) {
        let y = (pad + image_h) as i32 + (caption_h as i32 - mask.height as i32) / 2;
        canvas.draw_mask(&mask, pad as i32, y, card.text, 1.0);
    }
    let margin = (card.margin * s) as i32;
    let x = geo.work.r - card_w as i32 - margin;
    let y = geo.work.b - card_h as i32 - margin;
    let window = match OwnedWindow::overlay(
        theme.windows.thumb_class,
        theme.windows.thumb_title,
        (x, y, card_w as i32, card_h as i32),
        rightkit_overlay::OverlayStyle::PASSIVE,
        instance,
    ) {
        Ok(window) => window,
        Err(error) => {
            win32_error("CreateWindowExW", &error, "shot_thumb");
            return;
        }
    };
    let hwnd = window.hwnd();
    if let Err(error) = present(hwnd, &canvas, Some((x, y))) {
        win32_error("UpdateLayeredWindow", &error, "shot_thumb");
        return;
    }
    rightkit_overlay::windows::show_noactivate(hwnd.0 as isize);
    // SAFETY: a timer on the thumbnail's own window.
    let _ = unsafe { SetTimer(Some(hwnd), THUMB_TIMER, card.shown_ms, None) };
    THUMB.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            *guard = Some(Thumb {
                _window: window,
                path,
            });
        }
    });
}

fn reveal_saved(path: &Path) {
    let Some(parent) = path.parent() else {
        return;
    };
    let Ok(scope) = rightkit_child_process::reveal::PathScope::new([parent]) else {
        return;
    };
    if let Err(error) = rightkit_child_process::reveal::open(path, &scope) {
        info("screenshot_reveal_failed", &[("error", &error.to_string())]);
    }
}

fn open_thumb() {
    let thumb = take_thumb();
    if let Some(path) = thumb.as_ref().and_then(|t| t.path.as_ref()) {
        reveal_saved(path);
    }
    drop(thumb);
}

extern "system" fn overlay_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: `hwnd` is the window this procedure was called for; the calls take it and plain values,
    // and DefWindowProcW gets the unchanged message.
    unsafe {
        match message {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let _validated = ValidateRect(Some(hwnd), None);
                return LRESULT(0);
            }
            WM_SETCURSOR => {
                set_pick_cursor();
                return LRESULT(1);
            }
            WM_LBUTTONDOWN => {
                let _ = SetCapture(hwnd);
                pick_down();
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                pick_move();
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                pick_up();
                return LRESULT(0);
            }
            WM_CAPTURECHANGED => {
                pick_capture_lost();
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                queue(Finish::Cancel);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}

fn lparam_point(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam.0 & 0xFFFF) as i16 as i32,
        ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
    )
}

extern "system" fn toolbar_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: `hwnd` is the window this procedure was called for; the calls take it and plain values,
    // and DefWindowProcW gets the unchanged message.
    unsafe {
        match message {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let _validated = ValidateRect(Some(hwnd), None);
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let (x, y) = lparam_point(lparam);
                toolbar_hover(x, y);
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_point(lparam);
                toolbar_click(x, y);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}

extern "system" fn thumb_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: `hwnd` is the window this procedure was called for; the calls take it and plain values,
    // and DefWindowProcW gets the unchanged message.
    unsafe {
        match message {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let _validated = ValidateRect(Some(hwnd), None);
                return LRESULT(0);
            }
            WM_TIMER if wparam.0 == THUMB_TIMER => {
                drop(take_thumb());
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                open_thumb();
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                drop(take_thumb());
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}

extern "system" fn plain_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        // SAFETY: default processing of the unchanged message.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// A one-place store for the last captured file until the screen that asks for it takes it.
pub struct SnipSlot(std::sync::Mutex<Option<PathBuf>>);

impl SnipSlot {
    pub const fn new() -> Self {
        Self(std::sync::Mutex::new(None))
    }

    /// Keeps `file`, replacing one nobody took.
    pub fn put(&self, file: PathBuf) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(file);
    }

    pub fn take(&self) -> Option<PathBuf> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

impl Default for SnipSlot {
    fn default() -> Self {
        Self::new()
    }
}

pub struct ShotThread {
    thread_id: u32,
    join: Option<JoinHandle<()>>,
}

impl Drop for ShotThread {
    fn drop(&mut self) {
        // SAFETY: PostThreadMessageW takes plain values and no pointers; a thread that is already gone only
        // makes it fail.
        quiet(unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) });
        if let Some(join) = self.join.take() {
            if join.join().is_err() {
                info("screenshot_thread_panicked", &[]);
            }
        }
    }
}

/// Starts the picker thread. The first caller's theme and host stay.
pub fn start(theme: &'static Theme, host: &'static dyn Host) -> Option<ShotThread> {
    CONFIG.get_or_init(|| (theme, host));
    let (tx, rx) = mpsc::channel::<Option<u32>>();
    let join = thread::Builder::new()
        .name(theme.windows.thread_name.to_string())
        .spawn(move || thread_main(&tx))
        .ok()?;
    match rx.recv() {
        Ok(Some(thread_id)) => Some(ShotThread {
            thread_id,
            join: Some(join),
        }),
        _ => {
            if join.join().is_err() {
                info("screenshot_thread_panicked", &[]);
            }
            None
        }
    }
}

fn register_classes(windows: &Windows, instance: HINSTANCE) -> Result<[ClassGuard; 4], Error> {
    Ok([
        ClassGuard::register(windows.overlay_class, Some(overlay_proc), instance)?,
        ClassGuard::register(windows.toolbar_class, Some(toolbar_proc), instance)?,
        ClassGuard::register(windows.thumb_class, Some(thumb_proc), instance)?,
        ClassGuard::register(windows.plain_class, Some(plain_proc), instance)?,
    ])
}

fn thread_main(ready: &mpsc::Sender<Option<u32>>) {
    // SAFETY: initialises COM on the calling thread; the `Drop`-time branch below balances a success.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    run_loop(ready);
    if com {
        // SAFETY: balances the successful `CoInitializeEx` above, on the same thread.
        unsafe { CoUninitialize() };
    }
}

fn announce(ready: &mpsc::Sender<Option<u32>>, thread_id: Option<u32>) {
    if ready.send(thread_id).is_err() {
        info("screenshot_start_unheard", &[]);
    }
}

fn run_loop(ready: &mpsc::Sender<Option<u32>>) {
    let Some(instance) = module_instance() else {
        announce(ready, None);
        return;
    };
    let Some(theme) = theme() else {
        announce(ready, None);
        return;
    };
    let _classes = match register_classes(&theme.windows, instance) {
        Ok(classes) => classes,
        Err(error) => {
            win32_error("RegisterClassW", &error, "shot_classes");
            announce(ready, None);
            return;
        }
    };
    let Some(painter) = TextPainter::new() else {
        announce(ready, None);
        return;
    };
    PAINTER.with(|cell| *cell.borrow_mut() = Some(painter));
    let owner = match OwnedWindow::overlay(
        theme.windows.plain_class,
        theme.windows.owner_title,
        (0, 0, 0, 0),
        rightkit_overlay::OverlayStyle::PASSIVE,
        instance,
    ) {
        Ok(owner) => owner,
        Err(error) => {
            win32_error("CreateWindowExW", &error, "shot_owner");
            announce(ready, None);
            return;
        }
    };
    OWNER.set(owner.key());

    let mut message = MSG::default();
    // SAFETY: `message` is a live MSG; the call only creates this thread's message queue.
    let _had_message = unsafe { PeekMessageW(&mut message, None, WM_USER, WM_USER, PM_NOREMOVE) };
    // SAFETY: a plain query of the calling thread's id.
    THREAD_ID.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
    // SAFETY: a plain query of the calling thread's id.
    announce(ready, Some(unsafe { GetCurrentThreadId() }));

    // SAFETY: `message` is a live MSG owned by this loop.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        if message.hwnd.0.is_null() {
            on_thread_message(&message);
        } else {
            // SAFETY: `message` was just filled by GetMessageW and outlives both calls.
            unsafe {
                let _translated = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    THREAD_ID.store(0, Ordering::Relaxed);
    ACTIVE.store(false, Ordering::Relaxed);
    drop(take_session());
    drop(take_thumb());
    PAINTER.with(|cell| drop(cell.borrow_mut().take()));
    OWNER.set(0);
    drop(owner);
}
