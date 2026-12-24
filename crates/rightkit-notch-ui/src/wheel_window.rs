//! The tool wheel's window: its thread, the middle button that opens it, the pointer over its
//! segments and side ring, the animation tick, Escape, and the accessibility tree. The
//! application supplies the tools, their words, marks and actions through [`WheelHost`] and
//! drives the wheel through a static [`Handle`].

use crate::motion::Spring;
use crate::wheel::{
    CENTRE, Geometry, PETAL_HALF_DEPTH, PETAL_HALF_SWEEP, RING_GAP, RING_SLOT, SEAM, SPLIT_END,
    circle, clamp01, ease_in, lerp,
};
use crate::wheel_face::{self, CentreWords, Frame, Ring, Style, Tool as FaceTool};
use rightkit_a11y_win::{Element, Kind, Tree, square};
use rightkit_automation::win::input::{RawInput, RawMouse, RawMouseButton};
use rightkit_hotkeys::windows::GlobalHotkeys;
use rightkit_hotkeys::{MouseEvent, MouseKind};
use rightkit_win_ui::canvas::{Canvas, Mask};
use rightkit_win_ui::raii::{ClassGuard, OwnedWindow, hwnd_key};
use rightkit_win_ui::surface::{self, TextPainter};
use std::any::Any;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR};

const WM_SYNC: u32 = WM_APP + 1;
const WM_OPEN: u32 = WM_APP + 2;
const WM_CHOOSE: u32 = WM_APP + 3;
const WM_DISMISS: u32 = WM_APP + 4;
const WM_ASK: u32 = WM_APP + 5;
const WM_PASS: u32 = WM_APP + 6;
const FRAME_TIMER: usize = 1;
const FRAME_MS: u32 = 16;

const MAX_ITEMS: usize = 8;
const RING_REACH: f32 = RING_GAP + RING_SLOT;
const LIFT: (f32, f32) = (0.3, 0.7);
const DULL_SECONDS: f32 = 0.12;
const CENTRE_FADE_SECONDS: f32 = 0.16;
const UNFOLD: (f32, f32) = (0.62, 0.72);
const CONTENTS: (f32, f32) = (0.48, 0.8);
const DRAIN: Duration = Duration::from_millis(600);
const IDLE: Duration = Duration::from_secs(6);

/// The text sizes and breaks of the wheel's words.
pub struct Lettering {
    pub name_size: f32,
    /// Multiplies the coverage of a name, to embolden it.
    pub name_ink: f32,
    /// From this many tools on, a name keeps its line break.
    pub two_lines_from: usize,
    pub close_size: f32,
    pub title_size: f32,
    /// A centre title longer than this many characters is set in `long_title_size`.
    pub long_title: usize,
    pub long_title_size: f32,
    pub hint_size: f32,
    /// The characters after which a hint breaks onto a second line.
    pub hint_width: usize,
}

/// What the wheel is built from; fixed for the life of its thread.
pub struct Spec {
    pub class_name: &'static str,
    pub window_title: &'static str,
    pub thread_name: &'static str,
    pub links_thread_name: &'static str,
    pub style: &'static Style,
    pub lettering: &'static Lettering,
    /// The accessibility area, the id of the wheel's element and the name it reads.
    pub a11y_area: &'static str,
    pub a11y_id: &'static str,
    pub a11y_name: &'static str,
    /// The tool whose segment opens the side ring.
    pub ring_tool: &'static str,
}

/// A segment of the wheel.
pub struct Tool {
    pub id: &'static str,
    pub title: &'static str,
}

/// The chosen ids that are offered (`id`, title) and shown now, in the chosen order, at most `max`.
pub fn chosen_tools(
    offered: &[(&'static str, &'static str)],
    chosen: &[String],
    shown: impl Fn(&str) -> bool,
    max: usize,
) -> Vec<Tool> {
    chosen
        .iter()
        .filter_map(|id| offered.iter().find(|(known, _)| *known == id.as_str()))
        .filter(|(id, _)| shown(id))
        .take(max)
        .map(|&(id, title)| Tool { id, title })
        .collect()
}

/// An entry of the side ring.
pub struct Slot<M> {
    pub id: String,
    pub pinned: bool,
    /// The centre's words while the entry is under the pointer.
    pub hint: String,
    pub mark: M,
}

