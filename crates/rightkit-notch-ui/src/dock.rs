//! One docked window per display: which displays get one, making, moving and destroying them with
//! retry, following the active display, docking to the work area, folding after the pointer leaves
//! and resizing in place when the notch is minimised.
//!
//! The host keeps a [`Dock`] inside its own state lock, so one lock still covers the panels and
//! whatever else the host decides from, and drives it with the functions here through
//! [`DockHost`].

use crate::layout::{self, Edge};
use crate::monitors;
use crate::motion;
use crate::panels::{
    Bounds, MonitorSpec, Placed, Placement, ReconcileGate, Retry, Slot, notch_bounds,
    plan_placements,
};
use rightkit_overlay::OverlayStyle;
use rightkit_win_ui::raii::{OwnedWindow, hwnd_from_key};
use rightkit_win_ui::timer;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HINSTANCE, HWND, POINT, RECT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowRect, IsWindowVisible, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
};
use windows::core::{Error, PCWSTR};

/// How long after a resize in place a pointer that "left" may only have been outrun by the window.
const RESIZE_SETTLE: Duration = Duration::from_millis(400);

/// One display's window. `D` is what the host remembers of the picture it last drew.
pub struct Panel<D> {
    /// The display's device name.
    pub id: String,
    pub bounds: Bounds,
    pub slot: Slot,
    /// Whether the window is hidden, as far as the system took it.
    pub visibility: Retry<bool>,
    /// The picture on the window; `None` draws it again.
    pub drawn: Option<D>,
    pub published: Option<Instant>,
    pub healed: Option<Instant>,
    pub window: OwnedWindow,
}

impl<D> Panel<D> {
    /// A window not yet shown or drawn.
    pub fn new(id: String, bounds: Bounds, slot: Slot, window: OwnedWindow) -> Self {
        Self {
            id,
            bounds,
            slot,
            visibility: Retry::new(true),
            drawn: None,
            published: None,
            healed: None,
            window,
        }
    }
}

/// The docked windows and what their keeping remembers.
pub struct Dock<D> {
    pub panels: Vec<Panel<D>>,
    /// The windows are going: nothing is made any more.
    pub shutting_down: bool,
    /// The last reconcile left something undone.
    pub retry: bool,
    gate: ReconcileGate,
    fold_outside: u32,
    followed: Option<String>,
    fit: u32,
    resized: Option<Instant>,
}

impl<D> Dock<D> {
    pub const fn new() -> Self {
        Self {
            panels: Vec::new(),
            shutting_down: false,
            retry: false,
            gate: ReconcileGate::new(),
            fold_outside: 0,
            followed: None,
            fit: 0,
            resized: None,
        }
    }

    /// Each panel's window with its display's bounds, as a survey wants them.
    pub fn surroundings(&self) -> Vec<(isize, Bounds)> {
        self.panels
            .iter()
            .map(|p| (p.window.key(), p.bounds))
            .collect()
    }

    /// The windows are sized for the cells as they are now.
    pub fn note_fit(&mut self) {
        self.fit = fit_code();
    }

    /// Whether the windows were resized in place a moment ago.
    pub fn just_resized(&self) -> bool {
        self.resized.is_some_and(|at| at.elapsed() < RESIZE_SETTLE)
    }
}

impl<D> Default for Dock<D> {
    fn default() -> Self {
        Self::new()
    }
}

/// The user's choices that place the windows.
pub trait DockSettings {
    /// One window, on one display, rather than one on each.
    fn main_display_only(&self) -> bool;
    /// The display that one window is pinned to.
    fn preferred_display(&self) -> Option<&str>;
    /// Panels fold to a pill when the pointer leaves.
    fn folds(&self) -> bool;
    /// The notch's size, as a factor on the display's DPI.
    fn scale(&self) -> f32;
    /// Where the window of `monitor` goes, edge and per mille along it; `None` when that display
    /// has none.
    fn place(&self, monitor: &str) -> Option<(Edge, u16)>;
    /// The user keeps the notch minimised.
    fn minimise_wanted(&self) -> bool;
}

