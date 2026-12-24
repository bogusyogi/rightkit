//! What the pointer does on the docked windows: hover with its grace, the handle and its caption,
//! the minimise button's preview and commit, presses, carrying a notch to another edge, drops, the
//! dots of a paste burst, and the window procedures that feed it all.
//!
//! Its state is held in the [`Dock`](crate::dock::Dock); the application supplies the switches
//! and what a click, a drop and a move do through [`PointerHost`].

use crate::card_window::{self, is_anchor, lparam_point};
use crate::dock::{self, DockHost, DockSettings};
use crate::layout::{self, Edge, Handle};
use crate::monitors;
use crate::motion;
use crate::panels::Bounds;
use crate::render;
use rightkit_overlay::OverlayStyle;
use rightkit_win_ui::dropped;
use rightkit_win_ui::raii::{OwnedWindow, hwnd_from_key, hwnd_key};
use rightkit_win_ui::surface::present;
use rightkit_win_ui::timer;
use std::mem::size_of;
use std::path::PathBuf;
use std::time::Instant;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent, VK_CONTROL, VK_MENU,
};
use windows::Win32::UI::WindowsAndMessaging::*;

/// The gap between the bulb and its caption.
const CAPTION_GAP: f32 = 10.0;
const MSG_MOUSELEAVE: u32 = 0x02A3;

/// The application's answers to the pointer.
pub trait PointerHost {
    /// The caption's window title and words.
    const CAPTION_TITLE: &'static str;
    const CAPTION_TEXT: &'static str;
    /// The controller's timers for the caption and the minimise button, and how long the
    /// pointer dwells before each acts.
    const CAPTION_TIMER: usize;
    const CAPTION_DWELL_MS: u32;
    const MINI_TIMER: usize;
    const MINI_DWELL_MS: u32;
    /// What a click on the handle opens.
    const HANDLE_SECTION: &'static str;