/// The application's tools, words, marks and actions.
pub trait WheelHost: Send + 'static {
    /// What draws an entry of the side ring.
    type Mark: Copy + 'static;

    /// Whether the middle button opens the wheel.
    fn wanted(&self) -> bool;

    /// Starts or stops the mouse hook that feeds [`Handle::mouse_event`].
    fn needs_mouse(&self, on: bool);

    /// Asked before the wheel opens; false leaves the middle click unanswered.
    fn allow(&mut self) -> bool {
        true
    }

    /// The tools to show, in order; at most eight are used.
    fn tools(&self) -> Vec<Tool>;

    fn enabled(&self, id: &str) -> bool;

    /// The name on a segment; a line break in it is kept on a full wheel.
    fn caption(&self, id: &str, title: &str) -> String;

    /// The centre's title for a tool.
    fn title(&self, title: &str) -> String;

    /// The centre's words under the title.
    fn hint(&self, id: &str) -> String;

    fn close_label(&self) -> String;

    /// The side ring's entries, empty for no ring.
    fn ring(&mut self) -> Vec<Slot<Self::Mark>>;

    /// The centre's title while a ring entry is under the pointer.
    fn ring_title(&self) -> String;

    fn icon(&self, canvas: &mut Canvas, id: &str, centre: (f32, f32), size: f32, alpha: f32);

    fn slot_mark(
        &self,
        canvas: &mut Canvas,
        mark: Self::Mark,
        centre: (f32, f32),
        size: f32,
        ink: (u32, f32),
    );

    /// Carries out a chosen tool.
    fn run(&mut self, id: &str);

    /// Carries out a chosen ring entry; `previous` is the window that had the focus.
    fn choose_slot(&mut self, id: &str, previous: isize);

    /// Sends `events` as one batch tagged so that the mouse hook lets it pass.
    fn send_input(&self, events: &[RawInput], ctx: &str);

    fn log(&self, event: &str, fields: &[(&str, &str)]);

    fn win32_error(&self, op: &str, error: &windows::core::Error, ctx: &str);
}

/// The application's way to a running wheel, from any thread and from the mouse hook.
pub struct Handle {
    thread: AtomicU32,
    open: AtomicBool,
    centre_x: AtomicI32,
    centre_y: AtomicI32,
    outer: AtomicI32,
    taken_middle: AtomicBool,
    taken_left: AtomicBool,
    ring_open: AtomicBool,
    reach: AtomicI32,
}

impl Default for Handle {
    fn default() -> Self {
        Self::new()
    }
}

impl Handle {
    pub const fn new() -> Self {
        Handle {
            thread: AtomicU32::new(0),
            open: AtomicBool::new(false),
            centre_x: AtomicI32::new(0),
            centre_y: AtomicI32::new(0),
            outer: AtomicI32::new(0),
            taken_middle: AtomicBool::new(false),
            taken_left: AtomicBool::new(false),
            ring_open: AtomicBool::new(false),
            reach: AtomicI32::new(0),
        }
    }

    fn post(&self, message: u32, lparam: isize) {
        let id = self.thread.load(Ordering::Relaxed);
        if id != 0 {
            // SAFETY: posts a message carrying a plain integer to a thread by id; no pointer
            // crosses, and a stale id only makes the call fail.
            unsafe { PostThreadMessageW(id, message, WPARAM(0), LPARAM(lparam)) }
                .unwrap_or_default();
        }
    }

    /// Re-reads whether the wheel is wanted.
    pub fn sync(&self) {
        self.post(WM_SYNC, 0);
    }

    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::Relaxed)
    }

    fn contains(&self, point: POINT) -> bool {
        let dx = (point.x - self.centre_x.load(Ordering::Relaxed)) as f32;
        let dy = (point.y - self.centre_y.load(Ordering::Relaxed)) as f32;
        let radius = if self.ring_open.load(Ordering::Relaxed) {
            self.reach.load(Ordering::Relaxed)
        } else {
            self.outer.load(Ordering::Relaxed)
        };
        dx.hypot(dy) <= radius as f32
    }

    /// Takes a button event from the mouse hook; true when the wheel keeps it. The hook must not
    /// pass its own injected events here.
    pub fn mouse_event(&self, event: &MouseEvent) -> bool {
        let point = POINT {
            x: event.x,
            y: event.y,
        };
        let open = self.is_open();
        match event.kind {
            MouseKind::MiddleDown => {
                if open && !self.contains(point) {
                    self.post(WM_DISMISS, 0);
                    return false;
                }
                if !open {
                    self.post(WM_ASK, packed(point));
                }
                self.taken_middle.store(true, Ordering::Relaxed);
                true
            }
            MouseKind::MiddleUp => self.taken_middle.swap(false, Ordering::Relaxed),
            MouseKind::LeftDown if open && self.contains(point) => {
                self.post(WM_CHOOSE, packed(point));
                self.taken_left.store(true, Ordering::Relaxed);
                true
            }
            MouseKind::LeftUp => self.taken_left.swap(false, Ordering::Relaxed),
            MouseKind::LeftDown | MouseKind::RightDown | MouseKind::X1Down | MouseKind::X2Down
                if open =>
            {
                if !self.contains(point) {
                    self.post(WM_DISMISS, 0);
                }
                false
            }
            _ => false,
        }
    }
}

fn packed(point: POINT) -> isize {
    ((point.y as isize) << 32) | (point.x as u32 as isize)
}

fn unpacked(value: isize) -> POINT {
    POINT {
        x: value as u32 as i32,
        y: (value >> 32) as i32,
    }
}

/// A hint on one line, or broken once at the last space within `width` characters.
fn hint_lines(hint: &str, width: usize) -> Vec<String> {
    if hint.chars().count() <= width {
        return if hint.is_empty() {
            Vec::new()
        } else {
            vec![hint.to_string()]
        };
    }
    let head: String = hint.chars().take(width + 1).collect();
    match head.rfind(' ') {
        Some(space) if space > 0 => vec![hint[..space].to_string(), hint[space + 1..].to_string()],
        _ => vec![hint.to_string()],
    }
}

