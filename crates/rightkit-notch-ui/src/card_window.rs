//! The one card window beside the docked windows: which card wins (a notice, then a popup, then
//! the hover card), its placement, the open, glide and close frames, what the pointer is on and
//! pressing, a press carried out of it, and the menu that uses the same window.
//!
//! Its state is [`Cards`], held in the [`Dock`](crate::dock::Dock); the application supplies the
//! cards and what their buttons do through [`CardHost`].

use crate::card::{CardContent, Hit, Live, Panel};
use crate::card_flow::{self, CardFlow};
use crate::dock::{self, DockHost};
use crate::glide::Glide;
use crate::layout::{self, Cell};
use crate::monitors;
use crate::render;
use rightkit_overlay::OverlayStyle;
use rightkit_win_ui::canvas::Canvas;
use rightkit_win_ui::raii::{OwnedWindow, hwnd_from_key, hwnd_key};
use rightkit_win_ui::surface::present;
use rightkit_win_ui::timer;
use std::mem::size_of;
use std::time::Instant;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{ScreenToClient, ValidateRect};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_LBUTTON, VK_MBUTTON,
    VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

/// The card timer while the card's own contents animate, and while it comes, goes or glides.
const ANIM_MS: u32 = 50;
const EMERGE_MS: u32 = 16;
/// The poll while a notice is up or waiting.
const NOTICE_MS: u32 = 1000;
const MSG_MOUSELEAVE: u32 = 0x02A3;

/// The application's cards: what they hold and what their buttons do.
pub trait CardHost {
    /// What a button of a card does.
    type Action: Clone + PartialEq + 'static;
    /// One reading of whatever the cells show.
    type Reading;
    /// The class the application registered for [`card_proc`].
    const CARD_CLASS: PCWSTR;
    /// The card window's title.
    const CARD_TITLE: &'static str;
    /// The controller's timers: the menu's poll, the notice's poll, the wait for the next
    /// notice, the card's frames and the grace before a left card goes.
    const MENU_TIMER: usize;
    const MENU_POLL_MS: u32;
    const NOTICE_TIMER: usize;
    const QUEUE_TIMER: usize;
    const ANIM_TIMER: usize;
    const HOVER_TIMER: usize;
    const HOVER_GRACE_MS: u32;

    /// A card that asks for itself on the anchor cell.
    fn popup_card(&self) -> Option<Panel<Self::Action>>;
    /// The update notice; it wins over other notices unless the settings or a full-screen
    /// program hide a panel.
    fn update_card(&self) -> Option<Panel<Self::Action>>;
    /// Any other notice.
    fn notice_card(&self) -> Option<Panel<Self::Action>>;
    /// A notice is up or queued.
    fn notice_pending(&self) -> bool;
    /// How long until a queued notice may come up.
    fn notice_wait_ms(&self) -> Option<u32>;
    /// The cells the notice would hang from, best first.
    fn notice_cells(&self, from_update: bool) -> Vec<Cell>;
    /// Pointing at a cell shows its card.
    fn hover_cards(&self) -> bool;
    /// The card of `cell`, and whether it is the popup.
    fn build_card(
        &self,
        cell: Cell,
        reading: &Self::Reading,
        popup: Option<Panel<Self::Action>>,
    ) -> Option<(Panel<Self::Action>, bool)>;
    /// The hover card of `cell` came up.
    fn looked_at(&self, cell: Cell);
    /// The pointer came onto the popup, or left it.
    fn popup_hover(&self, on: bool);
    /// Whether the pointer is on the anchor cell or its card.
    fn anchor_hover(&self, over: bool);
    /// The pointer holds a notice, or let it go.
    fn hold_notice(&self, on: bool);
    /// A click on a notice; `update` when it is the update's.
    fn notice_clicked(&self, hit: Option<Hit>, update: bool);
    /// The same click, with `drawn`: the panel the press landed on. A host that queues notices
    /// overrides this, so that a card is answered from what was drawn and not from whatever holds
    /// the slot by now.
    fn notice_clicked_on(
        &self,
        drawn: Option<&Panel<Self::Action>>,
        hit: Option<Hit>,
        update: bool,
    ) {
        let _ = drawn;
        self.notice_clicked(hit, update);
    }
    /// A click on a button of the card of `cell`.
    fn card_clicked(&self, cell: Option<Cell>, action: Self::Action);
    /// What a press on a button can carry out of the card.
    fn drag_item(&self, action: Self::Action) -> Option<DragItem>;
    /// Starts the system's drag of `item`.
    fn drag_out(&self, item: DragItem);
    /// The mouse wheel turned over the card; true when the card changed.
    fn scrolled(&self, notches: i32) -> bool;
    /// Whether the card of `cell` takes the pointer; others let it through.
    fn takes_pointer(&self, cell: Cell) -> bool;
}

/// What a press on a card can carry out of it.
#[derive(Clone)]
pub enum DragItem {
    File(String),
    Text(String),
}

struct CardPress {
    origin: (i32, i32),
    item: DragItem,
    dragged: bool,
}

/// The card on show.
pub struct Shown<A> {
    /// The window of the notch it hangs from.
    pub key: isize,
    pub cell: usize,
    pub panel: Panel<A>,
    pub popup: bool,
    pub notice: bool,
    pub update: bool,
}