/// What the application supplies to the docked windows.
pub trait DockHost {
    /// The class the application registered for the panel windows.
    const CLASS: PCWSTR;
    /// The controller's timer that watches for the pointer to leave open panels.
    const FOLD_TIMER: usize;
    const FOLD_POLL_MS: u32;
    /// Polls in a row outside before the panels fold.
    const FOLD_GRACE_TICKS: u32;
    const WIN32_ERROR: fn(&str, &Error, &str);
    const LAST_ERROR: fn(&str, &str);
    type Drawn;
    type Settings: DockSettings + Clone;

    /// Runs `f` under the application's state lock.
    fn state<R>(&self, f: impl FnOnce(&mut Dock<Self::Drawn>, &Self::Settings) -> R) -> R;
    /// The window title of the panel on `monitor`.
    fn title(&self, monitor: &str) -> String;
    /// A panel window was made.
    fn created(&self, window: isize);
    /// The window whose thread owns the timers.
    fn controller(&self) -> Option<HWND>;
    /// Draws these panels, from one reading.
    fn redraw(&self, keys: &[isize]);
    /// Refreshes every panel and re-arms the refresh timer.
    fn refresh(&self);
    /// The hover card may have changed.
    fn sync_card(&self);
    /// A panel folded: nothing on it is hovered any more.
    fn folded(&self);
    /// Whether something keeps the panels open, and the card window when a card is on it.
    fn fold_holds(&self) -> (bool, Option<isize>);
    /// The panels are about to change size in place.
    fn before_resize(&self);
    /// The panels have changed size in place.
    fn after_resize(&self);
}

/// Displays changed: brings the windows in line with them and draws.
pub fn display_changed<H: DockHost>(host: &H) {
    reconcile(host);
    host.refresh();
}

/// Makes, moves and destroys windows until they match the displays and the settings. A call while
/// one runs makes that one run again.
pub fn reconcile<H: DockHost>(host: &H) {
    if !host.state(|dock, _| !dock.shutting_down && dock.gate.request()) {
        return;
    }
    loop {
        let ok = match monitors::enumerate(H::LAST_ERROR) {
            Some(found) => apply_monitor_set(host, &desired_placements(host, &found)),
            None => false,
        };
        let again = host.state(|dock, _| {
            dock.retry = !ok;
            dock.gate.finish()
        });
        if !again {
            break;
        }
    }
}

/// The device names of the displays.
pub fn device_names<H: DockHost>() -> Vec<String> {
    monitors::enumerate(H::LAST_ERROR)
        .unwrap_or_default()
        .into_iter()
        .map(|spec| spec.id)
        .collect()
}

/// The notch under a screen point: its edge and its window's rectangle; `None` when the panel of
/// that display is not shown.
pub fn spot_at<H: DockHost>(host: &H, point: (i32, i32)) -> Option<(Edge, (i32, i32, i32, i32))> {
    let panels: Vec<(isize, Bounds, Slot)> = host.state(|dock, _| snapshot(dock));
    for (key, bounds, slot) in panels {
        if point.0 < bounds.left
            || point.0 >= bounds.right
            || point.1 < bounds.top
            || point.1 >= bounds.bottom
        {
            continue;
        }
        let hwnd = hwnd_from_key(key);
        let mut rect = RECT::default();
        // SAFETY: plain queries on a window this process owns.
        let shown = unsafe { IsWindowVisible(hwnd) }.as_bool();
        // SAFETY: `rect` is a live local RECT that the call writes; a window handle that has gone makes it return an error.
        if !shown || unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return None;
        }
        return Some((slot.edge, (rect.left, rect.top, rect.right, rect.bottom)));
    }
    None
}

fn snapshot<D>(dock: &Dock<D>) -> Vec<(isize, Bounds, Slot)> {
    dock.panels
        .iter()
        .map(|p| (p.window.key(), p.bounds, p.slot))
        .collect()
}