fn name_masks(
    painter: &mut TextPainter,
    lettering: &Lettering,
    lit_name: f32,
    caption: &str,
    count: usize,
    scale: f32,
) -> (Vec<Mask>, Vec<Mask>) {
    let lines: Vec<String> = if count >= lettering.two_lines_from {
        caption.split('\n').map(str::to_string).collect()
    } else {
        vec![caption.replace('\n', " ")]
    };
    let mut set = |size: f32| -> Vec<Mask> {
        let px = (size * scale).round() as i32;
        lines
            .iter()
            .filter_map(|line| painter.render(line, px, true))
            .map(|mut mask| {
                for value in &mut mask.coverage {
                    *value = (f32::from(*value) * lettering.name_ink).round().min(255.0) as u8;
                }
                mask
            })
            .collect()
    };
    (
        set(lettering.name_size),
        set(lettering.name_size * lit_name),
    )
}

fn centre_masks(
    painter: &mut TextPainter,
    lettering: &Lettering,
    title: &str,
    hint: &str,
    scale: f32,
) -> Option<CentreWords> {
    let size = if title.chars().count() > lettering.long_title {
        lettering.long_title_size
    } else {
        lettering.title_size
    };
    let title = painter.render(title, (size * scale).round() as i32, true)?;
    let px = (lettering.hint_size * scale).round() as i32;
    let hints = hint_lines(hint, lettering.hint_width)
        .iter()
        .filter_map(|line| painter.render(line, px, false))
        .collect();
    Some(CentreWords { title, hints })
}

/// The outline of the pin badge on a pinned ring entry.
fn pin_outline((x, y): (f32, f32), k: f32) -> Vec<(f32, f32)> {
    [
        (-1.9, 1.75),
        (1.9, 1.75),
        (1.9, 3.0),
        (1.1, 3.0),
        (1.1, 4.4),
        (3.0, 5.4),
        (3.0, 6.8),
        (0.45, 6.8),
        (0.45, 10.0),
        (-0.45, 10.0),
        (-0.45, 6.8),
        (-3.0, 6.8),
        (-3.0, 5.4),
        (-1.1, 4.4),
        (-1.1, 3.0),
        (-1.9, 3.0),
    ]
    .iter()
    .map(|&(px, py)| (x + px * k, y + (py - 4.1) * k))
    .collect()
}

/// Strokes and fills in the square of an icon: points are fractions of half its side.
#[derive(Clone, Copy)]
pub struct Pen {
    pub centre: (f32, f32),
    pub half: f32,
    /// The stroke width in device pixels.
    pub width: f32,
    pub ink: u32,
    pub alpha: f32,
}

impl Pen {
    pub fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (self.centre.0 + x * self.half, self.centre.1 + y * self.half)
    }

    pub fn line(&self, canvas: &mut Canvas, points: &[(f32, f32)], closed: bool) {
        let placed: Vec<(f32, f32)> = points.iter().map(|&(x, y)| self.at(x, y)).collect();
        canvas.stroke_polyline(&placed, self.width, closed, self.ink, self.alpha);
    }

    /// An open stroke with square ends, filled as one outline.
    pub fn ribbon(&self, canvas: &mut Canvas, points: &[(f32, f32)]) {
        let half = self.width / 2.0;
        let placed: Vec<(f32, f32)> = points.iter().map(|&(x, y)| self.at(x, y)).collect();
        let Some(last) = placed.len().checked_sub(1) else {
            return;
        };
        let side = |i: usize| {
            let (a, b) = (placed[i.saturating_sub(1)], placed[(i + 1).min(last)]);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let length = dx.hypot(dy).max(f32::EPSILON);
            (-dy / length * half, dx / length * half)
        };
        let mut outline: Vec<(f32, f32)> = (0..=last)
            .map(|i| (placed[i].0 + side(i).0, placed[i].1 + side(i).1))
            .collect();
        outline.extend(
            (0..=last)
                .rev()
                .map(|i| (placed[i].0 - side(i).0, placed[i].1 - side(i).1)),
        );
        canvas.fill_polygon(&[outline], self.ink, self.alpha);
    }

    pub fn fill(&self, canvas: &mut Canvas, loops: &[Vec<(f32, f32)>]) {
        let placed: Vec<Vec<(f32, f32)>> = loops
            .iter()
            .map(|points| points.iter().map(|&(x, y)| self.at(x, y)).collect())
            .collect();
        canvas.fill_polygon(&placed, self.ink, self.alpha);
    }

    pub fn lighter(&self, weight: f32) -> Pen {
        Pen {
            width: self.width * weight,
            ..*self
        }
    }

    pub fn ring(&self, canvas: &mut Canvas, (x, y): (f32, f32), radius: f32) {
        let (cx, cy) = self.at(x, y);
        let points = circle(cx, cy, radius * self.half);
        canvas.stroke_polyline(&points, self.width, true, self.ink, self.alpha);
    }

    pub fn dot(&self, canvas: &mut Canvas, (x, y): (f32, f32), radius: f32) {
        let (cx, cy) = self.at(x, y);
        canvas.fill_polygon(&[circle(cx, cy, radius * self.half)], self.ink, self.alpha);
    }

    pub fn block(
        &self,
        canvas: &mut Canvas,
        (x, y): (f32, f32),
        (w, h): (f32, f32),
        radii: [f32; 4],
    ) {
        let (left, top) = self.at(x, y);
        canvas.fill_round_rect(
            left,
            top,
            w * self.half,
            h * self.half,
            radii.map(|radius| radius * self.half),
            self.ink,
            self.alpha,
        );
    }
}