/// The card window and what it is doing.
pub struct Cards<A> {
    pub window: Option<OwnedWindow>,
    pub shown: Option<Shown<A>>,
    pub(crate) flow: CardFlow<Panel<A>>,
    pub(crate) hover: bool,
    pub(crate) tracking: bool,
    pub(crate) hit: Option<Hit>,
    pub(crate) popup_hover_sent: bool,
    /// The panel the menu is open for, and the menu's rectangle.
    pub(crate) menu: Option<(isize, RECT)>,
    pub(crate) menu_hot: bool,
    press: Option<CardPress>,
    /// The notice the button went down on, and what of it was under the pointer.
    notice_press: Option<(Panel<A>, Option<Hit>)>,
    /// The same for every other card: the button under the pointer when it went down.
    card_down: Option<(Panel<A>, Hit)>,
    /// The button went down on the open menu.
    menu_down: bool,
    notice_timer: bool,
    anim_ms: u32,
}

impl<A: Clone> Cards<A> {
    pub const fn new() -> Self {
        Self {
            window: None,
            shown: None,
            flow: CardFlow::new(),
            hover: false,
            tracking: false,
            hit: None,
            popup_hover_sent: false,
            menu: None,
            menu_hot: false,
            press: None,
            notice_press: None,
            card_down: None,
            menu_down: false,
            notice_timer: false,
            anim_ms: 0,
        }
    }
}

impl<A: Clone> Default for Cards<A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A> Cards<A> {
    /// The card window's key, when it has been made.
    pub fn window_key(&self) -> Option<isize> {
        self.window.as_ref().map(OwnedWindow::key)
    }
}

pub(crate) fn lparam_point(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam.0 & 0xFFFF) as i16 as i32,
        ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
    )
}

pub(crate) fn is_anchor(cell: usize) -> bool {
    layout::anchor_cell() == Some(cell)
}

fn ensure_card<H: DockHost>(host: &H) -> Option<isize> {
    let existing = host.state(|dock, _| dock.card.window_key());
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
        H::CARD_TITLE,
        (0, 0, 1, 1),
        OverlayStyle::PASSIVE,
        instance,
    ) {
        Ok(window) => window,
        Err(error) => {
            (H::WIN32_ERROR)("CreateCard", &error, "card");
            return None;
        }
    };
    let key = window.key();
    host.state(|dock, _| dock.card.window = Some(window));
    Some(key)
}

/// Puts the card away: back into the notch when it is out.
pub fn hide<H: DockHost>(host: &H) {
    let leaving = shown_card(host);
    let (key, release, closing) = {
        host.state(|dock, _| {
            let card = &mut dock.card;
            let place = card.shown.as_ref().map(|shown| shown.key).zip(card.flow.at);
            let closing = card.flow.put_away(leaving, place);
            card.shown = None;
            card.hover = false;
            card.hit = None;
            let release = std::mem::take(&mut card.popup_hover_sent);
            (card.window_key(), release, closing)
        })
    };
    if let Some(key) = key
        && !closing
    {
        dock::hide_or_show::<H>(hwnd_from_key(key), true, "hide_card");
    }
    if release {
        host.popup_hover(false);
    }
    sync_card_animation(host, false);
    sync_send_hover(host);
}

/// A panel is hidden: whatever hangs from it goes.
pub fn dismiss_for<H: DockHost>(host: &H, key: isize) {
    let relevant = {
        host.state(|dock, _| {
            let relevant = dock.ui.hover.is_some_and(|h| h.0 == key)
                || dock.card.menu.is_some_and(|m| m.0 == key)
                || dock.card.shown.as_ref().is_some_and(|c| c.key == key);
            if relevant {
                dock.ui.hover = None;
                dock.card.menu = None;
            }
            if dock.ui.handle.is_some_and(|h| h.0 == key) {
                dock.ui.handle = None;
            }
            relevant
        })
    };
    if relevant {
        stop_menu_timer(host);
        hide(host);
    }
}

fn stop_menu_timer<H: DockHost>(host: &H) {
    if let Some(controller) = host.controller() {
        timer::kill(controller, H::MENU_TIMER);
    }
}

fn sync_send_hover<H: DockHost>(host: &H) {
    let over = {
        host.state(|dock, _| {
            dock.ui.hover.is_some_and(|h| is_anchor(h.1))
                || (dock.card.hover && dock.card.shown.as_ref().is_some_and(|c| is_anchor(c.cell)))
        })
    };
    host.anchor_hover(over);
}