/// The work area changed: docks every window to it again.
pub fn redock<H: DockHost>(host: &H) {
    let panels = host.state(|dock, _| snapshot(dock));
    for (key, bounds, slot) in panels {
        let target = notch_bounds(monitors::work_area(bounds), slot);
        // SAFETY: SetWindowPos is given no pointers, only the handle of a panel window owned by
        // the dock, a rectangle by value and flags; a failure keeps the old spot and is logged.
        let moved = unsafe {
            SetWindowPos(
                hwnd_from_key(key),
                None,
                target.left,
                target.top,
                target.width(),
                target.height(),
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        };
        if let Err(error) = moved {
            (H::WIN32_ERROR)("SetWindowPos", &error, "redock");
        }
        host.state(|dock, _| {
            if let Some(panel) = dock.panels.iter_mut().find(|p| p.window.key() == key) {
                panel.drawn = None;
            }
        });
    }
    host.refresh();
}

/// The windows the settings ask for on these displays.
pub fn desired_placements<H: DockHost>(host: &H, found: &[MonitorSpec]) -> Vec<Placed> {
    let (settings, open) = host.state(|dock, settings| {
        let open: Vec<String> = dock
            .panels
            .iter()
            .filter(|p| !p.slot.folded)
            .map(|p| p.id.clone())
            .collect();
        (settings.clone(), open)
    });
    let size = settings.scale();
    let only = if settings.main_display_only() {
        let pinned = settings
            .preferred_display()
            .filter(|id| found.iter().any(|spec| spec.id == *id))
            .map(str::to_string);
        pinned
            .or_else(monitors::foreground_id)
            .or_else(monitors::primary_id)
    } else {
        None
    };
    found
        .iter()
        .filter(|spec| only.as_deref().is_none_or(|id| spec.id == id))
        .filter_map(|spec| {
            let (edge, along) = settings.place(&spec.id)?;
            Some(Placed {
                spec: spec.clone(),
                slot: Slot {
                    edge,
                    along,
                    folded: settings.folds() && !open.contains(&spec.id),
                    dpi: notch_dpi(monitors::dpi(spec.bounds), size),
                },
            })
        })
        .collect()
}

fn notch_dpi(monitor: u32, size: f32) -> u32 {
    ((monitor as f32 * size).round() as u32).clamp(48, 480)
}

/// With one window that follows the active display, moves it when another display becomes active.
pub fn follow_foreground<H: DockHost>(host: &H) {
    let following = host.state(|_, settings| {
        settings.preferred_display().is_none() && settings.main_display_only()
    });
    if !following {
        return;
    }
    let Some(now) = monitors::foreground_id() else {
        return;
    };
    let changed = host.state(|dock, _| {
        let changed = dock.followed.as_deref() != Some(now.as_str());
        dock.followed = Some(now);
        changed
    });
    if changed {
        reconcile(host);
    }
}

fn apply_monitor_set<H: DockHost>(host: &H, desired: &[Placed]) -> bool {
    let existing: Vec<Placed> = host.state(|dock, _| {
        dock.panels
            .iter()
            .map(|p| Placed {
                spec: MonitorSpec {
                    id: p.id.clone(),
                    bounds: p.bounds,
                },
                slot: p.slot,
            })
            .collect()
    });
    let mut all_ok = true;
    for action in plan_placements(&existing, desired) {
        if host.state(|dock, _| dock.shutting_down) {
            return true;
        }
        match action {
            Placement::Destroy(id) => {
                let removed = host.state(|dock, _| {
                    dock.panels
                        .iter()
                        .position(|p| p.id == id)
                        .map(|i| dock.panels.remove(i))
                });
                if let Some(mut removed) = removed {
                    motion::forget(removed.window.key());
                    if let Err(error) = removed.window.try_destroy() {
                        (H::WIN32_ERROR)("DestroyWindow", &error, "remove monitor");
                        host.state(|dock, _| dock.panels.push(removed));
                        all_ok = false;
                    }
                }
            }
            Placement::Move(placed) => {
                let key = host.state(|dock, _| {
                    dock.panels
                        .iter()
                        .find(|p| p.id == placed.spec.id)
                        .map(|p| p.window.key())
                });
                if let Some(key) = key {
                    let target = notch_bounds(monitors::work_area(placed.spec.bounds), placed.slot);
                    // SAFETY: SetWindowPos is given no pointers, only a window handle of this process, a rectangle by value and flags; a
                    // failure comes back as the error handled below.
                    let moved = unsafe {
                        SetWindowPos(
                            hwnd_from_key(key),
                            None,
                            target.left,
                            target.top,
                            target.width(),
                            target.height(),
                            SWP_NOACTIVATE | SWP_NOZORDER,
                        )
                    };
                    match moved {
                        Ok(()) => host.state(|dock, _| {
                            if let Some(p) = dock.panels.iter_mut().find(|p| p.id == placed.spec.id)
                            {
                                p.bounds = placed.spec.bounds;
                                p.slot = placed.slot;
                                p.drawn = None;
                            }
                        }),
                        Err(error) => {
                            (H::WIN32_ERROR)(
                                "SetWindowPos",
                                &error,
                                &format!("move monitor={}", placed.spec.id),
                            );
                            all_ok = false;
                        }
                    }
                }
            }
            Placement::Create(placed) => match create_panel(host, &placed) {
                Ok(panel) => host.state(|dock, _| dock.panels.push(panel)),
                Err(error) => {
                    (H::WIN32_ERROR)(
                        "CreatePanel",
                        &error,
                        &format!("monitor={}", placed.spec.id),
                    );
                    all_ok = false;
                }
            },
        }
    }
    all_ok
}

fn create_panel<H: DockHost>(host: &H, placed: &Placed) -> Result<Panel<H::Drawn>, Error> {
    let spec = &placed.spec;
    // SAFETY: GetModuleHandleW(None) takes no pointer (a null name asks for this executable) and returns its module handle.
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }?.into();
    let target = notch_bounds(monitors::work_area(spec.bounds), placed.slot);
    let window = OwnedWindow::overlay(
        H::CLASS,
        &host.title(&spec.id),
        (target.left, target.top, target.width(), target.height()),
        OverlayStyle::PASSIVE,
        instance,
    )?;
    host.created(window.key());
    Ok(Panel::new(
        spec.id.clone(),
        spec.bounds,
        placed.slot,
        window,
    ))
}

