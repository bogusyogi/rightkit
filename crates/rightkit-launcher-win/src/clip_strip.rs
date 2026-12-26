//! The keyboard strip over clipboard history: a window thread with its hot key, taking and giving
//! back the foreground, closing on lost front or session lock, capture hiding, mouse, key and
//! wheel decoding, scrolling, timers, the side preview window, menus and drag. The application
//! places and draws it and words it through [`StripHost`].

use rightkit_clipboard_history::control::{
    Browse, BrowserControl, Do, Hit, Key, MenuCommand, MenuFor, MenuRow, Message, Notice, PopHit,
    Tab,
};
use rightkit_clipboard_history::drag;
use rightkit_clipboard_history::model::{self as clip, Item};
use rightkit_clipboard_history::paste::{self as clip_paste, Choice};
use rightkit_clipboard_history::strip::{StripGeometry, StripScroll};
use rightkit_hotkeys::single::GlobalSingle;
use rightkit_hotkeys::{SingleHotkey, SingleStatus, SingleSync};
use rightkit_notch_ui::card::Tail;
use rightkit_notch_ui::layout::{self, Edge};
use rightkit_notch_ui::motion::{self, Spring};
use rightkit_notch_ui::render;
use rightkit_notch_ui::swell::SwellPair;
use rightkit_win_ui::canvas::Canvas;
use rightkit_win_ui::menu::{self, Entry};
use rightkit_win_ui::raii::{ClassGuard, OwnedWindow, hwnd_from_key, hwnd_key};
use rightkit_win_ui::surface;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, VIRTUAL_KEY, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

mod place;
mod tree;

pub use place::{StripMetrics, geometry, place, preview_pose};
pub use tree::{StripNames, tree};

const WM_SYNC: u32 = WM_APP + 1;
const WM_TOGGLE: u32 = WM_APP + 2;
const WM_OPEN_AT: u32 = WM_APP + 3;
const WM_FRONT_LOST: u32 = WM_APP + 4;
const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WTS_SESSION_LOCK: usize = 7;
const ANIM_TIMER: usize = 1;
const CLOCK_TIMER: usize = 2;
const TOAST_TIMER: usize = 3;
const MK_LBUTTON: usize = 0x1;

/// The application's names, ids, timer times and callbacks for the strip.
#[derive(Clone, Copy)]
pub struct StripSpec {
    pub thread_name: &'static str,
    pub class: PCWSTR,
    pub preview_class: PCWSTR,
    pub title: &'static str,
    pub preview_title: &'static str,
    /// How often a moving strip is stepped.
    pub anim_ms: u32,
    /// How often an open strip redraws its ages.
    pub clock_ms: u32,
    /// How far a press moves before it is a drag, in unscaled pixels.
    pub drag_distance: f32,
    /// How far below its place an unattached strip starts, beyond its own height, unscaled.
    pub rise: f32,
    /// Whether the windows are kept out of screen captures; asked each time it is applied.
    pub hide_from_capture: fn() -> bool,
    pub log: fn(&str, &str, &[(&str, &str)]),
    pub win32_error: fn(&str, &windows::core::Error, &str),
}

/// What the application supplies: placement, drawing, wording and saved choices. Every call
/// comes on the strip's own thread.
pub trait StripHost {
    /// Whether clipboard history is on.
    fn enabled(&self) -> bool;
    /// Says that it is off.
    fn refuse_off(&self);
    fn remember_board(&self) -> bool;
    fn plain_default(&self) -> bool;
    fn card_size(&self) -> CardSize;
    fn show_numbers(&self) -> bool;
    /// Whether the strip is placed at the bottom of the screen whatever the notch.
    fn at_bottom(&self) -> bool;
    /// The notch on the monitor of `point`, if one is shown there.
    fn notch_spot(&self, point: (i32, i32)) -> Option<NotchSpot>;
    /// The zone's distance from UTC, in seconds.
    fn local_offset_secs(&self) -> i64;

    /// The chord to hold, while the strip has a shortcut.
    fn hotkey(&self) -> Option<String>;
    fn hotkey_answer(&self) -> Option<bool>;
    fn ask_hotkey(&self, chord: &str);
    fn hotkey_words(&self, status: SingleStatus) -> &'static str;
    fn status_changed(&self);

    /// A notice's words, whether it is an alert, and how many seconds it shows.
    fn notice(&self, notice: Notice) -> (String, bool, u64);
    fn add_to_board_label(&self) -> String;
    fn menu_label(&self, command: MenuCommand, browse: &Browse) -> String;

    /// Sets scale, card side, edge, size, pose and position for this monitor.
    fn layout(
        &self,
        state: &mut StripState,
        spot: Option<NotchSpot>,
        work: (i32, i32, i32, i32),
        bottom: bool,
    );
    fn geometry(&self, state: &StripState) -> StripGeometry;
    /// Whether `x`, `y` is in the row the wheel scrolls as tabs.
    fn in_tab_row(&self, state: &StripState, x: f32, y: f32) -> bool;
    /// The corner radius of the strip and of its preview.
    fn corners(&self, state: &StripState) -> (f32, f32);
    /// Draws the strip and records where its tabs, cards and controls are.
    fn render(&mut self, state: &mut StripState) -> Canvas;
    fn preview_picture(&mut self, state: &mut StripState, item: &Item) -> Canvas;
    fn preview_pose(
        &self,
        state: &StripState,
        picture: &Canvas,
        work: (i32, i32, i32, i32),
    ) -> (render::Body, Edge);
    /// Publishes the accessibility tree; `preview` is the preview window's frame while it shows.
    fn publish(&self, state: &StripState, preview: Option<[i32; 4]>);
    /// Takes the accessibility tree down.
    fn unpublish(&self);
    /// The strip closed: drop what drawing kept.
    fn closed(&mut self);
}