enum Picked {
    Tool(&'static str),
    Slot(String, isize),
}

fn escape_loop(window: isize) -> Option<GlobalHotkeys> {
    GlobalHotkeys::new(move |_| {
        // SAFETY: posts to the wheel's window by handle; a stale handle only fails.
        unsafe {
            PostMessageW(
                Some(HWND(window as *mut std::ffi::c_void)),
                WM_HOTKEY,
                WPARAM(0),
                LPARAM(0),
            )
        }
        .unwrap_or_default();
    })
    .ok()
}

fn hold_escape(keys: Option<&GlobalHotkeys>) -> bool {
    let (Some(keys), Ok(escape)) = (keys, rightkit_hotkeys::parse_chord("Escape")) else {
        return false;
    };
    keys.register(&escape).is_ok()
}

struct Wheel<H: WheelHost> {
    host: H,
    spec: Spec,
    handle: &'static Handle,
    window: OwnedWindow,
    painter: TextPainter,
    escape: Option<GlobalHotkeys>,
    escape_held: bool,
    hooked: bool,
    shown: bool,
    closing: Option<Instant>,
    tools: Vec<Tool>,
    scale: f32,
    origin: (i32, i32),
    t: Spring,
    lift: Vec<Spring>,
    dull: Vec<f32>,
    hovered: Option<usize>,
    centre_hovered: bool,
    centre_fade: f32,
    names: Vec<(Vec<Mask>, Vec<Mask>)>,
    words: Option<(usize, CentreWords)>,
    close_label: Option<Mask>,
    ring: Vec<Slot<H::Mark>>,
    ring_clip: Option<usize>,
    ring_open: bool,
    ring_spring: Spring,
    ring_lift: Vec<Spring>,
    slot_hovered: Option<usize>,
    ring_words: Option<(usize, CentreWords)>,
    pointer: (i32, i32),
    moved: Instant,
    frame: Instant,
    dirty: bool,
}

thread_local! {
    static WHEEL: RefCell<Option<Box<dyn Any>>> = const { RefCell::new(None) };
}

fn with_wheel<H: WheelHost, R>(f: impl FnOnce(&mut Wheel<H>) -> R) -> Option<R> {
    WHEEL.with(|cell| {
        cell.try_borrow_mut()
            .ok()?
            .as_mut()?
            .downcast_mut::<Wheel<H>>()
            .map(f)
    })
}

impl<H: WheelHost> Wheel<H> {
    fn geometry(&self) -> Geometry {
        Geometry {
            count: self.tools.len(),
            reach: if self.ring.is_empty() {
                0.0
            } else {
                RING_REACH
            },
        }
    }

    fn ring_slot_at(&self, x: f32, y: f32) -> Option<usize> {
        let clip = self.ring_clip.filter(|_| self.ring_open)?;
        let geometry = self.geometry();
        geometry.ring_slot(x, y, self.ring.len(), geometry.mid(clip))
    }

    fn open(&mut self, pointer: POINT) {
        let mut tools = self.host.tools();
        tools.truncate(MAX_ITEMS);
        if tools.is_empty() {
            return;
        }
        // SAFETY: takes a point by value and returns a monitor handle; no pointers.
        let monitor = unsafe { MonitorFromPoint(pointer, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `monitor` came from `MonitorFromPoint`, and `info` is a valid MONITORINFO
        // with `cbSize` set to its size.
        if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            return;
        }
        let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
        // SAFETY: `monitor` came from `MonitorFromPoint`; `dpi_x` and `dpi_y` are valid
        // out-pointers to distinct locals.
        self.scale =
            match unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } {
                Ok(()) if dpi_x > 0 => dpi_x as f32 / 96.0,
                _ => 1.0,
            };
        self.lift = vec![Spring::default(); tools.len()];
        self.dull = vec![0.0; tools.len()];
        let count = tools.len();
        self.names = tools
            .iter()
            .map(|tool| {
                let caption = self.host.caption(tool.id, tool.title);
                name_masks(
                    &mut self.painter,
                    self.spec.lettering,
                    self.spec.style.lit_name,
                    &caption,
                    count,
                    self.scale,
                )
            })
            .collect();
        let close = self.host.close_label();
        self.close_label = self.painter.render(
            &close,
            (self.spec.lettering.close_size * self.scale).round() as i32,
            true,
        );
        let ring_clip = tools.iter().position(|tool| tool.id == self.spec.ring_tool);
        self.ring = if ring_clip.is_some() {
            self.host.ring()
        } else {
            Vec::new()
        };
        self.ring_clip = ring_clip.filter(|_| !self.ring.is_empty());
        self.ring_lift = vec![Spring::default(); self.ring.len()];
        self.ring_open = false;
        self.ring_spring = Spring::default();
        self.slot_hovered = None;
        self.ring_words = None;
        self.handle.ring_open.store(false, Ordering::Relaxed);
        self.tools = tools;
        let geometry = self.geometry();
        let side = (geometry.side() * self.scale).round() as i32;
        let work = info.rcWork;
        let fit = |centre: i32, low: i32, high: i32| -> i32 {
            (centre - side / 2).min(high - side).max(low)
        };
        self.origin = (
            fit(pointer.x, work.left, work.right),
            fit(pointer.y, work.top, work.bottom),
        );
        self.handle
            .centre_x
            .store(self.origin.0 + side / 2, Ordering::Relaxed);
        self.handle
            .centre_y
            .store(self.origin.1 + side / 2, Ordering::Relaxed);
        self.handle.outer.store(
            (geometry.outer() * self.scale).round() as i32,
            Ordering::Relaxed,
        );
        self.handle.reach.store(
            ((geometry.outer() + geometry.reach) * self.scale).round() as i32,
            Ordering::Relaxed,
        );
        self.t = Spring::default();
        self.hovered = None;
        self.centre_hovered = false;
        self.centre_fade = 1.0;
        self.words = None;
        self.closing = None;
        self.pointer = (pointer.x, pointer.y);
        self.moved = Instant::now();
        self.frame = Instant::now();
        self.dirty = true;
        self.shown = true;
        self.handle.open.store(true, Ordering::Relaxed);
        self.draw();
        let hwnd = self.window.hwnd();
        rightkit_overlay::windows::show_noactivate(hwnd.0 as isize);
        // SAFETY: `hwnd` is the wheel's own window, owned by this thread; the timer has no
        // callback, so it posts WM_TIMER to that window.
        unsafe { SetTimer(Some(hwnd), FRAME_TIMER, FRAME_MS, None) };
        if !self.escape_held {
            self.escape_held = hold_escape(self.escape.as_ref());
        }
    }