/// Chooses the card that should be on show (notice, then popup, then hover) and shows it.
pub fn sync<H: DockHost>(host: &H) {
    if dock::sync_reveal(host) {
        return;
    }
    dock::sync_motion(host);
    let reading = host.read();
    let popup = host.stalls().timed("card_popup", 0, || host.popup_card());
    let from_update = !host.state(|dock, _| dock.hidden_naturally) && host.update_card().is_some();
    let notice = host.stalls().timed("card_notice", 0, || {
        if from_update {
            host.update_card()
        } else {
            host.notice_card()
        }
    });
    sync_notice_timer(host, notice.is_some() || host.notice_pending());
    if notice.is_none()
        && let Some(ms) = host.notice_wait_ms()
        && let Some(controller) = host.controller()
    {
        timer::set(controller, H::QUEUE_TIMER, ms.max(1));
    }
    let shown = layout::shown();
    let notice_cell = host
        .notice_cells(from_update)
        .into_iter()
        .find_map(|wanted| shown.iter().position(|c| *c == wanted))
        .unwrap_or(0);
    let hover_cards = host.hover_cards();
    let found = host.state(|dock, _| {
        if dock.shutting_down || dock.card.menu.is_some() || dock.ui.drag.is_some() {
            return None;
        }
        let on_card = if dock.card.hover {
            dock.card
                .shown
                .as_ref()
                .filter(|s| !s.notice)
                .map(|s| (s.key, s.cell))
        } else {
            None
        };
        let popup_target = if popup.is_some() {
            let key = dock
                .ui
                .hover
                .map(|h| h.0)
                .or_else(|| dock.card.shown.as_ref().filter(|s| s.popup).map(|s| s.key))
                .or_else(|| {
                    dock.panels
                        .iter()
                        .find(|p| !p.visibility.applied())
                        .map(|p| p.window.key())
                });
            key.zip(layout::anchor_cell())
        } else {
            None
        };
        let show_notice = notice.is_some() && dock.ui.hover.is_none();
        let notice_target = if show_notice {
            dock.panels
                .iter()
                .find(|p| !p.visibility.applied())
                .map(|p| (p.window.key(), notice_cell))
        } else {
            None
        };
        let hover = if hover_cards {
            dock.ui.hover.or(on_card)
        } else {
            None
        };
        Some((
            notice_target.or(popup_target).or(hover),
            dock.card.shown.is_none(),
            show_notice,
        ))
    });
    let Some((target, current_empty, show_notice)) = found else {
        return;
    };
    let Some((key, cell)) = target else {
        if !current_empty {
            hide(host);
        }
        return;
    };
    let (mut panel, is_popup) = match notice {
        Some(panel) if show_notice => (panel, false),
        _ => {
            let Some(cell) = layout::cell_at(cell) else {
                return;
            };
            let built = Instant::now();
            let made = host
                .stalls()
                .timed("card_build", key, || host.build_card(cell, &reading, popup));
            host.stalls().built(built.elapsed());
            let Some(made) = made else {
                return;
            };
            made
        }
    };
    panel.content.tail = host.state(|dock, _| {
        dock.card
            .shown
            .as_ref()
            .and_then(|shown| shown.panel.content.tail)
    });
    let unchanged = host.state(|dock, _| {
        dock.card.shown.as_ref().is_some_and(|shown| {
            shown.key == key
                && shown.cell == cell
                && shown.popup == is_popup
                && shown.notice == show_notice
                && shown.panel == panel
        })
    });
    if !unchanged {
        let opened = host.state(|dock, _| {
            dock.card
                .shown
                .as_ref()
                .is_none_or(|shown| shown.key != key || shown.cell != cell)
        });
        if opened
            && !is_popup
            && !show_notice
            && let Some(cell) = layout::cell_at(cell)
        {
            host.looked_at(cell);
        }
        host.stalls().timed("card_draw", key, || {
            show_card(
                host,
                key,
                cell,
                panel,
                is_popup,
                show_notice,
                show_notice && from_update,
            )
        });
    }
    let announce = host.state(|dock, _| {
        let card = &mut dock.card;
        let over_popup = card.hover && card.shown.as_ref().is_some_and(|c| c.popup);
        let announce = over_popup && !card.popup_hover_sent;
        if announce {
            card.popup_hover_sent = true;
        }
        announce
    });
    if announce {
        host.popup_hover(true);
    }
    sync_send_hover(host);
}