    /// The handle at the notch's end is in use.
    fn shows_handle(&self) -> bool;
    /// Alt and a press carry the notch.
    fn option_drag(&self) -> bool;
    /// What a click on the body, off every cell, opens.
    fn body_section(&self) -> &'static str;
    /// Opens the application's `section`.
    fn open(&self, section: &'static str);
    /// Files were dropped on the anchor cell.
    fn files_dropped(&self, paths: Vec<PathBuf>);
    /// Whether a paste burst is under way, and how many dots it shows.
    fn burst_active(&self) -> bool;
    fn burst_count(&self) -> usize;
    /// The pointer is on a dot, or left them.
    fn burst_hover(&self, dot: Option<usize>);
    /// A click on a dot; `add` with Ctrl or Alt held.
    fn burst_click(&self, dot: usize, add: bool);
    fn burst_dismiss(&self);
    /// The user minimised or restored the notch.
    fn keep_minimised(&self, on: bool);
    /// Where each display's notch stands after that, to be saved.
    fn save_places(&self, places: Vec<(String, u16)>);
    /// A notch was carried to a new place.
    fn moved(&self, monitor: &str, along: u16, edge: Edge);
    /// Answers `WM_GETOBJECT` of a panel window.
    fn get_object(
        &self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT>;
}

pub(crate) struct Drag {
    pub(crate) panel: isize,
    pub(crate) id: String,
    pub(crate) grab: i32,
    pub(crate) edge: Edge,
    pub(crate) folded: bool,
    pub(crate) dpi: u32,
    pub(crate) monitor: Bounds,
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) moved: bool,
}

pub(crate) struct Preview {
    pub(crate) alongs: Vec<(String, u16)>,
}

/// The hover, the presses and a drag.
pub(crate) struct Interaction {
    pub(crate) hover: Option<(isize, usize)>,
    pub(crate) tracking: Option<isize>,
    pub(crate) press: Option<(isize, usize)>,
    pub(crate) handle: Option<(isize, Handle)>,
    pub(crate) press_orb: Option<isize>,
    pub(crate) press_from: Option<POINT>,
    pub(crate) mini: Option<(isize, Handle)>,
    pub(crate) band: bool,
    pub(crate) press_mini: Option<isize>,
    pub(crate) preview: Option<Preview>,
    pub(crate) press_body: Option<isize>,
    pub(crate) pressed: Option<(isize, render::Press)>,
    pub(crate) drag: Option<Drag>,
    caption: Option<OwnedWindow>,
}

impl Interaction {
    pub(crate) const fn new() -> Self {
        Self {
            hover: None,
            tracking: None,
            press: None,
            handle: None,
            press_orb: None,
            press_from: None,
            mini: None,
            band: false,
            press_mini: None,
            preview: None,
            press_body: None,
            pressed: None,
            drag: None,
            caption: None,
        }
    }
}

impl Default for Interaction {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BurstHit {
    Dot(usize),
    Dismiss,
}

fn cell_under<H: DockHost>(host: &H, key: isize, x: i32, y: i32) -> Option<usize> {
    host.state(|dock, _| {
        let panel = dock.panels.iter().find(|p| p.window.key() == key)?;
        if panel.slot.folded {
            return None;
        }
        layout::cell_at_for(panel.slot.edge, x, y, panel.slot.dpi)
    })
}

fn handle_under<H: DockHost>(host: &H, key: isize, x: i32, y: i32) -> Option<Handle> {
    if !host.shows_handle() {
        return None;
    }
    host.state(|dock, _| {
        let panel = dock.panels.iter().find(|p| p.window.key() == key)?;
        if panel.slot.folded {
            return None;
        }
        layout::handle_at(panel.slot.edge, x, y, panel.slot.dpi)
    })
}

fn arm_leave<H: DockHost>(host: &H, hwnd: HWND) {
    let key = hwnd_key(hwnd);
    {
        let armed = host.state(|dock, _| {
            if dock.ui.tracking == Some(key) {
                return true;
            }
            dock.ui.tracking = Some(key);
            false
        });
        if armed {
            return;
        }
    }
    let mut request = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    // SAFETY: `request` is a live TRACKMOUSEEVENT with `cbSize` set, as the call requires.
    if unsafe { TrackMouseEvent(&mut request) }.is_err() {
        host.state(|dock, _| dock.ui.tracking = None);
    }
}

fn clear_hover<H: DockHost>(host: &H, key: isize) {
    let was_hovering = host.state(|dock, _| {
        if dock.card.menu.is_some() || dock.ui.drag.is_some() {
            false
        } else if dock.ui.hover.is_some_and(|h| h.0 == key) {
            dock.ui.hover = None;
            dock.ui.band = false;
            true
        } else {
            false
        }
    });
    if was_hovering {
        card_window::sync(host);
    }
}

fn hover_grace_tick<H: DockHost>(host: &H) {
    if let Some(controller) = host.controller() {
        timer::kill(controller, H::HOVER_TIMER);
    }
    let left = host.state(|dock, _| match dock.ui.hover {
        Some((key, _)) if !dock.card.hover && dock.ui.tracking != Some(key) => Some(key),
        _ => None,
    });
    let Some(key) = left else {
        return;
    };
    clear_hover(host, key);
}

fn on_mouse_move<H: DockHost>(host: &H, hwnd: HWND, x: i32, y: i32) {
    let key = hwnd_key(hwnd);
    if host.state(|dock, _| dock.ui.drag.as_ref().is_some_and(|d| d.panel == key)) {
        drag_to(host, hwnd);
        return;
    }
    let press_from = host.state(|dock, _| {
        dock.ui
            .press_orb
            .filter(|k| *k == key)
            .and(dock.ui.press_from)
    });
    if let Some(from) = press_from {
        let mut cursor = POINT::default();
        let dpi = host.state(|dock, _| dock.dpi_of(key)).unwrap_or(96);
        // SAFETY: `cursor` is a live local POINT that the call writes.
        let moved = unsafe { GetCursorPos(&mut cursor) }.is_ok()
            && ((cursor.x - from.x) as f32).hypot((cursor.y - from.y) as f32)
                >= 3.0 * layout::scale(dpi);
        if moved {
            begin_drag(host, hwnd, Some(from));
            drag_to(host, hwnd);
            return;
        }
    }
    arm_leave(host, hwnd);
    if host.state(|dock, _| {
        dock.panels
            .iter()
            .any(|p| p.window.key() == key && p.slot.folded)
    }) {
        dock::set_folded(host, key, false);
        return;
    }
    let mut dirty = false;
    let on_mini = update_mini(host, key, x, y, &mut dirty);
    let on_handle = update_handle(host, key, x, y, &mut dirty);
    if dirty {
        dock::redraw(host, key, &host.read());
    }
    if on_handle || on_mini {
        return;
    }
    if host.burst_active() {
        let dot = match burst_under(host, key, x, y) {
            Some(BurstHit::Dot(index)) => Some(index),
            _ => None,
        };
        host.burst_hover(dot);
    }
    match cell_under(host, key, x, y) {
        Some(cell) => {
            let on_band = over_warning_band(host, key, x, y, cell);
            let changed = host.state(|dock, _| {
                if dock.card.menu.is_some() {
                    false
                } else {
                    let moved = dock.ui.hover != Some((key, cell)) || dock.ui.band != on_band;
                    dock.ui.hover = Some((key, cell));
                    dock.ui.band = on_band;
                    moved
                }
            });
            if changed {
                host.stalls().hover_started();
                card_window::sync(host);
            }
        }
        None => clear_hover(host, key),
    }
}

fn burst_under<H: DockHost>(host: &H, key: isize, x: i32, y: i32) -> Option<BurstHit> {
    let count = host.burst_count();
    if count == 0 {
        return None;
    }
    let send_cell = layout::anchor_cell()?;
    let (edge, dpi) = host.state(|dock, _| {
        let panel = dock.panels.iter().find(|p| p.window.key() == key)?;
        if panel.slot.folded {
            return None;
        }
        Some((panel.slot.edge, panel.slot.dpi))
    })?;
    let centre = layout::ring_center(edge, send_cell, dpi);
    let s = layout::scale(dpi);
    let at = (x as f32, y as f32);
    if render::burst_dismiss_at(centre, s, count, at) {
        return Some(BurstHit::Dismiss);
    }
    render::burst_dot_at(centre, s, count, at).map(BurstHit::Dot)
}

fn burst_press<H: DockHost>(host: &H, key: isize, x: i32, y: i32) -> bool {
    match burst_under(host, key, x, y) {
        Some(BurstHit::Dot(index)) => {
            // SAFETY: the call takes only a virtual-key code and reads the key state; no pointers.
            let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
            host.burst_click(index, ctrl || alt_down());
            true
        }
        Some(BurstHit::Dismiss) => {
            host.burst_dismiss();
            true
        }
        None => false,
    }
}

fn over_warning_band<H: DockHost>(host: &H, key: isize, x: i32, y: i32, cell: usize) -> bool {
    if !layout::minimised() || layout::warning_line().is_none() || !is_anchor(cell) {
        return false;
    }
    let found = host.state(|dock, _| {
        dock.panels
            .iter()
            .find(|p| p.window.key() == key)
            .map(|p| (p.slot.edge, p.slot.dpi))
    });
    let Some((edge, dpi)) = found else {
        return false;
    };
    let (cx, cy) = layout::ring_center(edge, cell, dpi);
    let reach = (layout::RING / 2.0 - layout::TRACK_STROKE) * layout::scale(dpi);
    (x as f32 - cx).hypot(y as f32 - cy) <= reach
}

fn update_handle<H: DockHost>(host: &H, key: isize, x: i32, y: i32, dirty: &mut bool) -> bool {
    if host.state(|dock, _| dock.card.menu.is_some()) {
        return false;
    }
    let now = handle_under(host, key, x, y);
    let changed = host.state(|dock, _| {
        let before = dock.ui.handle.filter(|h| h.0 == key).map(|h| h.1);
        if before != now {
            dock.ui.handle = now.map(|part| (key, part));
        }
        before != now
    });
    let on_bulb = now == Some(Handle::Bulb);
    if changed {
        *dirty = true;
        if on_bulb {
            clear_hover(host, key);
            arm_caption(host, true);
        } else {
            arm_caption(host, false);
        }
    }
    on_bulb
}

fn mini_under<H: DockHost>(host: &H, key: isize, x: i32, y: i32) -> Option<Handle> {
    host.state(|dock, _| {
        let panel = dock.panels.iter().find(|p| p.window.key() == key)?;
        if panel.slot.folded {
            return None;
        }
        layout::mini_at(panel.slot.edge, x, y, panel.slot.dpi)
    })
}

fn pointer_on_mini_button<H: DockHost>(host: &H, hwnd: HWND) -> bool {
    let mut cursor = POINT::default();
    let mut rect = RECT::default();
    // SAFETY: `cursor` and `rect` are live local values that the two calls write; a window handle that has
    // gone makes GetWindowRect return an error.
    unsafe { GetCursorPos(&mut cursor) }.is_ok()
        && unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
        && mini_under(
            host,
            hwnd_key(hwnd),
            cursor.x - rect.left,
            cursor.y - rect.top,
        ) == Some(Handle::Bulb)
}

fn update_mini<H: DockHost>(host: &H, key: isize, x: i32, y: i32, dirty: &mut bool) -> bool {
    if host.state(|dock, _| dock.card.menu.is_some()) {
        return false;
    }
    let now = mini_under(host, key, x, y);
    let (changed, before) = host.state(|dock, _| {
        let before = dock.ui.mini.filter(|m| m.0 == key).map(|m| m.1);
        if before != now {
            dock.ui.mini = now.map(|part| (key, part));
        }
        (before != now, before)
    });
    let on_button = now == Some(Handle::Bulb);
    if changed {
        if on_button {
            clear_hover(host, key);
            arm_mini_dwell(host, true);
        } else {
            arm_mini_dwell(host, false);
            if before == Some(Handle::Bulb) {
                end_preview(host);
            }
        }
        *dirty = true;
    }
    on_button
}

fn arm_mini_dwell<H: DockHost>(host: &H, on: bool) {
    if let Some(controller) = host.controller() {
        if on {
            timer::set(controller, H::MINI_TIMER, H::MINI_DWELL_MS);
        } else {
            timer::kill(controller, H::MINI_TIMER);
        }
    }
}

fn mini_dwell<H: DockHost>(host: &H) {
    arm_mini_dwell(host, false);
    let on_button = host.state(|dock, _| {
        !(dock.shutting_down
            || dock.ui.drag.is_some()
            || dock.card.menu.is_some()
            || dock.ui.preview.is_some())
            && dock.ui.mini.is_some_and(|m| m.1 == Handle::Bulb)
    });
    if !on_button {
        return;
    }
    host.state(|dock, _| {
        let alongs = dock
            .panels
            .iter()
            .map(|p| (p.id.clone(), p.slot.along))
            .collect();
        dock.ui.preview = Some(Preview { alongs });
    });
    dock::apply_minimised(host, !layout::minimised());
}

fn end_preview<H: DockHost>(host: &H) {
    let Some(preview) = host.state(|dock, _| dock.ui.preview.take()) else {
        return;
    };
    let committed =
        host.state(|_, settings| settings.minimise_wanted()) && layout::minimise_available();
    dock::apply_minimised(host, committed);
    host.state(|dock, _| {
        for (id, along) in preview.alongs {
            if let Some(panel) = dock.panels.iter_mut().find(|p| p.id == id) {
                panel.slot.along = along;
            }
        }
    });
}

fn commit_minimise<H: DockHost>(host: &H) {
    arm_mini_dwell(host, false);
    let (wanted, previewing) = host.state(|dock, settings| {
        let previewing = dock.ui.preview.take().is_some();
        (settings.minimise_wanted(), previewing)
    });
    let target = if previewing {
        layout::minimised()
    } else {
        !wanted
    };
    host.keep_minimised(target);
    if !previewing || layout::minimised() != target {
        dock::apply_minimised(host, target);
    }
    let places: Vec<(String, u16)> = host.state(|dock, _| {
        dock.panels
            .iter()
            .map(|p| (p.id.clone(), p.slot.along))
            .collect()
    });
    host.save_places(places);
    (H::LOG)(
        "info",
        "notch_minimised",
        &[("on", if target { "true" } else { "false" })],
    );
}

fn arm_caption<H: DockHost>(host: &H, on: bool) {
    if let Some(controller) = host.controller() {
        if on {
            timer::set(controller, H::CAPTION_TIMER, H::CAPTION_DWELL_MS);
        } else {
            timer::kill(controller, H::CAPTION_TIMER);
        }
    }
    if !on {
        let caption = host.state(|dock, _| dock.ui.caption.as_ref().map(OwnedWindow::key));
        if let Some(key) = caption {
            dock::hide_or_show::<H>(hwnd_from_key(key), true, "arm_caption");
        }
    }
}

fn show_caption<H: DockHost>(host: &H) {
    if let Some(controller) = host.controller() {
        timer::kill(controller, H::CAPTION_TIMER);
    }
    let target = host.state(|dock, _| {
        if dock.shutting_down || dock.ui.drag.is_some() || dock.card.menu.is_some() {
            return None;
        }
        let Some((key, Handle::Bulb)) = dock.ui.handle else {
            return None;
        };
        dock.panels
            .iter()
            .find(|p| p.window.key() == key)
            .map(|p| (key, p.slot.dpi, p.slot.edge))
    });
    let Some((key, dpi, edge)) = target else {
        return;
    };
    let mut rect = RECT::default();
    // SAFETY: `rect` is a live local RECT that the call writes; a window handle that has gone makes it return an error.
    if unsafe { GetWindowRect(hwnd_from_key(key), &mut rect) }.is_err() {
        return;
    }
    let Some(canvas) = host.with_text(|text| render::render_caption(H::CAPTION_TEXT, dpi, text))
    else {
        return;
    };
    let Some(window) = ensure_caption(host) else {
        return;
    };
    let s = layout::scale(dpi);
    let (bx, by) = layout::bulb_center(edge, dpi);
    let (cx, cy) = (rect.left as f32 + bx, rect.top as f32 + by);
    let reach = (layout::BULB_OUT_RADIUS + CAPTION_GAP) * s;
    let (w, h) = (canvas.width as f32, canvas.height as f32);
    let (x, y) = match edge {
        Edge::Right => (cx - reach - w, cy - h / 2.0),
        Edge::Left => (cx + reach, cy - h / 2.0),
        Edge::Bottom => (cx - w / 2.0, cy - reach - h),
        Edge::Top => (cx - w / 2.0, cy + reach),
    };
    let hwnd = hwnd_from_key(window);
    if present(hwnd, &canvas, Some((x.round() as i32, y.round() as i32))).is_ok() {
        dock::hide_or_show::<H>(hwnd, false, "show_caption");
    }
}

fn ensure_caption<H: DockHost>(host: &H) -> Option<isize> {
    let existing = host.state(|dock, _| dock.ui.caption.as_ref().map(OwnedWindow::key));
    if existing.is_some() {
        return existing;
    }
    if host.state(|dock, _| dock.shutting_down) {
        return None;
    }
    // SAFETY: GetModuleHandleW(None) takes no pointer (a null name asks for this executable) and returns its module handle.
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.ok()?.into();
    let window = match OwnedWindow::overlay(
        H::CARD_CLASS,
        H::CAPTION_TITLE,
        (0, 0, 1, 1),
        OverlayStyle::CLICK_THROUGH,
        instance,
    ) {
        Ok(window) => window,
        Err(error) => {
            (H::WIN32_ERROR)("CreateCaption", &error, "caption");
            return None;
        }
    };
    let key = window.key();
    host.state(|dock, _| dock.ui.caption = Some(window));
    Some(key)
}

fn on_mouse_leave<H: DockHost>(host: &H, hwnd: HWND) {
    let key = hwnd_key(hwnd);
    if host.state(|dock, _| dock.just_resized()) && pointer_on_mini_button(host, hwnd) {
        host.state(|dock, _| dock.ui.tracking = None);
        arm_leave(host, hwnd);
        return;
    }
    if host.state(|dock, _| dock.ui.drag.is_none()) {
        clear_pressed_part(host);
    }
    if host.burst_active() {
        host.burst_hover(None);
    }
    let handle_was_out = host.state(|dock, _| {
        if dock.ui.tracking == Some(key) {
            dock.ui.tracking = None;
        }
        let out = dock.ui.handle.is_some_and(|h| h.0 == key);
        if out {
            dock.ui.handle = None;
        }
        out
    });
    if handle_was_out {
        arm_caption(host, false);
    }
    let (pressing_mini, mini_was_out) = host.state(|dock, _| {
        if dock.ui.press_mini.is_some() {
            return (true, false);
        }
        let out = dock.ui.mini.is_some_and(|m| m.0 == key);
        if out {
            dock.ui.mini = None;
        }
        (false, out)
    });
    if pressing_mini {
        clear_hover(host, key);
        return;
    }
    if mini_was_out {
        arm_mini_dwell(host, false);
        end_preview(host);
    }
    if handle_was_out || mini_was_out {
        dock::redraw(host, key, &host.read());
    }
    let hovered = host.state(|dock, _| dock.ui.hover.filter(|h| h.0 == key).map(|h| h.1));
    let over_card_cell = hovered
        .and_then(layout::cell_at)
        .is_some_and(|cell| host.takes_pointer(cell));
    if over_card_cell {
        card_window::arm_hover_grace(host);
    } else {
        clear_hover(host, key);
    }
}

fn on_lbutton_down<H: DockHost>(host: &H, hwnd: HWND, x: i32, y: i32) {
    let key = hwnd_key(hwnd);
    if burst_press(host, key, x, y) {
        return;
    }
    if alt_down() && host.option_drag() {
        begin_drag(host, hwnd, None);
        return;
    }
    if mini_under(host, key, x, y) == Some(Handle::Bulb) {
        arm_mini_dwell(host, false);
        host.state(|dock, _| dock.ui.press_mini = Some(key));
        // SAFETY: the call takes at most a window handle of this process and no pointers; a handle that has gone makes it
        // return a null handle.
        let _ = unsafe { SetCapture(hwnd) };
        return;
    }
    match handle_under(host, key, x, y) {
        Some(Handle::Bulb) => {
            let mut cursor = POINT::default();
            // SAFETY: `cursor` is a live local POINT that the call writes.
            let from = unsafe { GetCursorPos(&mut cursor) }.ok().map(|()| cursor);
            host.state(|dock, _| {
                dock.ui.press_orb = Some(key);
                dock.ui.press_from = from;
            });
            // SAFETY: the call takes at most a window handle of this process and no pointers; a handle that has gone makes it
            // return a null handle.
            let _ = unsafe { SetCapture(hwnd) };
        }
        Some(Handle::Zone) | None => {
            if let Some(cell) = cell_under(host, key, x, y) {
                host.state(|dock, _| dock.ui.press = Some((key, cell)));
                set_pressed_part(host, key, Some(render::Press::Cell(cell)));
            } else {
                host.state(|dock, _| dock.ui.press_body = Some(key));
            }
        }
    }
}

fn set_pressed_part<H: DockHost>(host: &H, key: isize, part: Option<render::Press>) {
    let same = host.state(|dock, _| {
        let now = part.map(|part| (key, part));
        std::mem::replace(&mut dock.ui.pressed, now) == now
    });
    if same {
        return;
    }
    dock::redraw(host, key, &host.read());
}

fn clear_pressed_part<H: DockHost>(host: &H) {
    let key = host.state(|dock, _| dock.ui.pressed.map(|p| p.0));
    if let Some(key) = key {
        set_pressed_part(host, key, None);
    }
}

fn on_lbutton_up<H: DockHost>(host: &H, hwnd: HWND, x: i32, y: i32) {
    let key = hwnd_key(hwnd);
    clear_pressed_part(host);
    let (drag, press, press_orb, press_body) = host.state(|dock, _| {
        (
            dock.ui.drag.take(),
            dock.ui.press.take(),
            dock.ui.press_orb.take(),
            dock.ui.press_body.take(),
        )
    });
    if let Some(drag) = drag {
        release_capture();
        finish_drag(host, drag);
        return;
    }
    if host.state(|dock, _| dock.ui.press_mini.take()) == Some(key) {
        release_capture();
        if mini_under(host, key, x, y) == Some(Handle::Bulb) {
            commit_minimise(host);
        }
        return;
    }
    if press_orb == Some(key) {
        host.state(|dock, _| dock.ui.press_from = None);
        release_capture();
        if handle_under(host, key, x, y) == Some(Handle::Bulb) {
            if motion::dip(key) {
                dock::run_motion(host);
            }
            host.open(H::HANDLE_SECTION);
        }
        return;
    }
    if press_body == Some(key) && cell_under(host, key, x, y).is_none() {
        host.open(host.body_section());
        return;
    }
    let Some((press_key, press_cell)) = press else {
        return;
    };
    if press_key == key && cell_under(host, key, x, y) == Some(press_cell) {
        let Some(cell) = layout::cell_at(press_cell) else {
            return;
        };
        host.open(cell.section());
    }
}

fn on_capture_lost<H: DockHost>(host: &H) {
    clear_pressed_part(host);
    host.state(|dock, _| {
        dock.ui.press_orb = None;
        dock.ui.press_from = None;
        dock.ui.press_body = None;
        dock.ui.press_mini = None;
    });
    let drag = host.state(|dock, _| dock.ui.drag.take());
    if let Some(drag) = drag {
        finish_drag(host, drag);
    }
}

fn begin_drag<H: DockHost>(host: &H, hwnd: HWND, from: Option<POINT>) {
    arm_caption(host, false);
    let key = hwnd_key(hwnd);
    let mut cursor = POINT::default();
    let mut rect = RECT::default();
    // SAFETY: `cursor` and `rect` are live local values that the two calls write; a window handle that has
    // gone makes GetWindowRect return an error.
    if unsafe { GetCursorPos(&mut cursor) }.is_err()
        // SAFETY: as above.
        || unsafe { GetWindowRect(hwnd, &mut rect) }.is_err()
    {
        return;
    }
    let cursor = from.unwrap_or(cursor);
    let drag = host.state(|dock, _| {
        let panel = dock.panels.iter().find(|p| p.window.key() == key)?;
        let edge = panel.slot.edge;
        Some(Drag {
            panel: key,
            id: panel.id.clone(),
            grab: if edge.is_vertical() {
                cursor.y - rect.top
            } else {
                cursor.x - rect.left
            },
            edge,
            folded: panel.slot.folded,
            dpi: panel.slot.dpi,
            monitor: monitors::work_area(panel.bounds),
            left: rect.left,
            top: rect.top,
            moved: false,
        })
    });
    let Some(drag) = drag else {
        return;
    };
    host.state(|dock, _| {
        dock.ui.hover = None;
        dock.ui.press = None;
        dock.ui.press_orb = None;
        dock.ui.press_from = None;
    });
    dock::redraw(host, key, &host.read());
    card_window::hide(host);
    host.state(|dock, _| dock.ui.drag = Some(drag));
    // SAFETY: the call takes at most a window handle of this process and no pointers; a handle that has gone makes it
    // return a null handle.
    if unsafe { GetCapture() } != hwnd {
        // SAFETY: the call takes at most a window handle of this process and no pointers; a handle that has gone makes it
        // return a null handle.
        let _ = unsafe { SetCapture(hwnd) };
    }
    (H::LOG)(
        "info",
        "notch_drag_begin",
        &[("from", if from.is_some() { "bulb" } else { "alt" })],
    );
}

fn drag_to<H: DockHost>(host: &H, hwnd: HWND) {
    let mut cursor = POINT::default();
    // SAFETY: `cursor` is a live local POINT that the call writes.
    if unsafe { GetCursorPos(&mut cursor) }.is_err() {
        return;
    }
    let placed = host.state(|dock, _| {
        let drag = dock.ui.drag.as_mut()?;
        let m = drag.monitor;
        let monitor = (m.left, m.top, m.right, m.bottom);
        let edge = layout::edge_for_cursor(drag.edge, monitor, (cursor.x, cursor.y), drag.dpi);
        let (width, height) = layout::panel_size(edge, drag.folded, drag.dpi);
        let (pointer, length, low, high) = if edge.is_vertical() {
            (cursor.y, height, m.top, m.bottom)
        } else {
            (cursor.x, width, m.left, m.right)
        };
        let wanted = if edge == drag.edge {
            pointer - drag.grab
        } else {
            pointer - length / 2
        };
        let along = wanted.clamp(low, (high - length).max(low));
        let (left, top) = match edge {
            Edge::Top => (along, m.top),
            Edge::Bottom => (along, (m.bottom - height).max(m.top)),
            Edge::Left => (m.left, along),
            Edge::Right => ((m.right - width).max(m.left), along),
        };
        let turned = edge != drag.edge;
        if !turned && left == drag.left && top == drag.top {
            return None;
        }
        drag.edge = edge;
        drag.left = left;
        drag.top = top;
        drag.moved = true;
        Some((left, top, width, height, turned))
    });
    let Some((left, top, width, height, turned)) = placed else {
        return;
    };
    // SAFETY: SetWindowPos is given no pointers, only a window handle of this process, a rectangle by value and flags; a
    // failure comes back as the error handled below.
    let moved = unsafe {
        SetWindowPos(
            hwnd,
            None,
            left,
            top,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
    if let Err(error) = moved {
        (H::WIN32_ERROR)("SetWindowPos", &error, "drag");
        return;
    }
    if turned {
        let key = hwnd_key(hwnd);
        host.state(|dock, _| {
            let edge = dock.ui.drag.as_ref().map(|d| d.edge);
            if let (Some(edge), Some(panel)) =
                (edge, dock.panels.iter_mut().find(|p| p.window.key() == key))
            {
                panel.slot.edge = edge;
                panel.drawn = None;
            }
        });
        dock::redraw(host, key, &host.read());
    }
}

fn finish_drag<H: DockHost>(host: &H, drag: Drag) {
    if !drag.moved {
        (H::LOG)("info", "notch_drag_end", &[("moved", "false")]);
        return;
    }
    (H::LOG)(
        "info",
        "notch_drag_end",
        &[("moved", "true"), ("edge", drag.edge.as_str())],
    );
    let m = drag.monitor;
    let along = layout::along_for_origin(
        drag.edge,
        (m.left, m.top, m.right, m.bottom),
        layout::panel_size(drag.edge, drag.folded, drag.dpi),
        (drag.left, drag.top),
    );
    host.state(|dock, _| {
        if let Some(panel) = dock.panels.iter_mut().find(|p| p.id == drag.id) {
            panel.slot.along = along;
            panel.slot.edge = drag.edge;
        }
    });
    host.moved(&drag.id, along, drag.edge);
}

fn on_drop<H: DockHost>(host: &H, hwnd: HWND, hdrop: WPARAM) {
    let (paths, (x, y)) = dropped::take(hdrop.0 as isize);
    if cell_under(host, hwnd_key(hwnd), x, y).is_some_and(is_anchor) {
        host.files_dropped(paths);
    }
}

fn release_capture() {
    // SAFETY: ReleaseCapture takes no arguments and touches only this thread's capture state.
    let released = unsafe { ReleaseCapture() };
    drop(released);
}

fn alt_down() -> bool {
    // SAFETY: the call takes only a virtual-key code and reads the key state; no pointers.
    let state = unsafe { GetKeyState(VK_MENU.0 as i32) };
    state < 0
}

/// The window procedure of [`DockHost::CLASS`].
pub extern "system" fn panel_proc<H: DockHost>(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let began = Instant::now();
    let result = panel_proc_dispatch(&H::HOST, hwnd, message, wparam, lparam);
    H::HOST
        .stalls()
        .message_done("notch", message, wparam.0, began);
    result
}

fn panel_proc_dispatch<H: DockHost>(
    host: &H,
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Windows calls this window procedure on the thread that owns the window with its own `hwnd`,
    // `message` and parameters, and `hwnd` stays live for the call. The Win32 calls below take that handle,
    // a loaded system cursor or locals of this function; no caller pointer is read, and DefWindowProcW gets
    // the procedure's own arguments back unchanged.
    unsafe {
        match message {
            WM_GETOBJECT => {
                if let Some(result) = host.get_object(hwnd, message, wparam, lparam) {
                    return result;
                }
            }
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_NCHITTEST => return LRESULT(HTCLIENT as isize),
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                if !ValidateRect(Some(hwnd), None).as_bool() {
                    (H::LAST_ERROR)("ValidateRect", "panel_proc_dispatch");
                }
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                host.stalls().pointer_moved();
                let (x, y) = lparam_point(lparam);
                on_mouse_move(host, hwnd, x, y);
                return LRESULT(0);
            }
            MSG_MOUSELEAVE => {
                on_mouse_leave(host, hwnd);
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_point(lparam);
                on_lbutton_down(host, hwnd, x, y);
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_point(lparam);
                on_lbutton_up(host, hwnd, x, y);
                return LRESULT(0);
            }
            WM_CAPTURECHANGED => {
                if lparam.0 != hwnd.0 as isize {
                    on_capture_lost(host);
                }
                return LRESULT(0);
            }
            WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT => {
                let part = host.state(|dock, _| {
                    dock.ui
                        .handle
                        .filter(|h| h.0 == hwnd_key(hwnd))
                        .map(|h| h.1)
                });
                let shape = match part {
                    Some(Handle::Bulb) => Some(IDC_HAND),
                    Some(Handle::Zone) | None => None,
                };
                if let Some(shape) = shape {
                    if let Ok(cursor) = LoadCursorW(None, shape) {
                        SetCursor(Some(cursor));
                    }
                    return LRESULT(1);
                }
            }
            WM_RBUTTONUP => {
                let (x, y) = lparam_point(lparam);
                if burst_under(host, hwnd_key(hwnd), x, y).is_some() {
                    host.burst_dismiss();
                    return LRESULT(0);
                }
                if !alt_down() {
                    card_window::open_menu(host, hwnd);
                }
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                dock::display_changed(host);
                return LRESULT(0);
            }
            WM_DROPFILES => {
                on_drop(host, hwnd, wparam);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}

/// The messages of the controller window that concern the docked windows, the card and the
/// pointer; `None` leaves the message to the caller.
pub fn controller_message<H: DockHost>(
    host: &H,
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
) -> Option<LRESULT> {
    match message {
        WM_TIMER if wparam.0 == H::MENU_TIMER => card_window::menu_tick(host),
        WM_TIMER if wparam.0 == H::NOTICE_TIMER => card_window::sync(host),
        WM_TIMER if wparam.0 == H::ANIM_TIMER => card_window::tick(host),
        WM_TIMER if wparam.0 == H::ACTIVITY_TIMER => dock::activity_tick(host),
        WM_TIMER if wparam.0 == H::MOTION_TIMER => dock::step_motion(host),
        WM_TIMER if wparam.0 == H::CAPTION_TIMER => show_caption(host),
        WM_TIMER if wparam.0 == H::MINI_TIMER => mini_dwell(host),
        WM_TIMER if wparam.0 == H::QUEUE_TIMER => {
            timer::kill(hwnd, H::QUEUE_TIMER);
            card_window::sync(host);
        }
        WM_TIMER if wparam.0 == H::FOLD_TIMER => dock::fold_tick(host),
        WM_TIMER if wparam.0 == H::HOVER_TIMER => hover_grace_tick(host),
        WM_DISPLAYCHANGE | WM_DPICHANGED => dock::display_changed(host),
        WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA.0 as usize => dock::redock(host),
        WM_CLOSE => destroy::<H>(hwnd),
        WM_ENDSESSION if wparam.0 != 0 => destroy::<H>(hwnd),
        WM_DESTROY => {
            timer::kill(hwnd, H::REFRESH_TIMER);
            timer::kill(hwnd, H::MENU_TIMER);
            timer::kill(hwnd, H::HOVER_TIMER);
            timer::kill(hwnd, H::FOLD_TIMER);
            timer::kill(hwnd, H::NOTICE_TIMER);
            timer::kill(hwnd, H::ANIM_TIMER);
            dock::teardown(host);
            // SAFETY: PostQuitMessage takes only an exit code by value.
            unsafe { PostQuitMessage(0) };
        }
        _ => return None,
    }
    Some(LRESULT(0))
}

fn destroy<H: DockHost>(hwnd: HWND) {
    // SAFETY: DestroyWindow takes the handle of the window whose procedure this runs in.
    if let Err(error) = unsafe { DestroyWindow(hwnd) } {
        (H::WIN32_ERROR)("DestroyWindow", &error, "controller_dispatch");
    }
}

/// The settings changed: drops what the pointer was doing and brings the windows in line.
pub fn settings_changed<H: DockHost>(host: &H) {
    let previewing = host.state(|dock, _| {
        for panel in dock.panels.iter_mut() {
            panel.drawn = None;
        }
        dock.ui.hover = None;
        dock.ui.press = None;
        dock.ui.pressed = None;
        dock.ui.preview.is_some()
    });
    card_window::hide(host);
    dock::sync_minimised(host, previewing);
    dock::display_changed(host);
    dock::refold_after_settings(host);
}