    fn give_back_escape(&mut self) {
        if !self.escape_held {
            return;
        }
        if let (Some(keys), Ok(escape)) = (&self.escape, rightkit_hotkeys::parse_chord("Escape"))
            && let Err(error) = keys.unregister(&escape)
        {
            self.host.log(
                "wheel_escape_release_failed",
                &[("reason", error.to_string().as_str())],
            );
        }
        self.escape_held = false;
    }

    fn close(&mut self) {
        if !self.shown || self.closing.is_some() {
            return;
        }
        self.closing = Some(Instant::now());
        self.hovered = None;
        self.centre_hovered = false;
        self.ring_open = false;
        self.slot_hovered = None;
        self.dirty = true;
        self.handle.open.store(false, Ordering::Relaxed);
        self.handle.ring_open.store(false, Ordering::Relaxed);
        self.give_back_escape();
    }

    fn remove(&mut self) {
        if !self.shown {
            return;
        }
        let hwnd = self.window.hwnd();
        self.give_back_escape();
        self.shown = false;
        rightkit_a11y_win::clear(self.spec.a11y_area);
        self.closing = None;
        self.handle.open.store(false, Ordering::Relaxed);
        self.handle.ring_open.store(false, Ordering::Relaxed);
        // SAFETY: `hwnd` is the wheel's own window, owned by this thread; the timer was set
        // when the wheel was shown.
        if let Err(error) = unsafe { KillTimer(Some(hwnd), FRAME_TIMER) } {
            self.host.win32_error("KillTimer", &error, "wheel");
        }
        rightkit_overlay::windows::hide(hwnd.0 as isize);
    }

    fn pointer_from_centre(&self, point: POINT) -> (f32, f32) {
        (
            (point.x - self.handle.centre_x.load(Ordering::Relaxed)) as f32 / self.scale,
            (point.y - self.handle.centre_y.load(Ordering::Relaxed)) as f32 / self.scale,
        )
    }

    fn tick(&mut self) {
        if !self.shown {
            return;
        }
        if self.closing.is_some_and(|since| since.elapsed() >= DRAIN) {
            self.remove();
            return;
        }
        let now = Instant::now();
        let seconds = now.duration_since(self.frame).as_secs_f32().min(0.05);
        self.frame = now;
        if self.closing.is_none() {
            let mut point = POINT::default();
            // SAFETY: `point` is a valid POINT out-pointer.
            unsafe { GetCursorPos(&mut point) }.unwrap_or_default();
            if (point.x, point.y) != self.pointer {
                self.pointer = (point.x, point.y);
                self.moved = now;
            }
            if now.duration_since(self.moved) >= IDLE {
                self.close();
            } else {
                self.hover(point);
            }
        }
        let (target, spring) = if self.closing.is_some() {
            (0.0, CONTENTS)
        } else {
            (1.0, UNFOLD)
        };
        self.t.step(target, spring, seconds);
        let mut resting = self.t.resting_at(target);
        let lit = self.hovered.filter(|_| self.closing.is_none());
        for (index, lift) in self.lift.iter_mut().enumerate() {
            let goal = if lit == Some(index) { 1.0 } else { 0.0 };
            lift.step(goal, LIFT, seconds);
            resting &= lift.resting_at(goal);
        }
        for (index, dull) in self.dull.iter_mut().enumerate() {
            let goal = if lit.is_some_and(|lit| lit != index) {
                1.0
            } else {
                0.0
            };
            let reach = seconds / DULL_SECONDS;
            *dull = if *dull < goal {
                (*dull + reach).min(goal)
            } else {
                (*dull - reach).max(goal)
            };
            resting &= *dull == goal;
        }
        let ring_goal = if self.ring_open && self.closing.is_none() {
            1.0
        } else {
            0.0
        };
        self.ring_spring.step(ring_goal, LIFT, seconds);
        resting &= self.ring_spring.resting_at(ring_goal);
        let slot_lit = self.slot_hovered.filter(|_| self.closing.is_none());
        for (index, lift) in self.ring_lift.iter_mut().enumerate() {
            let goal = if slot_lit == Some(index) { 1.0 } else { 0.0 };
            lift.step(goal, LIFT, seconds);
            resting &= lift.resting_at(goal);
        }
        self.centre_fade = (self.centre_fade + seconds / CENTRE_FADE_SECONDS).min(1.0);
        resting &= self.centre_fade >= 1.0;
        if self.dirty || !resting {
            self.draw();
        }
        self.dirty = !resting;
    }