fn show_card<H: DockHost>(
    host: &H,
    key: isize,
    cell: usize,
    mut panel: Panel<H::Action>,
    popup: bool,
    notice: bool,
    update: bool,
) {
    let found = host.state(|dock, _| {
        if dock.shutting_down {
            return None;
        }
        let notch = dock.panels.iter().find(|p| p.window.key() == key)?;
        Some((
            notch.slot.dpi,
            monitors::work_area(notch.bounds),
            notch.slot.edge,
            notch.slot.folded,
        ))
    });
    let Some((dpi, monitor, edge, folded)) = found else {
        return;
    };
    let mut rect = RECT::default();
    // SAFETY: `rect` is a live local RECT that the call writes; a window handle that has gone makes it return an error.
    if unsafe { GetWindowRect(hwnd_from_key(key), &mut rect) }.is_err() {
        return;
    }
    let Some(at) = host.with_text(|text| {
        card_flow::place(
            &mut panel.content,
            (edge, folded),
            cell,
            dpi,
            (rect.left, rect.top, rect.right, rect.bottom),
            (monitor.left, monitor.top, monitor.right, monitor.bottom),
            text,
        )
    }) else {
        return;
    };
    let Some(card_key) = ensure_card(host) else {
        return;
    };
    let prior = host.state(|dock, _| {
        let shown = dock
            .card
            .shown
            .as_ref()
            .filter(|shown| shown.key == key && !shown.popup && !shown.notice);
        dock.card
            .flow
            .prior(key, !(popup || notice), shown.map(|shown| &shown.panel))
    });
    let bodies = prior
        .as_ref()
        .filter(|(_, now)| *now != at)
        .and_then(|(old, now)| {
            host.with_text(|text| {
                (
                    render::card_body(&old.content, dpi, text, *now),
                    render::card_body(&panel.content, dpi, text, at),
                )
            })
        });
    host.state(|dock, _| dock.card.flow.move_to(prior, bodies, at));
    let live = panel.live();
    let phase = card_phase(&panel.content);
    let hover = host.state(|dock, _| {
        let nothing_shown = dock.card.shown.is_none();
        dock.card.flow.emerge(nothing_shown);
        dock.card.hit
    });
    let (slide, open) = card_swell(host);
    render::set_swell(slide, open);
    let frame_began = Instant::now();
    let gliding = glide_frame(host, &panel, dpi);
    let glided = gliding.is_some();
    let (canvas, at) = if let Some(frame) = gliding {
        frame
    } else {
        let Some(canvas) = host.with_text(|text| {
            render::render_card_hover(&panel.content, &live, dpi, text, phase, hover)
        }) else {
            return;
        };
        (canvas, at)
    };
    let drawn_ms = frame_began.elapsed().as_millis();
    let hwnd = hwnd_from_key(card_key);
    if let Err(error) = present(hwnd, &canvas, Some(at)) {
        (H::WIN32_ERROR)("UpdateLayeredWindow", &error, "card");
        return;
    }
    host.stalls().frame_drawn(
        drawn_ms,
        frame_began.elapsed().as_millis(),
        glided,
        slide,
        open,
    );
    if let Err(error) = dock::set_hidden(hwnd, false) {
        (H::WIN32_ERROR)("SetWindowPos", &error, "card show");
        return;
    }
    let first_open = host.state(|dock, _| {
        dock.card
            .shown
            .as_ref()
            .is_none_or(|shown| shown.key != key || shown.cell != cell)
    });
    host.stalls().card_opened(
        first_open && !popup && !notice,
        cell,
        drawn_ms,
        frame_began.elapsed().as_millis(),
    );
    let animated = render::animated(&panel.content);
    host.state(|dock, _| {
        dock.card.shown = Some(Shown {
            key,
            cell,
            panel,
            popup,
            notice,
            update,
        });
    });
    sync_card_animation(host, animated);
}

fn card_phase(content: &CardContent) -> Option<f32> {
    render::animated(content).then(dock::phase)
}

fn sync_card_animation<H: DockHost>(host: &H, active: bool) {
    let emerging = host.state(|dock, _| dock.card.flow.animating());
    let ms = match (active || emerging, emerging) {
        (false, _) => 0,
        (true, true) => EMERGE_MS,
        (true, false) => ANIM_MS,
    };
    if host.state(|dock, _| std::mem::replace(&mut dock.card.anim_ms, ms)) == ms {
        return;
    }
    let running = ms > 0;
    if let Some(controller) = host.controller() {
        if ms > 0 {
            timer::set(controller, H::ANIM_TIMER, ms);
        } else {
            timer::kill(controller, H::ANIM_TIMER);
        }
    }
    dock::set_card_frames(host, running);
}

fn card_swell<H: DockHost>(host: &H) -> (f32, f32) {
    host.state(|dock, _| dock.card.flow.swell.values())
}

fn glide_frame<H: DockHost>(
    host: &H,
    panel: &Panel<H::Action>,
    dpi: u32,
) -> Option<(Canvas, (i32, i32))> {
    let glide = host.state(|dock, _| dock.card.flow.glide.clone())?;
    glide_canvas(host, &glide, panel, dpi)
}

fn glide_canvas<H: DockHost>(
    host: &H,
    glide: &Glide<Panel<H::Action>>,
    panel: &Panel<H::Action>,
    dpi: u32,
) -> Option<(Canvas, (i32, i32))> {
    let swell = card_swell(host);
    let pose = glide.pose();
    let mut shown = glide.olds();
    shown.push((panel.clone(), glide.new_level()));
    let lives: Vec<Live> = shown.iter().map(|(panel, _)| panel.live()).collect();
    let layers: Vec<(&CardContent, &Live, f32)> = shown
        .iter()
        .zip(&lives)
        .map(|((panel, level), live)| (&panel.content, live, *level))
        .collect();
    let phase = card_phase(&panel.content);
    let canvas =
        host.with_text(|text| render::render_emerging(&layers, &pose, swell, dpi, text, phase))?;
    Some((canvas, (pose.window.0, pose.window.1)))
}

fn shown_card<H: DockHost>(host: &H) -> Option<(Panel<H::Action>, u32, isize)> {
    host.state(|dock, _| {
        let shown = dock.card.shown.as_ref()?;
        let dpi = dock.dpi_of(shown.key)?;
        let window = dock.card.window_key()?;
        Some((shown.panel.clone(), dpi, window))
    })
}