/// Destroys every panel and makes no more.
pub fn teardown<H: DockHost>(host: &H) {
    let panels = host.state(|dock, _| {
        dock.shutting_down = true;
        std::mem::take(&mut dock.panels)
    });
    drop(panels);
}

/// Folds a panel to its pill or opens it, and watches an opened one for the pointer leaving.
pub fn set_folded<H: DockHost>(host: &H, key: isize, folded: bool) {
    let next = host.state(|dock, _| {
        let panel = dock.panels.iter().find(|p| p.window.key() == key)?;
        if panel.slot.folded == folded {
            return None;
        }
        let slot = Slot {
            folded,
            ..panel.slot
        };
        Some((notch_bounds(monitors::work_area(panel.bounds), slot), slot))
    });
    let Some((target, slot)) = next else {
        return;
    };
    // SAFETY: SetWindowPos is given no pointers, only a window handle of this process, a rectangle by value and flags; a
    // failure comes back as the error handled below.
    let moved = unsafe {
        SetWindowPos(
            hwnd_from_key(key),
            None,
            target.left,
            target.top,
            target.width(),
            target.height(),
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
    if let Err(error) = moved {
        (H::WIN32_ERROR)("SetWindowPos", &error, "fold");
        return;
    }
    host.state(|dock, _| {
        if let Some(panel) = dock.panels.iter_mut().find(|p| p.window.key() == key) {
            panel.slot = slot;
            panel.drawn = None;
        }
        dock.fold_outside = 0;
    });
    if folded {
        host.folded();
    }
    host.redraw(&[key]);
    if let Some(controller) = host.controller() {
        if folded {
            host.sync_card();
        } else {
            timer::set(controller, H::FOLD_TIMER, H::FOLD_POLL_MS);
        }
    }
}

/// After the settings changed: open panels fold at the next poll unless the pointer is on them.
pub fn refold_after_settings<H: DockHost>(host: &H) {
    let pending = host.state(|dock, settings| {
        let pending = settings.folds() && dock.panels.iter().any(|p| !p.slot.folded);
        if pending {
            dock.fold_outside = H::FOLD_GRACE_TICKS - 1;
        }
        pending
    });
    if !pending {
        return;
    }
    if let Some(controller) = host.controller() {
        timer::set(controller, H::FOLD_TIMER, H::FOLD_POLL_MS);
    }
}

/// One poll of the fold timer: folds the open panels once the pointer has stayed away.
pub fn fold_tick<H: DockHost>(host: &H) {
    let mut cursor = POINT::default();
    // SAFETY: `cursor` is a live local POINT that the call writes.
    if unsafe { GetCursorPos(&mut cursor) }.is_err() {
        return;
    }
    let (keep, card) = host.fold_holds();
    let (open, folds) = host.state(|dock, settings| {
        let open: Vec<isize> = dock
            .panels
            .iter()
            .filter(|p| !p.slot.folded)
            .map(|p| p.window.key())
            .collect();
        (open, settings.folds())
    });
    if open.is_empty() || !folds {
        if let Some(controller) = host.controller() {
            timer::kill(controller, H::FOLD_TIMER);
        }
        return;
    }
    let over = |key: isize| {
        let mut rect = RECT::default();
        // SAFETY: `rect` is a live local RECT that the call writes; a window handle that has gone makes it return an error.
        unsafe { GetWindowRect(hwnd_from_key(key), &mut rect) }.is_ok()
            && cursor.x >= rect.left
            && cursor.x < rect.right
            && cursor.y >= rect.top
            && cursor.y < rect.bottom
    };
    let inside = keep || open.iter().any(|key| over(*key)) || card.is_some_and(over);
    let fold = host.state(|dock, _| {
        if inside {
            dock.fold_outside = 0;
            false
        } else {
            dock.fold_outside += 1;
            dock.fold_outside >= H::FOLD_GRACE_TICKS
        }
    });
    if fold {
        for key in open {
            set_folded(host, key, true);
        }
    }
}

/// Which cells and how much room the windows were sized for.
fn fit_code() -> u32 {
    layout::count() as u32 * 2 + u32::from(layout::lead() > 0.0)
}

/// Minimises the notch or restores it, keeping each window where it is.
pub fn apply_minimised<H: DockHost>(host: &H, on: bool) {
    layout::set_minimised(on);
    host.before_resize();
    refit(host);
    host.after_resize();
}

/// Brings the minimised state and the windows' size in line with the settings. A preview keeps the
/// state it shows.
pub fn sync_minimised<H: DockHost>(host: &H, previewing: bool) {
    if !previewing {
        let wanted =
            host.state(|_, settings| settings.minimise_wanted()) && layout::minimise_available();
        layout::set_minimised(wanted);
    }
    let code = fit_code();
    if host.state(|dock, _| std::mem::replace(&mut dock.fit, code)) != code {
        redock(host);
    }
}

/// Resizes the open windows where they stand and takes each one's new place along its edge.
fn refit<H: DockHost>(host: &H) {
    let panels = host.state(|dock, _| {
        dock.resized = Some(Instant::now());
        dock.fit = fit_code();
        snapshot(dock)
    });
    for (key, bounds, slot) in &panels {
        if slot.folded {
            continue;
        }
        let hwnd = hwnd_from_key(*key);
        let mut rect = RECT::default();
        // SAFETY: `rect` is a live local RECT that the call writes; a window handle that has gone makes it return an error.
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            continue;
        }
        let monitor = monitors::work_area(*bounds);
        let (width, height) = layout::panel_size(slot.edge, false, slot.dpi);
        let along = layout::along_for_origin(
            slot.edge,
            (monitor.left, monitor.top, monitor.right, monitor.bottom),
            (width, height),
            (rect.left, rect.top),
        );
        let next = Slot { along, ..*slot };
        let mut target = notch_bounds(monitor, next);
        if slot.edge.is_vertical() {
            let top = rect
                .top
                .clamp(monitor.top, (monitor.bottom - height).max(monitor.top));
            (target.top, target.bottom) = (top, top + height);
        } else {
            let left = rect
                .left
                .clamp(monitor.left, (monitor.right - width).max(monitor.left));
            (target.left, target.right) = (left, left + width);
        }
        // SAFETY: SetWindowPos is given no pointers, only a window handle of this process, a rectangle by value and flags; a
        // failure comes back as the error handled below.
        let moved = unsafe {
            SetWindowPos(
                hwnd,
                None,
                target.left,
                target.top,
                target.width(),
                target.height(),
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        };
        if let Err(error) = moved {
            (H::WIN32_ERROR)("SetWindowPos", &error, "minimise");
            continue;
        }
        host.state(|dock, _| {
            if let Some(panel) = dock.panels.iter_mut().find(|p| p.window.key() == *key) {
                panel.slot = next;
                panel.drawn = None;
            }
        });
    }
    let keys: Vec<isize> = panels.iter().map(|panel| panel.0).collect();
    host.redraw(&keys);
}