    /// Takes the segment, centre and ring entry under the pointer, opening and keeping the ring.
    fn hover(&mut self, point: POINT) {
        let (x, y) = self.pointer_from_centre(point);
        let geometry = self.geometry();
        let segment = geometry.segment(x, y);
        let open_before = self.ring_open;
        let (over, slot) = match self.ring_clip {
            Some(clip) => {
                let count = self.ring.len();
                let bearing = geometry.mid(clip);
                let zone = geometry.in_ring_zone(x, y, count, bearing);
                let slot = if self.ring_open {
                    geometry.ring_slot(x, y, count, bearing)
                } else {
                    None
                };
                if segment == Some(clip) {
                    self.ring_open = true;
                } else if !(self.ring_open && (zone || slot.is_some())) {
                    self.ring_open = false;
                }
                let stays = self.ring_open && (zone || slot.is_some());
                let over = segment.or(stays.then_some(clip));
                (over, if self.ring_open { slot } else { None })
            }
            None => (segment, None),
        };
        let over = over.filter(|&index| self.host.enabled(self.tools[index].id));
        let centre = geometry.is_centre(x, y);
        if over != self.hovered || centre != self.centre_hovered || slot != self.slot_hovered {
            self.hovered = over;
            self.centre_hovered = centre;
            self.slot_hovered = slot;
            self.centre_fade = 0.0;
            self.dirty = true;
        }
        if self.ring_open != open_before {
            self.dirty = true;
        }
        self.handle
            .ring_open
            .store(self.ring_open, Ordering::Relaxed);
    }

    fn a11y_tree(&self) -> Tree {
        let geometry = self.geometry();
        let side = (geometry.side() * self.scale).round();
        let centre = (
            self.origin.0 as f32 + side / 2.0,
            self.origin.1 as f32 + side / 2.0,
        );
        let outer = geometry.outer() * self.scale;
        let value = self.t.value;
        let phase = if value < SPLIT_END { "blob" } else { "split" };
        let mut tree = Tree::new();
        let root = tree.add(
            None,
            Element::new(
                self.spec.a11y_id,
                Kind::Group,
                square(centre, outer, (0, 0)),
            )
            .named(self.spec.a11y_name)
            .attr("phase", phase)
            .attr("closing", self.closing.is_some())
            .attr("count", self.tools.len()),
        );
        let split = ease_in(clamp01(value / SPLIT_END));
        let band = geometry.outer() - CENTRE;
        let half = lerp(geometry.sweep() / 2.0 + SEAM, PETAL_HALF_SWEEP, split);
        let thick = lerp(band / 2.0, PETAL_HALF_DEPTH, split);
        let place = lerp((geometry.outer() + CENTRE) / 2.0, geometry.ring(), split);
        for (index, tool) in self.tools.iter().enumerate() {
            let mid = geometry.mid(index);
            let mut low = (f32::MAX, f32::MAX);
            let mut high = (f32::MIN, f32::MIN);
            for step in 0..=8 {
                let angle = mid - half + 2.0 * half * step as f32 / 8.0;
                for radius in [place - thick, place + thick] {
                    let x = centre.0 + angle.cos() * radius * self.scale;
                    let y = centre.1 + angle.sin() * radius * self.scale;
                    low = (low.0.min(x), low.1.min(y));
                    high = (high.0.max(x), high.1.max(y));
                }
            }
            let bounds = [
                low.0.round() as i32,
                low.1.round() as i32,
                high.0.round() as i32,
                high.1.round() as i32,
            ];
            let mut segment = Element::new(
                format!("{}.segment", self.spec.a11y_id),
                Kind::Button,
                bounds,
            )
            .named(tool.title)
            .attr("id", tool.id)
            .attr("index", index)
            .attr("lit", self.hovered == Some(index));
            if !self.host.enabled(tool.id) {
                segment = segment.disabled();
            }
            tree.add(Some(root), segment);
        }
        tree
    }