static THREAD_ID: AtomicU32 = AtomicU32::new(0);
static SHOWN_HWND: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static SPEC: Cell<Option<StripSpec>> = const { Cell::new(None) };
    static STRIP: RefCell<Option<Strip>> = const { RefCell::new(None) };
}

fn log(level: &str, event: &str, fields: &[(&str, &str)]) {
    if let Some(spec) = SPEC.get() {
        (spec.log)(level, event, fields);
    }
}

fn win32_error(op: &str, error: &windows::core::Error, ctx: &str) {
    if let Some(spec) = SPEC.get() {
        (spec.win32_error)(op, error, ctx);
    }
}

fn capture_affinity(spec: &StripSpec) -> WINDOW_DISPLAY_AFFINITY {
    if (spec.hide_from_capture)() {
        WDA_EXCLUDEFROMCAPTURE
    } else {
        WDA_NONE
    }
}

pub fn is_foreground() -> bool {
    let shown = SHOWN_HWND.load(Ordering::Relaxed);
    // SAFETY: a plain query.
    shown != 0 && hwnd_key(unsafe { GetForegroundWindow() }) == shown
}

static PICK: Mutex<Option<String>> = Mutex::new(None);
static STATUS: Mutex<&'static str> = Mutex::new("");

pub fn hotkey_status() -> &'static str {
    *STATUS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn set_status(next: &'static str, host: &dyn StripHost) {
    let mut status = STATUS.lock().unwrap_or_else(PoisonError::into_inner);
    if *status != next {
        *status = next;
        drop(status);
        host.status_changed();
    }
}

#[derive(Clone, Copy, Debug)]
pub struct NotchSpot {
    pub edge: Edge,
    pub notch: (i32, i32, i32, i32),
    pub scale: f32,
}

/// Starts the strip's thread. `host` is made on that thread; `None` ends it.
pub fn start(spec: fn() -> StripSpec, host: fn() -> Option<Box<dyn StripHost>>) {
    let spawned = std::thread::Builder::new()
        .name(spec().thread_name.to_string())
        .spawn(move || thread_main(spec(), host));
    if spawned.is_err() {
        (spec().log)("info", "clipboard_strip", &[("result", "no_thread")]);
    }
}

/// Reads the shortcut again.
pub fn sync() {
    post(WM_SYNC);
}

/// Opens the strip, or closes an open one.
pub fn flip() {
    post(WM_TOGGLE);
}

/// Opens the strip with the item `id` selected.
pub fn open_at(id: &str) {
    *PICK.lock().unwrap_or_else(PoisonError::into_inner) = Some(id.to_string());
    post(WM_OPEN_AT);
}

fn best_effort<T>(op: &str, result: windows::core::Result<T>) {
    if let Err(error) = result {
        win32_error(op, &error, "");
    }
}

fn quiet<T>(result: windows::core::Result<T>) {
    drop(result);
}