/// Draws the card on show again, for contents that changed without the card changing.
pub fn redraw<H: DockHost>(host: &H) {
    if let Some((panel, dpi, window)) = shown_card(host) {
        redraw_card(host, &panel, dpi, window, None);
    }
}

/// One frame of the card timer.
pub fn tick<H: DockHost>(host: &H) {
    if close_card_frame(host) {
        return;
    }
    let Some((panel, dpi, window)) = shown_card(host) else {
        sync_card_animation(host, false);
        return;
    };
    let animated = render::animated(&panel.content);
    let step = host.state(|dock, _| dock.card.flow.step_shown());
    if step.settled(animated) {
        sync_card_animation(host, false);
        return;
    }
    redraw_card(host, &panel, dpi, window, step.arrived);
    sync_card_animation(host, animated);
}

fn close_card_frame<H: DockHost>(host: &H) -> bool {
    let step = host.state(|dock, _| dock.card.flow.step_closing());
    let Some(step) = step else {
        return false;
    };
    if step.done() {
        host.state(|dock, _| dock.card.flow.finish_closing());
        dock::hide_or_show::<H>(hwnd_from_key(step.window), true, "close_card_frame");
        sync_card_animation(host, false);
        dock::sync_reveal(host);
        return true;
    }
    let live = step.panel.live();
    let phase = card_phase(&step.panel.content);
    render::set_swell(step.slide, step.open);
    let drawn = match step.glide {
        Some(glide) => {
            glide_canvas(host, &glide, &step.panel, step.dpi).map(|(canvas, at)| (canvas, Some(at)))
        }
        None => host
            .with_text(|text| {
                render::render_card_hover(&step.panel.content, &live, step.dpi, text, phase, None)
            })
            .map(|canvas| (canvas, step.arrived)),
    };
    if let Some((canvas, at)) = drawn
        && let Err(error) = present(hwnd_from_key(step.window), &canvas, at)
    {
        (H::WIN32_ERROR)("UpdateLayeredWindow", &error, "close_card_frame");
    }
    render::set_swell(1.0, 1.0);
    true
}

fn redraw_card<H: DockHost>(
    host: &H,
    panel: &Panel<H::Action>,
    dpi: u32,
    window: isize,
    at: Option<(i32, i32)>,
) {
    let live = panel.live();
    let phase = card_phase(&panel.content);
    let hover = host.state(|dock, _| dock.card.hit);
    let (slide, open) = card_swell(host);
    let began = Instant::now();
    if let Some((canvas, origin)) = glide_frame(host, panel, dpi) {
        let drawn_ms = began.elapsed().as_millis();
        if let Err(error) = present(hwnd_from_key(window), &canvas, Some(origin)) {
            (H::WIN32_ERROR)("UpdateLayeredWindow", &error, "redraw_card");
        }
        host.stalls()
            .frame_drawn(drawn_ms, began.elapsed().as_millis(), true, slide, open);
        return;
    }
    render::set_swell(slide, open);
    let Some(canvas) = host.with_text(|text| {
        render::render_card_hover(&panel.content, &live, dpi, text, phase, hover)
    }) else {
        return;
    };
    let drawn_ms = began.elapsed().as_millis();
    if let Err(error) = present(hwnd_from_key(window), &canvas, at) {
        (H::WIN32_ERROR)("UpdateLayeredWindow", &error, "redraw_card");
    }
    host.stalls()
        .frame_drawn(drawn_ms, began.elapsed().as_millis(), false, slide, open);
}

fn card_hit_at<H: DockHost>(host: &H, x: i32, y: i32) -> Option<Hit> {
    host.state(|dock, _| {
        let shown = dock.card.shown.as_ref()?;
        let dpi = dock.dpi_of(shown.key)?;
        let hit = card_hit(host, &dock.card, &shown.panel.content, dpi, (x, y))?;
        shown.panel.action(hit).map(|_| hit)
    })
}

fn card_hit<H: DockHost>(
    host: &H,
    card: &Cards<H::Action>,
    content: &CardContent,
    dpi: u32,
    (x, y): (i32, i32),
) -> Option<Hit> {
    host.with_text(|text| card.flow.hit_at(content, dpi, text, (x, y)))
        .flatten()
}

fn set_card_pressed<H: DockHost>(host: &H, down: bool) {
    if !render::set_pressed(down) {
        return;
    }
    if host.state(|dock, _| dock.card.menu.is_some()) {
        redraw_menu(host);
    } else if let Some((panel, dpi, window)) = shown_card(host) {
        redraw_card(host, &panel, dpi, window, None);
    }
}

fn set_menu_hot<H: DockHost>(host: &H, hot: bool) {
    if host.state(|dock, _| std::mem::replace(&mut dock.card.menu_hot, hot)) == hot {
        return;
    }
    redraw_menu(host);
}

fn redraw_menu<H: DockHost>(host: &H) {
    let found = host.state(|dock, _| {
        let (key, _) = dock.card.menu?;
        let dpi = dock.dpi_of(key)?;
        let window = dock.card.window_key()?;
        Some((dpi, window, dock.card.menu_hot))
    });
    let Some((dpi, window, hot)) = found else {
        return;
    };
    let Some(canvas) = host.with_text(|text| render::render_menu_hover(dpi, text, hot)) else {
        return;
    };
    if let Err(error) = present(hwnd_from_key(window), &canvas, None) {
        (H::WIN32_ERROR)("UpdateLayeredWindow", &error, "redraw_menu");
    }
}