    fn draw(&mut self) {
        let lit = self.hovered.filter(|_| self.closing.is_none());
        if let Some(index) = lit
            && self.words.as_ref().is_none_or(|(of, _)| *of != index)
        {
            let tool = &self.tools[index];
            let title = self.host.title(tool.title);
            let hint = self.host.hint(tool.id);
            self.words = centre_masks(
                &mut self.painter,
                self.spec.lettering,
                &title,
                &hint,
                self.scale,
            )
            .map(|words| (index, words));
        }
        let tools: Vec<FaceTool> = self
            .tools
            .iter()
            .enumerate()
            .map(|(index, tool)| FaceTool {
                enabled: self.host.enabled(tool.id),
                lift: self.lift.get(index).map_or(0.0, |spring| spring.value),
                dull: self.dull.get(index).copied().unwrap_or(0.0),
                names: self
                    .names
                    .get(index)
                    .map_or(&[][..], |(names, _)| names.as_slice()),
                lifted: self
                    .names
                    .get(index)
                    .map_or(&[][..], |(_, lifted)| lifted.as_slice()),
            })
            .collect();
        let slot = self
            .slot_hovered
            .filter(|_| self.closing.is_none() && self.ring_open);
        if let Some(index) = slot
            && self.ring_words.as_ref().is_none_or(|(of, _)| *of != index)
        {
            let title = self.host.ring_title();
            self.ring_words = centre_masks(
                &mut self.painter,
                self.spec.lettering,
                &title,
                &self.ring[index].hint,
                self.scale,
            )
            .map(|words| (index, words));
        }
        let ring_centre = slot.and_then(|index| {
            self.ring_words
                .as_ref()
                .filter(|(of, _)| *of == index)
                .map(|(_, words)| words)
        });
        let centre = ring_centre.or_else(|| {
            self.words
                .as_ref()
                .filter(|(index, _)| lit == Some(*index))
                .map(|(_, words)| words)
        });
        let lifts: Vec<f32> = self.ring_lift.iter().map(|spring| spring.value).collect();
        let pinned: Vec<bool> = self.ring.iter().map(|slot| slot.pinned).collect();
        let ring = Ring {
            pinned: &pinned,
            bearing: self.ring_clip.map_or(0.0, |clip| self.geometry().mid(clip)),
            open: if self.closing.is_some() {
                0.0
            } else {
                self.ring_spring.value
            },
            lift: &lifts,
        };
        let frame = Frame {
            geometry: self.geometry(),
            scale: self.scale,
            t: self.t.value,
            closing: self.closing.is_some(),
            tools: &tools,
            lit,
            centre_hovered: self.centre_hovered,
            centre,
            close: self.close_label.as_ref(),
            centre_fade: self.centre_fade,
            ring,
        };
        let shown = &self.tools;
        let slots = &self.ring;
        let host = &self.host;
        let ink = self.spec.style.ink;
        let canvas = wheel_face::draw(
            &frame,
            self.spec.style,
            &mut |canvas, index, centre, size, alpha| {
                host.icon(canvas, shown[index].id, centre, size, alpha);
            },
            &mut |canvas, index, centre, size, ink| {
                host.slot_mark(canvas, slots[index].mark, centre, size, ink);
            },
            &mut |canvas, badge, unit, alpha| {
                canvas.fill_polygon(&[pin_outline(badge, unit)], ink, alpha);
            },
        );
        if let Err(error) = surface::present(self.window.hwnd(), &canvas, Some(self.origin)) {
            self.host
                .win32_error("UpdateLayeredWindow", &error, "wheel");
        }
        if self.shown {
            rightkit_a11y_win::publish(self.spec.a11y_area, self.a11y_tree());
        }
    }

    /// What a left click at `point` picks; the centre closes the wheel.
    fn pick(&mut self, point: POINT) -> Option<Picked> {
        if !self.shown || self.closing.is_some() {
            return None;
        }
        let (x, y) = self.pointer_from_centre(point);
        if self.geometry().is_centre(x, y) {
            self.close();
            return None;
        }
        if let Some(slot) = self.ring_slot_at(x, y) {
            let id = self.ring[slot].id.clone();
            self.remove();
            // SAFETY: takes no arguments and returns the foreground window handle.
            let foreground = unsafe { GetForegroundWindow() };
            return Some(Picked::Slot(id, hwnd_key(foreground)));
        }
        let index = self.geometry().segment(x, y)?;
        let id = self.tools.get(index)?.id;
        if !self.host.enabled(id) {
            return None;
        }
        self.remove();
        Some(Picked::Tool(id))
    }

    fn sync_hook(&mut self) {
        let wanted = self.host.wanted();
        if wanted == self.hooked {
            return;
        }
        self.hooked = wanted;
        if !wanted {
            self.remove();
        }
        self.host.needs_mouse(wanted);
    }

    fn pass_middle_click(&self) {
        let button = |up| {
            RawInput::mouse(RawMouse::Button {
                button: RawMouseButton::Middle,
                up,
            })
        };
        self.host
            .send_input(&[button(false), button(true)], "wheel");
    }
}

fn start_links(handle: &'static Handle, name: &'static str) -> Option<Sender<POINT>> {
    let (ask, asked) = mpsc::channel::<POINT>();
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            while let Ok(point) = asked.recv() {
                let link = rightkit_automation::win::uia::point_is_hyperlink(point.x, point.y, 3);
                handle.post(if link { WM_PASS } else { WM_OPEN }, packed(point));
            }
        })
        .ok()?;
    Some(ask)
}