fn post(message: u32) {
    let id = THREAD_ID.load(Ordering::Relaxed);
    if id != 0 {
        // SAFETY: PostThreadMessageW takes plain values and no pointers; an id that names no live
        // thread only makes it fail.
        quiet(unsafe { PostThreadMessageW(id, message, WPARAM(0), LPARAM(0)) });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CardSize {
    Small,
    Medium,
    Large,
}

impl CardSize {
    pub fn named(name: &str) -> CardSize {
        match name {
            "small" => CardSize::Small,
            "large" => CardSize::Large,
            _ => CardSize::Medium,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

struct Preview {
    picture: Canvas,
    pose: render::Body,
    edge: Edge,
}

/// What the open strip is and where it put things; the host reads it to place and draw.
pub struct StripState {
    pub browse: Browse,
    pub popover_rect: Option<Rect>,
    pub hits: Vec<(Rect, PopHit)>,
    pub strip: StripScroll,
    pub hover_scale: Vec<Spring>,
    pub ring: Spring,
    pub message: Option<Message>,
    pub closing: bool,
    pub vertical: bool,
    pub k: f32,
    pub dpi: u32,
    pub card_px: f32,
    pub size_class: CardSize,
    pub numbers: bool,
    pub size: (usize, usize),
    pub edge: Option<Edge>,
    pub pose: Option<render::Body>,
    pub origin: (i32, i32),
    /// Where an unattached strip sits.
    pub place: (i32, i32),
    pub tabs: Vec<(Rect, Tab, Option<String>)>,
    pub tab_scroll: f32,
    pub card_rects: Vec<Rect>,
    pub action_rect: Option<Rect>,
}

impl StripState {
    pub fn screen_origin(&self) -> (i32, i32) {
        match &self.pose {
            Some(pose) => (pose.window.0 + self.origin.0, pose.window.1 + self.origin.1),
            None => self.place,
        }
    }

    /// Whether there is a line under the cards.
    pub fn footer_shown(&self) -> bool {
        self.browse.footer(self.message.as_ref()).is_some()
    }
}

struct Strip {
    window: OwnedWindow,
    preview_window: OwnedWindow,
    spec: StripSpec,
    host: Box<dyn StripHost>,
    state: StripState,
    hotkey: SingleHotkey,
    registrar: GlobalSingle,
    shown: bool,
    in_menu: bool,
    previous: isize,
    scroll_spring: Spring,
    spot: Option<NotchSpot>,
    work: (i32, i32, i32, i32),
    bottom: bool,
    swell: SwellPair,
    preview_swell: SwellPair,
    preview_wanted: bool,
    preview: Option<Preview>,
    last_tick: Option<Instant>,
    frame: Option<Canvas>,
}

fn with_strip<R>(f: impl FnOnce(&mut Strip) -> R) -> Option<R> {
    STRIP.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

impl Strip {
    fn blank(
        window: OwnedWindow,
        preview_window: OwnedWindow,
        spec: StripSpec,
        host: Box<dyn StripHost>,
    ) -> Strip {
        Strip {
            window,
            preview_window,
            spec,
            host,
            state: StripState {
                browse: Browse::new(),
                popover_rect: None,
                hits: Vec::new(),
                strip: StripScroll::default(),
                hover_scale: Vec::new(),
                ring: Spring::at(0.0),
                message: None,
                closing: false,
                vertical: false,
                k: 1.0,
                dpi: 96,
                card_px: 0.0,
                size_class: CardSize::Medium,
                numbers: true,
                size: (1, 1),
                edge: None,
                pose: None,
                origin: (0, 0),
                place: (0, 0),
                tabs: Vec::new(),
                tab_scroll: 0.0,
                card_rects: Vec::new(),
                action_rect: None,
            },
            hotkey: SingleHotkey::default(),
            registrar: GlobalSingle::new(flip, |error| {
                log(
                    "info",
                    "clipboard_hotkey_unregister_failed",
                    &[("error", error)],
                );
            }),
            shown: false,
            in_menu: false,
            previous: 0,
            scroll_spring: Spring::at(0.0),
            spot: None,
            work: (0, 0, 0, 0),
            bottom: false,
            swell: SwellPair::new(),
            preview_swell: SwellPair::new(),
            preview_wanted: false,
            preview: None,
            last_tick: None,
            frame: None,
        }
    }

    fn flash(&mut self, text: &str, alert: bool, seconds: u64) {
        self.state.message = Some(Message {
            text: text.to_string(),
            alert,
            at: Instant::now(),
            millis: seconds * 1000,
        });
        if self.shown {
            self.relayout();
            // SAFETY: a timer on this thread's own window; it only redraws.
            let _ = unsafe {
                SetTimer(
                    Some(self.window.hwnd()),
                    TOAST_TIMER,
                    (seconds * 1000) as u32 + 50,
                    None,
                )
            };
        }
    }

    fn layout(
        &mut self,
        spot: Option<NotchSpot>,
        work: (i32, i32, i32, i32),
        dpi: u32,
        bottom: bool,
    ) {
        self.spot = spot;
        self.work = work;
        self.bottom = bottom;
        self.state.dpi = dpi;
        self.host.layout(&mut self.state, spot, work, bottom);
    }

    fn relayout(&mut self) {
        let (spot, work, bottom) = (self.spot, self.work, self.bottom);
        let dpi = self.state.dpi;
        self.layout(spot, work, dpi, bottom);
    }

    fn geometry(&self) -> StripGeometry {
        self.host.geometry(&self.state)
    }

    fn reveal(&mut self) {
        let geometry = self.geometry();
        let animate = self.shown && !self.state.closing;
        if self
            .state
            .strip
            .reveal(self.state.browse.selected, geometry, animate)
        {
            self.scroll_spring = Spring::at(self.state.strip.at);
            self.wake();
        }
    }

    fn wake(&self) {
        if self.shown {
            // SAFETY: a timer on this thread's own window.
            let _ = unsafe {
                SetTimer(
                    Some(self.window.hwnd()),
                    ANIM_TIMER,
                    self.spec.anim_ms,
                    None,
                )
            };
        }
    }

    fn ring_goal(&self) -> f32 {
        let geometry = self.geometry();
        self.state.browse.selected as f32 * (geometry.card + geometry.gap)
    }

    fn draw(&mut self) {
        self.wake();
        self.frame = Some(self.host.render(&mut self.state));
        self.paint_frame();
    }

    fn preview_frame(&self) -> Option<[i32; 4]> {
        let preview = self.preview_window.hwnd();
        let mut frame = windows::Win32::Foundation::RECT::default();
        // SAFETY: `frame` is a live, writable RECT and the preview window is owned by this thread.
        let placed = unsafe { GetWindowRect(preview, &mut frame) }.is_ok();
        // SAFETY: IsWindowVisible takes a handle value and answers false for one that is gone.
        let visible = unsafe { IsWindowVisible(preview) }.as_bool();
        (self.preview.is_some() && placed && visible).then_some([
            frame.left,
            frame.top,
            frame.right,
            frame.bottom,
        ])
    }

    fn paint_frame(&mut self) {
        let hwnd = self.window.hwnd();
        let Some(frame) = self.frame.as_ref() else {
            return;
        };
        let (slide, open) = self.swell.values();
        let tail = self.state.edge.map(|edge| Tail { edge, offset: 0 });
        let result = match (&self.state.pose, tail) {
            (Some(pose), Some(tail)) => {
                let canvas = render::render_emerging_picture(
                    frame,
                    tail,
                    pose,
                    (slide, open),
                    self.host.corners(&self.state).0,
                    self.state.dpi,
                );
                surface::present_with_alpha(
                    hwnd,
                    &canvas,
                    Some((pose.window.0, pose.window.1)),
                    255,
                )
            }
            _ => {
                let rise = (1.0 - slide.clamp(0.0, 1.2))
                    * (self.state.size.1 as f32 + self.spec.rise * layout::scale(self.state.dpi));
                let alpha = (slide.clamp(0.0, 1.0) * 255.0).round() as u8;
                surface::present_with_alpha(
                    hwnd,
                    frame,
                    Some((self.state.place.0, self.state.place.1 + rise.round() as i32)),
                    alpha,
                )
            }
        };
        if let Err(error) = result {
            win32_error("UpdateLayeredWindow", &error, "clipboard_strip");
        }
        if self.shown {
            self.host.publish(&self.state, self.preview_frame());
        }
    }

    /// A point of the window as a point of the drawn strip.
    fn local(&self, x: f32, y: f32) -> (f32, f32) {
        (
            x - self.state.origin.0 as f32,
            y - self.state.origin.1 as f32,
        )
    }

    fn open(&mut self, pick: Option<String>) {
        if !self.host.enabled() {
            self.host.refuse_off();
            return;
        }
        let mut point = POINT::default();
        // SAFETY: `point` is a live, writable POINT for the call.
        best_effort("GetCursorPos", unsafe { GetCursorPos(&mut point) });
        let Some(monitor) = rightkit_overlay::windows::monitor_at(point.x, point.y) else {
            return;
        };
        let dpi = monitor.dpi;
        let work = (
            monitor.work.left as i32,
            monitor.work.top as i32,
            monitor.work.right as i32,
            monitor.work.bottom as i32,
        );
        // SAFETY: a plain query of the foreground window.
        self.previous = hwnd_key(unsafe { GetForegroundWindow() });
        self.state.browse.offset = self.host.local_offset_secs();
        let restore = !self.shown && self.host.remember_board();
        self.state.browse.begin(restore);
        self.state.size_class = self.host.card_size();
        self.state.numbers = self.host.show_numbers();
        self.preview_wanted = false;
        self.preview = None;
        self.state.message = None;
        self.state.strip.reset();
        self.state.tab_scroll = 0.0;
        self.recompute();
        if let Some(id) = pick {
            self.state.browse.select(&id);
        }
        let spot = self.host.notch_spot((point.x, point.y));
        let bottom = self.host.at_bottom();
        self.layout(spot, work, dpi, bottom);
        self.shown = false;
        self.state.closing = false;
        self.reveal();
        self.shown = true;
        self.state.ring.settle(self.ring_goal());
        self.swell.reset();
        self.preview_swell.reset();
        self.swell.rise();
        self.last_tick = None;
        self.frame = Some(self.host.render(&mut self.state));
        self.paint_frame();
        let hwnd = self.window.hwnd();
        // SAFETY: plain query; a stale or null window handle only yields 0.
        let front = unsafe { GetWindowThreadProcessId(hwnd_from_key(self.previous), None) };
        // SAFETY: a plain query of the calling thread's id.
        let own = unsafe { GetCurrentThreadId() };
        let joined =
            // SAFETY: thread ids are plain values; a refused attach answers false and is not
            // undone below.
            front != 0 && front != own && unsafe { AttachThreadInput(own, front, true) }.as_bool();
        // SAFETY: calls on this thread's own windows with handles that stay live; a Win32 failure is
        // reported by best_effort.
        unsafe {
            best_effort(
                "SetWindowDisplayAffinity",
                SetWindowDisplayAffinity(hwnd, capture_affinity(&self.spec)),
            );
            best_effort(
                "SetWindowDisplayAffinity",
                SetWindowDisplayAffinity(self.preview_window.hwnd(), capture_affinity(&self.spec)),
            );
            SHOWN_HWND.store(hwnd_key(hwnd), Ordering::Relaxed);
            let _was_visible = ShowWindow(hwnd, SW_SHOW);
            if !SetForegroundWindow(hwnd).as_bool() {
                log("warn", "clipboard_strip_front_refused", &[]);
            }
            best_effort("SetFocus", SetFocus(Some(hwnd)));
        }
        if joined {
            // SAFETY: undoes the attachment made just above.
            let _input_attached = unsafe { AttachThreadInput(own, front, false) };
        }
        // SAFETY: a timer on this thread's own window.
        let _ = unsafe { SetTimer(Some(hwnd), ANIM_TIMER, self.spec.anim_ms, None) };
        // SAFETY: a timer on this thread's own window.
        let _ = unsafe { SetTimer(Some(hwnd), CLOCK_TIMER, self.spec.clock_ms, None) };
    }

    fn close(&mut self, animate: bool, give_back: bool) {
        if !self.shown {
            return;
        }
        self.state.browse.popover = None;
        if self.state.browse.let_go() {
            // SAFETY: lets go of the capture this thread took for the drag.
            unsafe {
                quiet(ReleaseCapture());
            };
        }
        if animate && !self.state.closing {
            self.state.closing = true;
            self.hide_preview(true);
            self.swell.fall();
            self.preview_swell.fall();
            self.wake();
            if give_back {
                self.give_back();
            }
            return;
        }
        self.finish_close();
        if give_back {
            self.give_back();
        }
    }

    fn finish_close(&mut self) {
        self.shown = false;
        self.host.unpublish();
        self.state.closing = false;
        let hwnd = self.window.hwnd();
        // SAFETY: calls on this thread's own windows; a timer that is not set only makes KillTimer fail.
        unsafe {
            quiet(KillTimer(Some(hwnd), ANIM_TIMER));
            quiet(KillTimer(Some(hwnd), CLOCK_TIMER));
            quiet(KillTimer(Some(hwnd), TOAST_TIMER));
            SHOWN_HWND.store(0, Ordering::Relaxed);
            let _was_visible = ShowWindow(hwnd, SW_HIDE);
            let _was_visible = ShowWindow(self.preview_window.hwnd(), SW_HIDE);
        }
        self.state.browse.finish(self.host.remember_board());
        self.frame = None;
        self.preview = None;
        self.preview_wanted = false;
        self.host.closed();
    }

    fn give_back(&self) {
        let previous = hwnd_from_key(self.previous);
        // SAFETY: IsWindow takes any handle value and answers whether it names a live window.
        if self.previous != 0 && unsafe { IsWindow(Some(previous)) }.as_bool() {
            // SAFETY: SetForegroundWindow takes a handle value only; IsWindow just confirmed it.
            let _brought_forward = unsafe { SetForegroundWindow(previous) };
        }
    }

    fn animate(&mut self) {
        let now = Instant::now();
        let seconds = self
            .last_tick
            .map_or(self.spec.anim_ms as f32 / 1000.0, |at| {
                now.duration_since(at).as_secs_f32().min(0.05)
            });
        self.last_tick = Some(now);
        let mut busy = self.swell.step();
        if self.state.closing && !busy {
            self.finish_close();
            return;
        }
        busy |= self.preview_swell.step();
        let mut moving = false;
        for (index, spring) in self.state.hover_scale.iter_mut().enumerate() {
            let target = f32::from(u8::from(self.state.browse.hovered == Some(index)));
            if !spring.resting_at(target) {
                spring.step(target, motion::EMPHASIS, seconds);
                moving = true;
            }
        }
        let ring_goal = self.ring_goal();
        if !self.state.ring.resting_within(ring_goal, 0.5, 5.0) {
            self.state.ring.step(ring_goal, motion::GLIDE, seconds);
            moving = true;
        } else if self.state.ring.value != ring_goal {
            self.state.ring.settle(ring_goal);
            moving = true;
        }
        if let Some(goal) = self.state.strip.goal {
            self.scroll_spring.step(goal, motion::GLIDE, seconds);
            self.state.strip.at = self.scroll_spring.value;
            if self.scroll_spring.resting_within(goal, 0.5, 5.0) {
                self.state.strip.at = goal;
                self.state.strip.goal = None;
            }
            moving = true;
        }
        if moving {
            self.frame = Some(self.host.render(&mut self.state));
        }
        self.paint_frame();
        self.paint_preview();
        if !busy && !moving {
            // SAFETY: a timer on this thread's own window; KillTimer fails harmlessly if it is not set.
            quiet(unsafe { KillTimer(Some(self.window.hwnd()), ANIM_TIMER) });
            if !self.preview_wanted && self.preview.is_some() {
                self.preview = None;
                // SAFETY: hides this thread's own preview window.
                let _was_visible = unsafe { ShowWindow(self.preview_window.hwnd(), SW_HIDE) };
            }
        }
    }

    fn toggle_preview(&mut self) {
        if self.preview_wanted {
            self.hide_preview(true);
        } else {
            self.preview_wanted = true;
            self.show_preview();
        }
    }

    fn hide_preview(&mut self, animate: bool) {
        self.preview_wanted = false;
        if animate && self.preview.is_some() {
            self.preview_swell.fall();
            self.wake();
        } else {
            self.preview = None;
            // SAFETY: hides this thread's own preview window.
            let _was_visible = unsafe { ShowWindow(self.preview_window.hwnd(), SW_HIDE) };
        }
    }

    fn refresh_preview(&mut self) {
        if self.preview_wanted {
            self.show_preview();
        }
    }

    fn show_preview(&mut self) {
        let Some(item) = self.state.browse.selected_item().cloned() else {
            self.hide_preview(false);
            return;
        };
        let picture = self.host.preview_picture(&mut self.state, &item);
        self.hang_preview(picture);
    }

    fn hang_preview(&mut self, picture: Canvas) {
        let (pose, edge) = self.host.preview_pose(&self.state, &picture, self.work);
        let fresh = self.preview.is_none();
        if fresh {
            self.preview_swell.reset();
            self.preview_swell.rise();
        } else {
            self.preview_swell.hold_out();
        }
        self.preview = Some(Preview {
            picture,
            pose,
            edge,
        });
        self.paint_preview();
        if fresh {
            // SAFETY: calls on this thread's own window.
            unsafe {
                best_effort(
                    "SetWindowDisplayAffinity",
                    SetWindowDisplayAffinity(
                        self.preview_window.hwnd(),
                        capture_affinity(&self.spec),
                    ),
                );
            };
            // SAFETY: shows this thread's own window without taking the foreground.
            let _was_visible = unsafe { ShowWindow(self.preview_window.hwnd(), SW_SHOWNOACTIVATE) };
        }
        self.wake();
    }

    fn paint_preview(&mut self) {
        let Some(preview) = &self.preview else {
            return;
        };
        let tail = Tail {
            edge: preview.edge,
            offset: 0,
        };
        let canvas = render::render_emerging_picture(
            &preview.picture,
            tail,
            &preview.pose,
            self.preview_swell.values(),
            self.host.corners(&self.state).1,
            self.state.dpi,
        );
        if let Err(error) = surface::present_with_alpha(
            self.preview_window.hwnd(),
            &canvas,
            Some((preview.pose.window.0, preview.pose.window.1)),
            255,
        ) {
            win32_error("UpdateLayeredWindow", &error, "clipboard_preview");
        }
    }

    fn on_screen(&self, rect: &Rect) -> [i32; 4] {
        let (ox, oy) = self.state.screen_origin();
        [
            ox + rect.x.round() as i32,
            oy + rect.y.round() as i32,
            ox + (rect.x + rect.w).round() as i32,
            oy + (rect.y + rect.h).round() as i32,
        ]
    }

    fn card_at(&self, x: f32, y: f32) -> Option<usize> {
        if x < 0.0 || y < 0.0 || x >= self.state.size.0 as f32 || y >= self.state.size.1 as f32 {
            return None;
        }
        self.state.card_rects.iter().position(|rect| rect.has(x, y))
    }

    fn wheel(&mut self, x: f32, y: f32, delta: i32) -> Do {
        let k = self.state.k;
        let step = delta as f32 / 120.0;
        if self.host.in_tab_row(&self.state, x, y) {
            self.state.tab_scroll -= step * 60.0 * k;
            return Do::Redraw;
        }
        let geometry = self.geometry();
        self.state.strip.wheel(step, geometry);
        self.scroll_spring = Spring::at(self.state.strip.at);
        Do::Redraw
    }

    fn menu(&self, what: &MenuFor) -> (Vec<Entry>, Vec<MenuCommand>) {
        let mut commands = Vec::new();
        let entries = self.menu_entries(self.state.browse.menu_rows(what), &mut commands);
        (entries, commands)
    }

    /// Words the rows; an entry's id is its command's place in `commands`, from 1.
    fn menu_entries(&self, rows: Vec<MenuRow>, commands: &mut Vec<MenuCommand>) -> Vec<Entry> {
        rows.into_iter()
            .map(|row| match row {
                MenuRow::Rule => Entry::rule(),
                MenuRow::AddToBoard(rows) => {
                    let mut add = Entry::line(0, self.host.add_to_board_label());
                    add.children = self.menu_entries(rows, commands);
                    add
                }
                MenuRow::Item { command, checked } => {
                    commands.push(command);
                    let mut entry = Entry::line(
                        commands.len() as u32,
                        self.host.menu_label(command, &self.state.browse),
                    );
                    entry.checked = checked;
                    entry
                }
            })
            .collect()
    }

    fn sync_hotkey(&mut self) {
        let want = self.host.hotkey();
        let answer = self.host.hotkey_answer();
        let synced = self.hotkey.sync(
            &mut self.registrar,
            want.as_deref(),
            |text| clip::parse_hotkey(text).map(|h| h.kit_text()),
            answer,
        );
        set_status(
            self.host.hotkey_words(self.hotkey.status()),
            self.host.as_ref(),
        );
        if let SingleSync::Refused { chord, why } = &synced {
            log(
                "info",
                "clipboard_hotkey_refused",
                &[("chord", chord.as_str()), ("why", why.as_str())],
            );
            if let Some(text) = &want {
                self.host.ask_hotkey(text);
            }
        }
        if want.is_none() && self.shown {
            self.close(false, true);
        }
    }
}

impl BrowserControl for Strip {
    fn browse(&self) -> &Browse {
        &self.state.browse
    }

    fn browse_mut(&mut self) -> &mut Browse {
        &mut self.state.browse
    }

    fn shown(&self) -> bool {
        self.shown
    }

    fn closing(&self) -> bool {
        self.state.closing
    }

    fn close(&mut self, animate: bool, give_back: bool) {
        Strip::close(self, animate, give_back);
    }

    fn paste(&mut self, id: &str, choice: Choice) {
        let previous = self.previous;
        Strip::close(self, false, false);
        clip_paste::choose(id, choice, previous);
    }

    fn open_item(&mut self, id: &str) {
        clip_paste::open_item(id);
    }

    fn open_history_folder(&mut self) {
        if let Some(root) = clip::root() {
            open_path(&root);
        }
    }

    fn plain_default(&self) -> bool {
        self.host.plain_default()
    }

    fn preview_wanted(&self) -> bool {
        self.preview_wanted
    }

    fn open_preview(&mut self) {
        self.preview_wanted = true;
        self.show_preview();
    }

    fn toggle_preview(&mut self) {
        Strip::toggle_preview(self);
    }

    fn hide_preview(&mut self, animate: bool) {
        Strip::hide_preview(self, animate);
    }

    fn refresh_preview(&mut self) {
        Strip::refresh_preview(self);
    }

    fn cards_changed(&mut self, count: usize) {
        self.state.hover_scale.resize(count, Spring::at(0.0));
    }

    fn geometry(&self) -> StripGeometry {
        Strip::geometry(self)
    }

    fn reset_scroll(&mut self) {
        self.state.strip.reset();
    }

    fn reveal(&mut self) {
        Strip::reveal(self);
    }

    fn relayout(&mut self) {
        Strip::relayout(self);
    }

    fn start_animation(&mut self) {
        Strip::wake(self);
    }

    fn notice(&mut self, notice: Notice) {
        let (text, alert, seconds) = self.host.notice(notice);
        self.flash(&text, alert, seconds);
    }

    fn clear_notice(&mut self) {
        self.state.message = None;
    }

    fn hit(&self, x: f32, y: f32) -> Hit {
        if let Some(frame) = self.state.popover_rect
            && frame.has(x, y)
        {
            return Hit::Popover(
                self.state
                    .hits
                    .iter()
                    .find(|(rect, _)| rect.has(x, y))
                    .map(|(_, hit)| hit.clone()),
            );
        }
        if let Some((_, tab, board)) = self.state.tabs.iter().find(|(rect, _, _)| rect.has(x, y)) {
            return Hit::Tab(tab.clone(), board.clone());
        }
        if self.state.action_rect.is_some_and(|rect| rect.has(x, y)) {
            return Hit::Action;
        }
        self.card_at(x, y).map_or(Hit::Nothing, Hit::Card)
    }

    fn card_at(&self, x: f32, y: f32) -> Option<usize> {
        Strip::card_at(self, x, y)
    }

    fn board_tab_at(&self, x: f32, y: f32) -> Option<String> {
        self.state
            .tabs
            .iter()
            .find(|(rect, _, board)| board.is_some() && rect.has(x, y))
            .and_then(|(_, _, board)| board.clone())
    }

    fn tabs_on_screen(&self) -> Vec<([i32; 4], Tab, Option<String>)> {
        self.state
            .tabs
            .iter()
            .map(|(rect, tab, board)| (self.on_screen(rect), tab.clone(), board.clone()))
            .collect()
    }

    fn cards_on_screen(&self) -> Vec<[i32; 4]> {
        self.state
            .card_rects
            .iter()
            .map(|rect| self.on_screen(rect))
            .collect()
    }

    fn double_click(&self) -> Duration {
        Duration::from_millis(rightkit_win_ui::event::double_click_ms())
    }

    fn drag_threshold(&self) -> f32 {
        self.spec.drag_distance * layout::scale(self.state.dpi)
    }

    fn capture_pointer(&mut self) {
        // SAFETY: takes the mouse for this thread's own window until the button is let go.
        unsafe { SetCapture(self.window.hwnd()) };
    }

    fn release_pointer(&mut self) {
        // SAFETY: lets go of the capture taken for the drag.
        unsafe {
            quiet(ReleaseCapture());
        };
    }
}

fn toggle() {
    let was_open = with_strip(|strip| strip.shown && !strip.state.closing).unwrap_or(false);
    if was_open {
        with_strip(|strip| strip.close(true, true));
    } else {
        with_strip(|strip| strip.open(None));
    }
}

fn open_path(path: &std::path::Path) {
    if let Ok(scope) = rightkit_child_process::reveal::PathScope::new([path])
        && let Err(error) = rightkit_child_process::reveal::open_folder(path, &scope)
    {
        log(
            "info",
            "clipboard_folder_open_failed",
            &[("error", &error.to_string())],
        );
    }
}

fn run_menu(what: MenuFor, at: (i32, i32)) {
    let Some((entries, commands, hwnd)) = with_strip(|strip| {
        strip.in_menu = true;
        let (entries, commands) = strip.menu(&what);
        (entries, commands, strip.window.hwnd())
    }) else {
        return;
    };
    let chosen = menu::track(&entries, hwnd, at);
    let command = (chosen as usize)
        .checked_sub(1)
        .and_then(|n| commands.get(n).copied());
    with_strip(|strip| {
        strip.in_menu = false;
        if let Some(command) = command {
            strip.menu_command(&what, command);
        }
        if strip.shown {
            strip.draw();
        }
    });
}

fn carry_out(action: Do) {
    match action {
        Do::Nothing => {}
        Do::Redraw => {
            with_strip(|strip| {
                if strip.shown {
                    strip.draw();
                }
            });
        }
        Do::Menu(what, at) => run_menu(what, at),
        Do::Drag(index) => {
            let Some(Some((carried, id))) = with_strip(|strip| strip.begin_drag(index)) else {
                return;
            };
            let outcome = drag::run(carried);
            with_strip(|strip| {
                strip.end_drag(outcome, &id, index);
                if strip.shown {
                    strip.draw();
                }
            });
        }
    }
}

fn modifier(key: VIRTUAL_KEY) -> bool {
    // SAFETY: a plain query of the key's state.
    let state = unsafe { GetKeyState(i32::from(key.0)) };
    state < 0
}

/// Clears a window's repaint request. A change of capture affinity on a hidden window leaves a request
/// that `ValidateRect` does not clear: Windows then sends WM_PAINT without end and no timer runs.
fn painted(hwnd: HWND) {
    let mut paint = PAINTSTRUCT::default();
    // SAFETY: called for WM_PAINT on this thread's own window; `paint` is live for both calls.
    unsafe {
        BeginPaint(hwnd, &mut paint);
        let _always_true = EndPaint(hwnd, &paint);
    }
}

extern "system" fn preview_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            painted(hwnd);
            LRESULT(0)
        }
        // SAFETY: default processing of the unchanged message.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

extern "system" fn strip_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let vk = wparam.0 as u32;
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    match message {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            painted(hwnd);
            return LRESULT(0);
        }
        WM_ACTIVATE if wparam.0 & 0xFFFF == 0 => {
            let handled = with_strip(|strip| {
                if !strip.in_menu && !strip.state.browse.dragging {
                    strip.close(false, false);
                }
            });
            // Windows sends this in the middle of the strip's own calls, while the strip is
            // borrowed. Dropped, it would leave the strip open over the app that took the front.
            if handled.is_none() {
                // SAFETY: posts a private message without pointers to this thread's own window.
                best_effort("PostMessageW", unsafe {
                    PostMessageW(Some(hwnd), WM_FRONT_LOST, WPARAM(0), LPARAM(0))
                });
            }
            return LRESULT(0);
        }
        WM_FRONT_LOST => {
            // SAFETY: a plain query of the foreground window.
            let front = unsafe { GetForegroundWindow() } == hwnd;
            with_strip(|strip| {
                if !front && !strip.state.closing && !strip.in_menu && !strip.state.browse.dragging
                {
                    strip.close(false, false);
                }
            });
            return LRESULT(0);
        }
        WM_WTSSESSION_CHANGE if wparam.0 == WTS_SESSION_LOCK => {
            with_strip(|strip| strip.close(false, false));
            return LRESULT(0);
        }
        WM_CLOSE => {
            with_strip(|strip| strip.close(false, true));
            return LRESULT(0);
        }
        WM_CHAR => {
            if let Some(c) = char::from_u32(vk) {
                let action = with_strip(|strip| strip.typed(c));
                carry_out(action.unwrap_or(Do::Nothing));
            }
            return LRESULT(0);
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let (ctrl, shift) = (modifier(VK_CONTROL), modifier(VK_SHIFT));
            let alt = message == WM_SYSKEYDOWN || modifier(VK_MENU);
            let action = with_strip(|strip| strip.key(Key::from_vk(vk), ctrl, shift, alt));
            carry_out(action.unwrap_or(Do::Nothing));
            return LRESULT(0);
        }
        WM_SYSCHAR => return LRESULT(0),
        WM_LBUTTONDOWN => {
            let action = with_strip(|strip| {
                let (x, y) = strip.local(x, y);
                strip.press(x, y, modifier(VK_CONTROL) || modifier(VK_SHIFT))
            });
            carry_out(action.unwrap_or(Do::Nothing));
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let action = with_strip(|strip| {
                let (x, y) = strip.local(x, y);
                strip.released(x, y)
            });
            carry_out(action.unwrap_or(Do::Nothing));
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            let mut screen = POINT::default();
            // SAFETY: `screen` is a live, writable POINT for the call.
            best_effort("GetCursorPos", unsafe { GetCursorPos(&mut screen) });
            let action = with_strip(|strip| {
                let (x, y) = strip.local(x, y);
                strip.right_click(x, y, (screen.x, screen.y))
            });
            carry_out(action.unwrap_or(Do::Nothing));
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let down = wparam.0 & MK_LBUTTON != 0;
            let action = with_strip(|strip| {
                let (x, y) = strip.local(x, y);
                strip.moved(x, y, down)
            });
            carry_out(action.unwrap_or(Do::Nothing));
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            let mut at = POINT {
                x: x as i32,
                y: y as i32,
            };
            // SAFETY: `at` is a live, writable POINT; `hwnd` is the window this procedure serves.
            let _converted =
                unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut at) };
            let action = with_strip(|strip| {
                let (x, y) = strip.local(at.x as f32, at.y as f32);
                strip.wheel(x, y, i32::from(delta))
            });
            carry_out(action.unwrap_or(Do::Nothing));
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == ANIM_TIMER => {
            with_strip(Strip::animate);
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == CLOCK_TIMER => {
            with_strip(|strip| {
                if strip.shown {
                    strip.draw();
                }
            });
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == TOAST_TIMER => {
            with_strip(|strip| {
                // SAFETY: a timer on the strip's own window; KillTimer fails harmlessly if it is not set.
                quiet(unsafe { KillTimer(Some(strip.window.hwnd()), TOAST_TIMER) });
                if strip.shown {
                    strip.relayout();
                    strip.draw();
                }
            });
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: default processing of the unchanged message.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn thread_main(spec: StripSpec, host: fn() -> Option<Box<dyn StripHost>>) {
    SPEC.set(Some(spec));
    // SAFETY: a plain query of this module's handle.
    let Some(instance) = unsafe { GetModuleHandleW(None) }.ok().map(HINSTANCE::from) else {
        return;
    };
    let _class = match ClassGuard::register(spec.class, Some(strip_proc), instance) {
        Ok(class) => class,
        Err(error) => {
            win32_error("RegisterClassW", &error, "clipboard_strip");
            return;
        }
    };
    let _preview_class =
        match ClassGuard::register(spec.preview_class, Some(preview_proc), instance) {
            Ok(class) => class,
            Err(error) => {
                win32_error("RegisterClassW", &error, "clipboard_preview");
                return;
            }
        };
    let window = match OwnedWindow::overlay(
        spec.class,
        spec.title,
        (0, 0, 0, 0),
        rightkit_overlay::OverlayStyle::KEYBOARD,
        instance,
    ) {
        Ok(window) => window,
        Err(error) => {
            win32_error("CreateWindowExW", &error, "clipboard_strip");
            return;
        }
    };
    let preview_window = match OwnedWindow::overlay(
        spec.preview_class,
        spec.preview_title,
        (0, 0, 0, 0),
        rightkit_overlay::OverlayStyle::CLICK_THROUGH,
        instance,
    ) {
        Ok(window) => window,
        Err(error) => {
            win32_error("CreateWindowExW", &error, "clipboard_preview");
            return;
        }
    };
    // SAFETY: calls on this thread's own windows.
    unsafe {
        best_effort(
            "SetWindowDisplayAffinity",
            SetWindowDisplayAffinity(window.hwnd(), capture_affinity(&spec)),
        );
        best_effort(
            "SetWindowDisplayAffinity",
            SetWindowDisplayAffinity(preview_window.hwnd(), capture_affinity(&spec)),
        );
        best_effort(
            "WTSRegisterSessionNotification",
            WTSRegisterSessionNotification(window.hwnd(), NOTIFY_FOR_THIS_SESSION),
        );
    }
    let Some(host) = host() else {
        return;
    };
    rightkit_clipboard_history::img::init_com();
    STRIP.with(|cell| {
        *cell.borrow_mut() = Some(Strip::blank(window, preview_window, spec, host));
    });
    let mut message = MSG::default();
    // SAFETY: `message` is a live MSG; the call only creates this thread's message queue.
    let _had_message = unsafe { PeekMessageW(&mut message, None, WM_USER, WM_USER, PM_NOREMOVE) };
    // SAFETY: a plain query of the calling thread's id.
    THREAD_ID.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
    with_strip(Strip::sync_hotkey);
    // SAFETY: `message` is a live MSG owned by this loop.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        if message.hwnd.0.is_null() {
            match message.message {
                WM_SYNC => {
                    with_strip(Strip::sync_hotkey);
                }
                WM_TOGGLE => toggle(),
                WM_OPEN_AT => {
                    let pick = PICK.lock().unwrap_or_else(PoisonError::into_inner).take();
                    with_strip(|strip| strip.open(pick));
                }
                _ => {}
            }
        } else {
            // SAFETY: `message` was just filled by GetMessageW and outlives both calls.
            unsafe {
                let _translated = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
    THREAD_ID.store(0, Ordering::Relaxed);
    STRIP.with(|cell| drop(cell.borrow_mut().take()));
}