fn on_menu_mouse_move<H: DockHost>(host: &H, hwnd: HWND) {
    set_menu_hot(host, true);
    let armed = host.state(|dock, _| std::mem::replace(&mut dock.card.tracking, true));
    if !armed {
        let mut request = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: `request` is a live TRACKMOUSEEVENT with `cbSize` set, as the call requires.
        if unsafe { TrackMouseEvent(&mut request) }.is_err() {
            host.state(|dock, _| dock.card.tracking = false);
        }
    }
}

fn set_card_hit<H: DockHost>(host: &H, hit: Option<Hit>) {
    let (changed, shown) = {
        host.state(|dock, _| {
            let changed = dock.card.hit != hit;
            dock.card.hit = hit;
            (changed, dock.card.shown.is_some())
        })
    };
    if !changed || !shown {
        return;
    }
    if let Some((panel, dpi, window)) = shown_card(host) {
        redraw_card(host, &panel, dpi, window, None);
    }
}

fn sync_notice_timer<H: DockHost>(host: &H, active: bool) {
    if host.state(|dock, _| std::mem::replace(&mut dock.card.notice_timer, active)) == active {
        return;
    }
    if let Some(controller) = host.controller() {
        if active {
            timer::set(controller, H::NOTICE_TIMER, NOTICE_MS);
        } else {
            timer::kill(controller, H::NOTICE_TIMER);
        }
    }
}

/// Gives the pointer a moment to reach the card before the card goes.
pub fn arm_hover_grace<H: DockHost>(host: &H) {
    if let Some(controller) = host.controller() {
        timer::set(controller, H::HOVER_TIMER, H::HOVER_GRACE_MS);
    }
}

fn on_card_mouse_move<H: DockHost>(host: &H, hwnd: HWND) {
    let (first_popup_hover, over_notice) = host.state(|dock, _| {
        let card = &mut dock.card;
        card.hover = true;
        let popup = card.shown.as_ref().is_some_and(|c| c.popup);
        let first = popup && !card.popup_hover_sent;
        if first {
            card.popup_hover_sent = true;
        }
        let notice = card.shown.as_ref().is_some_and(|c| c.notice && !c.update);
        (first, notice)
    });
    if over_notice {
        host.hold_notice(true);
    }
    if first_popup_hover {
        host.popup_hover(true);
    }
    sync_send_hover(host);
    let armed = host.state(|dock, _| std::mem::replace(&mut dock.card.tracking, true));
    if !armed {
        let mut request = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: `request` is a live TRACKMOUSEEVENT with `cbSize` set, as the call requires.
        if unsafe { TrackMouseEvent(&mut request) }.is_err() {
            host.state(|dock, _| dock.card.tracking = false);
        }
    }
}

fn on_card_mouse_leave<H: DockHost>(host: &H) {
    let release = {
        host.state(|dock, _| {
            dock.card.tracking = false;
            dock.card.hover = false;
            std::mem::take(&mut dock.card.popup_hover_sent)
        })
    };
    host.hold_notice(false);
    if release {
        host.popup_hover(false);
    }
    sync_send_hover(host);
    arm_hover_grace(host);
    sync(host);
}

fn begin_card_press<H: DockHost>(host: &H, x: i32, y: i32) {
    let action = host.state(|dock, _| {
        let shown = dock.card.shown.as_ref().filter(|shown| !shown.notice)?;
        let dpi = dock.dpi_of(shown.key)?;
        let hit = card_hit(host, &dock.card, &shown.panel.content, dpi, (x, y))?;
        shown.panel.action(hit)
    });
    let item = action.and_then(|action| host.drag_item(action));
    let press = item.map(|item| CardPress {
        origin: (x, y),
        item,
        dragged: false,
    });
    host.state(|dock, _| {
        dock.card.press = press;
        let notice = dock.card.shown.as_ref().filter(|shown| shown.notice);
        dock.card.notice_press = notice.map(|shown| {
            let hit = dock
                .dpi_of(shown.key)
                .and_then(|dpi| card_hit(host, &dock.card, &shown.panel.content, dpi, (x, y)));
            (shown.panel.clone(), hit)
        });
        let card = dock.card.shown.as_ref().filter(|shown| !shown.notice);
        dock.card.card_down = card.and_then(|shown| {
            let dpi = dock.dpi_of(shown.key)?;
            let hit = card_hit(host, &dock.card, &shown.panel.content, dpi, (x, y))?;
            Some((shown.panel.clone(), hit))
        });
        dock.card.menu_down = dock.card.menu.is_some();
    });
}

fn continue_card_press<H: DockHost>(host: &H, x: i32, y: i32) {
    let item = host.state(|dock, _| {
        let press = dock.card.press.as_mut().filter(|press| !press.dragged)?;
        // SAFETY: GetSystemMetrics takes only an index and reads system state.
        let (reach_x, reach_y) =
            unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
        if (x - press.origin.0).abs() < reach_x.max(1)
            && (y - press.origin.1).abs() < reach_y.max(1)
        {
            return None;
        }
        press.dragged = true;
        Some(press.item.clone())
    });
    let Some(item) = item else {
        return;
    };
    set_card_pressed(host, false);
    set_card_hit(host, None);
    host.drag_out(item);
}