extern "system" fn wheel_proc<H: WheelHost>(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_TIMER if wparam.0 == FRAME_TIMER => {
            with_wheel::<H, _>(Wheel::tick);
            return LRESULT(0);
        }
        WM_HOTKEY => {
            with_wheel::<H, _>(Wheel::close);
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            // SAFETY: `hwnd` is the window this procedure was called for; a null rectangle
            // validates the whole client area.
            let _validated = unsafe { ValidateRect(Some(hwnd), None) };
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: default processing of the unchanged message.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// Starts the wheel on its own thread.
pub fn start<H: WheelHost>(handle: &'static Handle, spec: Spec, host: H) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name(spec.thread_name.to_string())
        .spawn(move || thread_main(handle, spec, host))
        .map(drop)
}

fn thread_main<H: WheelHost>(handle: &'static Handle, spec: Spec, host: H) {
    // SAFETY: a null module name asks for the calling process's own module handle.
    let Some(instance) = unsafe { GetModuleHandleW(None) }.ok().map(HINSTANCE::from) else {
        return;
    };
    let class_name = HSTRING::from(spec.class_name);
    let class = PCWSTR(class_name.as_ptr());
    let _class = match ClassGuard::register(class, Some(wheel_proc::<H>), instance) {
        Ok(guard) => guard,
        Err(error) => {
            host.win32_error("RegisterClassW", &error, "wheel");
            return;
        }
    };
    let window = match OwnedWindow::overlay(
        class,
        spec.window_title,
        (0, 0, 0, 0),
        rightkit_overlay::OverlayStyle::CLICK_THROUGH,
        instance,
    ) {
        Ok(window) => window,
        Err(error) => {
            host.win32_error("CreateWindowExW", &error, "wheel");
            return;
        }
    };
    let Some(painter) = TextPainter::new() else {
        return;
    };
    let escape = escape_loop(window.hwnd().0 as isize);
    let links_name = spec.links_thread_name;
    let wheel = Wheel {
        host,
        spec,
        handle,
        window,
        painter,
        escape,
        escape_held: false,
        hooked: false,
        shown: false,
        closing: None,
        tools: Vec::new(),
        scale: 1.0,
        origin: (0, 0),
        t: Spring::default(),
        lift: Vec::new(),
        dull: Vec::new(),
        hovered: None,
        centre_hovered: false,
        centre_fade: 1.0,
        names: Vec::new(),
        words: None,
        close_label: None,
        ring: Vec::new(),
        ring_clip: None,
        ring_open: false,
        ring_spring: Spring::default(),
        ring_lift: Vec::new(),
        slot_hovered: None,
        ring_words: None,
        pointer: (0, 0),
        moved: Instant::now(),
        frame: Instant::now(),
        dirty: false,
    };
    WHEEL.with(|cell| *cell.borrow_mut() = Some(Box::new(wheel)));

    let mut message = MSG::default();
    // SAFETY: `message` is a valid MSG; a null window filter reads this thread's own queue,
    // and PM_NOREMOVE leaves any message in place.
    let _had_message = unsafe { PeekMessageW(&mut message, None, WM_USER, WM_USER, PM_NOREMOVE) };
    // SAFETY: takes no arguments and returns the calling thread's id.
    let thread_id = unsafe { GetCurrentThreadId() };
    handle.thread.store(thread_id, Ordering::Relaxed);
    with_wheel::<H, _>(Wheel::sync_hook);
    let links = start_links(handle, links_name);

    // SAFETY: `message` is a valid MSG; a null window filter reads this thread's own queue.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        if !message.hwnd.0.is_null() {
            // SAFETY: `message` was just filled by `GetMessageW` on this thread.
            unsafe {
                DispatchMessageW(&message);
            }
            continue;
        }
        match message.message {
            WM_SYNC => {
                with_wheel::<H, _>(Wheel::sync_hook);
            }
            WM_ASK => {
                if with_wheel::<H, _>(|wheel| wheel.host.allow()) == Some(false) {
                    continue;
                }
                let point = unpacked(message.lParam.0);
                if links.as_ref().is_none_or(|ask| ask.send(point).is_err()) {
                    with_wheel::<H, _>(|wheel| wheel.open(point));
                }
            }
            WM_OPEN => {
                with_wheel::<H, _>(|wheel| wheel.open(unpacked(message.lParam.0)));
            }
            WM_PASS => {
                with_wheel::<H, _>(|wheel| wheel.pass_middle_click());
            }
            WM_DISMISS => {
                with_wheel::<H, _>(Wheel::close);
            }
            WM_CHOOSE => {
                let point = unpacked(message.lParam.0);
                match with_wheel::<H, _>(|wheel| wheel.pick(point)).flatten() {
                    Some(Picked::Tool(id)) => {
                        with_wheel::<H, _>(|wheel| wheel.host.run(id));
                    }
                    Some(Picked::Slot(id, previous)) => {
                        with_wheel::<H, _>(|wheel| wheel.host.choose_slot(&id, previous));
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }
    handle.thread.store(0, Ordering::Relaxed);
    with_wheel::<H, _>(|wheel| wheel.host.needs_mouse(false));
    WHEEL.with(|cell| drop(cell.borrow_mut().take()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_hint_breaks_once_at_a_space() {
        assert_eq!(hint_lines("", 10), Vec::<String>::new());
        assert_eq!(hint_lines("short", 10), ["short"]);
        assert_eq!(
            hint_lines("drag an area here", 10),
            ["drag an", "area here"]
        );
    }

    #[test]
    fn a_packed_point_keeps_negative_coordinates() {
        let point = unpacked(packed(POINT { x: -5, y: -7 }));
        assert_eq!((point.x, point.y), (-5, -7));
    }
}