fn end_card_press<H: DockHost>(host: &H) -> bool {
    host.state(|dock, _| dock.card.press.take())
        .is_some_and(|press| press.dragged)
}

fn on_card_click<H: DockHost>(host: &H, x: i32, y: i32) {
    // A press on a notice stays a notice click when another card took its place: nothing there was
    // pressed.
    let notice = host.state(|dock, _| {
        dock.card.notice_press.is_some()
            || dock.card.shown.as_ref().is_some_and(|shown| shown.notice)
    });
    if notice {
        on_notice_click(host, x, y);
        return;
    }
    // As for a notice: only the card and the button the press went down on answer the release, so a card
    // that took its place in between is not answered by it.
    let found = host.state(|dock, _| {
        let down = dock.card.card_down.take();
        let shown = dock.card.shown.as_ref()?;
        let dpi = dock.dpi_of(shown.key)?;
        let hit = card_hit(host, &dock.card, &shown.panel.content, dpi, (x, y))?;
        down.filter(|(panel, at)| *panel == shown.panel && *at == hit)?;
        let action = shown.panel.action(hit)?;
        Some((action, layout::cell_at(shown.cell)))
    });
    if let Some((action, cell)) = found {
        host.card_clicked(cell, action);
        host.state(|dock, _| {
            dock.card.hover = false;
            dock.card.hit = None;
            dock.card.popup_hover_sent = false;
        });
    }
}

fn on_notice_click<H: DockHost>(host: &H, x: i32, y: i32) {
    // A notice is answered only from the card and the button the press went down on. A release with no
    // press on a notice, after the card changed under the pointer, or on another button, answers nothing.
    let pressed = host.state(|dock, _| {
        let pressed = dock.card.notice_press.take();
        let shown = dock.card.shown.as_ref();
        pressed
            .filter(|(panel, _)| shown.is_some_and(|shown| shown.notice && shown.panel == *panel))
    });
    let Some((drawn, pressed_hit)) = pressed else {
        return;
    };
    let (hit, update_drawn) = host.state(|dock, _| {
        let shown = dock.card.shown.as_ref();
        let update_drawn = shown.is_some_and(|s| s.update);
        let dpi = shown.and_then(|s| dock.dpi_of(s.key));
        let hit = shown
            .zip(dpi)
            .and_then(|(shown, dpi)| card_hit(host, &dock.card, &shown.panel.content, dpi, (x, y)));
        (hit, update_drawn)
    });
    if hit != pressed_hit {
        return;
    }
    host.notice_clicked_on(Some(&drawn), hit, update_drawn);
    host.state(|dock, _| {
        dock.card.hover = false;
        dock.card.hit = None;
    });
    sync(host);
}

/// Opens the menu of the panel `hwnd` at the pointer.
pub fn open_menu<H: DockHost>(host: &H, hwnd: HWND) {
    let key = hwnd_key(hwnd);
    let found = host.state(|dock, _| {
        let panel = dock.panels.iter().find(|p| p.window.key() == key)?;
        Some((
            panel.slot.dpi,
            monitors::work_area(panel.bounds),
            panel.slot.edge,
        ))
    });
    let Some((dpi, monitor, edge)) = found else {
        return;
    };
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
    let (menu_width, menu_height) = render::menu_size(dpi);
    let (x, y) = layout::card_origin(
        edge,
        (rect.left, rect.top, rect.right, rect.bottom),
        if edge.is_vertical() {
            cursor.y
        } else {
            cursor.x
        },
        (menu_width, menu_height),
        (layout::CARD_GAP * layout::scale(dpi)).round() as i32,
        (monitor.left, monitor.top, monitor.right, monitor.bottom),
    );
    let Some(card_key) = ensure_card(host) else {
        return;
    };
    let Some(canvas) = host.with_text(|text| render::render_menu(dpi, text)) else {
        return;
    };
    host.state(|dock, _| {
        dock.ui.hover = None;
        dock.card.shown = None;
        dock.card.menu = Some((
            key,
            RECT {
                left: x,
                top: y,
                right: x + menu_width,
                bottom: y + menu_height,
            },
        ));
    });
    let card = hwnd_from_key(card_key);
    if let Err(error) = present(card, &canvas, Some((x, y))) {
        (H::WIN32_ERROR)("UpdateLayeredWindow", &error, "menu");
        host.state(|dock, _| dock.card.menu = None);
        return;
    }
    dock::hide_or_show::<H>(card, false, "open_menu");
    if let Some(controller) = host.controller() {
        timer::set(controller, H::MENU_TIMER, H::MENU_POLL_MS);
    }
}

fn close_menu<H: DockHost>(host: &H) {
    {
        host.state(|dock, _| {
            dock.card.menu = None;
            dock.card.menu_hot = false;
        });
    }
    stop_menu_timer(host);
    hide(host);
    sync(host);
}

/// One poll of the menu: a button down outside it closes it.
pub fn menu_tick<H: DockHost>(host: &H) {
    let menu = host.state(|dock, _| dock.card.menu);
    let Some((_, rect)) = menu else {
        stop_menu_timer(host);
        return;
    };
    let mut cursor = POINT::default();
    // SAFETY: `cursor` is a live local POINT that the call writes.
    if unsafe { GetCursorPos(&mut cursor) }.is_err() {
        return;
    }
    // SAFETY: the call takes only a virtual-key code and reads the key state; no pointers.
    let pressed = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
        .iter()
        .any(|button| unsafe { GetAsyncKeyState(button.0 as i32) } < 0);
    let inside = cursor.x >= rect.left
        && cursor.x < rect.right
        && cursor.y >= rect.top
        && cursor.y < rect.bottom;
    if pressed && !inside {
        close_menu(host);
    }
}

/// The window procedure of [`CardHost::CARD_CLASS`].
pub extern "system" fn card_proc<H: DockHost>(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let began = Instant::now();
    let result = card_proc_dispatch(&H::HOST, hwnd, message, wparam, lparam);
    H::HOST
        .stalls()
        .message_done("card", message, wparam.0, began);
    result
}

fn card_proc_dispatch<H: DockHost>(
    host: &H,
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Windows calls this window procedure on the thread that owns the window with its own `hwnd`,
    // `message` and parameters, and `hwnd` stays live for the call. The Win32 calls below take that handle,
    // a loaded system cursor or locals of this function (`cursor` is a live POINT that GetCursorPos and
    // ScreenToClient read and write); no caller pointer is read, and DefWindowProcW gets the procedure's own
    // arguments back unchanged.
    unsafe {
        match message {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_NCHITTEST => {
                let (menu_open, shown) = host.state(|dock, _| {
                    (
                        dock.card.menu.is_some(),
                        dock.card.shown.as_ref().map(|c| (c.cell, c.notice)),
                    )
                });
                let takes_pointer = menu_open
                    || shown.is_some_and(|(cell, notice)| {
                        notice || layout::cell_at(cell).is_some_and(|cell| host.takes_pointer(cell))
                    });
                return if takes_pointer {
                    LRESULT(HTCLIENT as isize)
                } else {
                    LRESULT(HTTRANSPARENT as isize)
                };
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                if !ValidateRect(Some(hwnd), None).as_bool() {
                    (H::LAST_ERROR)("ValidateRect", "card_proc_dispatch");
                }
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                if host.state(|dock, _| dock.card.menu.is_none()) {
                    on_card_mouse_move(host, hwnd);
                    let (x, y) = lparam_point(lparam);
                    set_card_hit(host, card_hit_at(host, x, y));
                    if wparam.0 & 0x1 != 0 {
                        continue_card_press(host, x, y);
                    }
                } else {
                    on_menu_mouse_move(host, hwnd);
                }
                return LRESULT(0);
            }
            WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT => {
                let mut cursor = POINT::default();
                let menu_closed = host.state(|dock, _| dock.card.menu.is_none());
                let over = menu_closed
                    && GetCursorPos(&mut cursor).is_ok()
                    && ScreenToClient(hwnd, &mut cursor).as_bool()
                    && card_hit_at(host, cursor.x, cursor.y).is_some();
                let shape = if over { IDC_HAND } else { IDC_ARROW };
                if let Ok(handle) = LoadCursorW(None, shape) {
                    SetCursor(Some(handle));
                }
                return LRESULT(1);
            }
            MSG_MOUSELEAVE => {
                // The window takes no capture, so a release outside it is never seen: a press that
                // left must not be finished by a later release that was dragged in.
                host.state(|dock, _| {
                    dock.card.notice_press = None;
                    dock.card.card_down = None;
                    dock.card.menu_down = false;
                });
                if host.state(|dock, _| dock.card.menu.is_some()) {
                    host.state(|dock, _| dock.card.tracking = false);
                    set_card_pressed(host, false);
                    set_menu_hot(host, false);
                    return LRESULT(0);
                }
                set_card_pressed(host, false);
                set_card_hit(host, None);
                on_card_mouse_leave(host);
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                set_card_pressed(host, true);
                let (x, y) = lparam_point(lparam);
                begin_card_press(host, x, y);
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                let notches = i32::from((wparam.0 >> 16) as u16 as i16) / 120;
                if notches != 0 && host.scrolled(-notches) {
                    sync(host);
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                set_card_pressed(host, false);
                if end_card_press(host) {
                    return LRESULT(0);
                }
                let menu_open = host.state(|dock, _| dock.card.menu.is_some());
                if menu_open {
                    // A release with no press on the menu chooses nothing.
                    if !host.state(|dock, _| std::mem::take(&mut dock.card.menu_down)) {
                        return LRESULT(0);
                    }
                    close_menu(host);
                    if let Some(controller) = host.controller()
                        && let Err(error) =
                            PostMessageW(Some(controller), WM_CLOSE, WPARAM(0), LPARAM(0))
                    {
                        (H::WIN32_ERROR)("PostMessageW", &error, "card_menu_dismiss");
                    }
                } else {
                    let (x, y) = lparam_point(lparam);
                    on_card_click(host, x, y);
                }
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}
