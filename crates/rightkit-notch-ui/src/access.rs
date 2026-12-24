//! The UI Automation tree of a docked notch and its card: the ids, attributes and values a
//! screen reader or a test reads. The host supplies the words that are shown or matched.

use crate::card::{DeviceState, Item, Row, device_state};
use crate::card_window::{Cards, Shown};
use crate::cells::TransferReading;
use crate::gauges::{self, Gauge, RingRole, RingRoles, Severity, TransferState};
use crate::layout::{self, CellView, Edge};
use crate::{host, render};
use rightkit_a11y_win::{Bounds, Element, Kind, Tree, shown_key, square};
use rightkit_win_ui::surface::TextPainter;

const GLYPH_HALF: f32 = 7.0;

/// The words the tree shows or recognises.
#[derive(Clone, Copy, Debug)]
pub struct Words<'a> {
    pub tools: &'a str,
    pub send: &'a str,
    /// The two button labels that make a popup a file offer.
    pub accept: &'a str,
    pub decline: &'a str,
    pub rows: &'a [RowName<'a>],
}

/// A row of a gauge's card whose id ends in `name` when its lower-cased label holds `contains`.
#[derive(Clone, Copy, Debug)]
pub struct RowName<'a> {
    pub gauge: Gauge,
    pub contains: &'a str,
    pub name: &'a str,
}

/// The docked notch being described.
#[derive(Clone, Copy, Debug)]
pub struct Notch<'a> {
    /// The window's top left on screen.
    pub origin: (i32, i32),
    pub edge: Edge,
    pub dpi: u32,
    /// Where a ring turns watch and critical, in thousandths.
    pub watch_milli: u16,
    pub critical_milli: u16,
    pub transfer: TransferReading,
    pub transfer_label: &'a str,
    pub words: Words<'a>,
}

fn gauge_id(gauge: Gauge) -> String {
    match gauge {
        Gauge::Cpu => "system".to_string(),
        Gauge::Disk => "disks".to_string(),
        Gauge::Claude => "claude".to_string(),
        Gauge::Codex => "codex".to_string(),
        Gauge::Send => "send".to_string(),
        Gauge::Tools => "tools".to_string(),
        Gauge::Profile(index) => format!("profile{index}"),
        Gauge::Account(index) => format!("account{index}"),
    }
}

fn provider_of(gauge: Gauge) -> &'static str {
    match gauge {
        Gauge::Codex => "codex",
        Gauge::Claude | Gauge::Profile(_) | Gauge::Account(_) => "claude",
        Gauge::Cpu | Gauge::Disk | Gauge::Send | Gauge::Tools => "system",
    }
}

fn role_name(role: RingRole) -> &'static str {
    match role {
        RingRole::Session => "five_hour",
        RingRole::Weekly => "weekly",
        RingRole::DailyPace => "daily_pace",
        RingRole::Memory => "memory",
        RingRole::Processor => "cpu",
        RingRole::DiskExternal => "disk_external",
        RingRole::DiskStartup => "disk_startup",
        RingRole::DiskOther => "disk_other",
    }
}

fn band_name(severity: Severity) -> &'static str {
    match severity {
        Severity::Ample => "green",
        Severity::Watch => "orange",
        Severity::Critical => "red",
    }
}

fn reading_bounds(
    notch: &Notch<'_>,
    text: &mut TextPainter,
    centre: (f32, f32),
    reading: &str,
) -> Option<Bounds> {
    let scale = layout::scale(notch.dpi);
    let (mask, x, y) = render::place_reading(text, reading, centre, notch.edge, scale)?;
    if mask.width == 0 || mask.height == 0 {
        return None;
    }
    let left = notch.origin.0 + x;
    let top = notch.origin.1 + y;
    Some([
        left,
        top,
        left + mask.width as i32,
        top + mask.height as i32,
    ])
}

/// The blurred surface behind a notch that is not solid.
pub fn add_surface(tree: &mut Tree, bounds: Bounds, style: &str) {
    tree.add(
        None,
        Element::new("notch.surface.blur", Kind::Image, bounds).named(style),
    );
}

/// The folded notch.
pub fn add_pill(tree: &mut Tree, bounds: Bounds, name: &str) {
    tree.add(
        None,
        Element::new("notch.pill", Kind::Button, bounds).named(name),
    );
}

/// The cell at `index`: its ring or button, the second ring, the reading and the mark.
/// `with_text` lends the text painter the reading is measured with.
pub fn add_gauge(
    tree: &mut Tree,
    notch: &Notch<'_>,
    index: usize,
    gauge: Gauge,
    view: &CellView,
    roles: RingRoles,
    with_text: impl FnOnce(&mut dyn FnMut(&mut TextPainter)),
) {
    let scale = layout::scale(notch.dpi);
    let centre = layout::ring_center(notch.edge, index, notch.dpi);
    let main_bounds = square(centre, layout::RING / 2.0 * scale, notch.origin);
    match gauge {
        Gauge::Tools => {
            let tools = tree.add(
                None,
                Element::new("notch.tools", Kind::Button, main_bounds)
                    .named(notch.words.tools)
                    .attr("index", index),
            );
            add_logo(tree, notch, tools, gauge, view, centre);
            return;
        }
        Gauge::Send => {
            add_transfer(tree, notch, index, view, centre, main_bounds);
            return;
        }
        _ => {}
    }
    let provider = provider_of(gauge);
    let group = tree.add(
        None,
        Element::new("notch.gauge", Kind::Group, main_bounds)
            .named(gauge_id(gauge))
            .attr("id", gauge_id(gauge))
            .attr("index", index)
            .attr("provider", provider)
            .attr("stale", view.stale)
            .attr("blocked", view.blocked),
    );
    let mut text_bounds = None;
    if let Some(reading) = &view.reading {
        with_text(&mut |text| text_bounds = reading_bounds(notch, text, centre, reading));
    }
    let weekly = host::weekly_ring();
    let second_half = layout::second_ring_radius(weekly)
        .map(|radius| (radius + layout::WEEKLY_STROKE / 2.0) * scale);
    let rings = [(roles.0, view.main, true), (roles.1, view.inner, false)];
    for (role, value, main) in rings {
        let (Some(role), Some(percent)) = (role.map(role_name), value) else {
            continue;
        };
        let bounds = match (main, second_half) {
            (true, _) => main_bounds,
            (false, Some(half)) => square(centre, half, notch.origin),
            (false, None) => continue,
        };
        let id = format!("notch.ring.{provider}.{role}");
        let severity =
            gauges::ring_severity(view, percent, main, notch.watch_milli, notch.critical_milli);
        let mut ring = Element::new(id, Kind::Progress, bounds)
            .named(role)
            .valued(percent.to_string())
            .attr("value", percent)
            .attr("band", band_name(severity))
            .attr("provider", provider)
            .attr("spinning", view.working && main)
            .attr("stale", view.stale);
        if !main {
            ring = ring
                .attr("second", true)
                .attr("placement", weekly.as_str())
                .attr("dashed", host::switch_on("weeklyRingDashed"));
        }
        if main && let Some(reading) = &view.reading {
            ring = if reading.contains('/') {
                ring.attr("pair", reading)
            } else {
                ring.attr("percent", reading)
            };
        }
        let text_id = format!("{}.text", ring.id);
        let ring = tree.add(Some(group), ring);
        if main
            && let Some(reading) = &view.reading
            && let Some(text_bounds) = text_bounds
        {
            tree.add(
                Some(ring),
                Element::new(text_id, Kind::Text, text_bounds)
                    .named(reading)
                    .valued(reading)
                    .attr("provider", provider)
                    .attr("role", role),
            );
        }
    }
    add_logo(tree, notch, group, gauge, view, centre);
}

fn add_logo(
    tree: &mut Tree,
    notch: &Notch<'_>,
    parent: usize,
    gauge: Gauge,
    view: &CellView,
    centre: (f32, f32),
) {
    let bounds = square(centre, GLYPH_HALF * layout::scale(notch.dpi), notch.origin);
    tree.add(
        Some(parent),
        Element::new("notch.logo", Kind::Image, bounds)
            .named(view.glyph)
            .attr("glyph", view.glyph)
            .attr("provider", provider_of(gauge))
            .attr("cell", gauge_id(gauge)),
    );
}

fn add_transfer(
    tree: &mut Tree,
    notch: &Notch<'_>,
    index: usize,
    view: &CellView,
    centre: (f32, f32),
    bounds: Bounds,
) {
    let transfer = notch.transfer;
    let state = match gauges::transfer_state(
        transfer.problem,
        transfer.held,
        transfer.complete,
        transfer.active,
    ) {
        TransferState::Problem => "problem",
        TransferState::Held => "held",
        TransferState::Complete => "complete",
        TransferState::Active => "active",
        TransferState::Idle => "idle",
    };
    let band = gauges::transfer_severity(view.band, transfer.problem).map_or("none", band_name);
    let mut element = Element::new("notch.ring.send", Kind::Progress, bounds)
        .named(notch.words.send)
        .attr("index", index)
        .attr("state", state)
        .attr("band", band)
        .attr("label", notch.transfer_label);
    if let Some(percent) = view.main {
        element = element.valued(percent.to_string()).attr("value", percent);
    }
    let send = tree.add(None, element);
    add_logo(tree, notch, send, Gauge::Send, view, centre);
}

fn slug(label: &str) -> String {
    label
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

fn row_id(words: &Words<'_>, scope: &str, label: &str) -> String {
    let lower = label.to_lowercase();
    let name = words
        .rows
        .iter()
        .find(|row| {
            lower.contains(row.contains) && scope == format!("notch.card.{}", gauge_id(row.gauge))
        })
        .map_or("row", |row| row.name);
    format!("{scope}.{name}")
}

fn add_rows(
    tree: &mut Tree,
    words: &Words<'_>,
    parent: usize,
    scope: &str,
    rows: &[Row],
    bounds: Bounds,
) {
    let line = |tree: &mut Tree, kind: Kind, label: &str, value: Option<&str>| {
        let mut element = Element::new(row_id(words, scope, label), kind, bounds)
            .named(label)
            .attr("bounds", "card");
        if let Some(value) = value {
            element = element
                .valued(value)
                .attr("text", format!("{label} {value}"));
        } else {
            element = element.attr("text", label);
        }
        tree.add(Some(parent), element);
    };
    for row in rows {
        match row {
            Row::Pair { label, value } => line(tree, Kind::Text, label, Some(value.as_str())),
            Row::Meter {
                label,
                trailing,
                fraction,
                summary,
                ..
            } => {
                let value = format!("{trailing} {summary}").trim().to_string();
                line(tree, Kind::Progress, label, Some(value.as_str()));
                if let Some(fraction) = fraction
                    && let Some(last) = tree.last_mut()
                {
                    last.attrs
                        .push(("value".to_string(), gauges::percent(*fraction).to_string()));
                }
                if scope == "notch.card.send"
                    && let Some(last) = tree.last_mut()
                {
                    last.id = "notch.send.queued".to_string();
                    last.attrs.push((
                        "state".to_string(),
                        if fraction.is_some() {
                            "active"
                        } else {
                            "waiting"
                        }
                        .to_string(),
                    ));
                }
            }
            Row::Group { title, rows } => {
                let group = tree.add(
                    Some(parent),
                    Element::new(format!("{scope}.group"), Kind::Group, bounds)
                        .named(title)
                        .attr("bounds", "card"),
                );
                add_rows(tree, words, group, scope, rows, bounds);
            }
            Row::Note(text) | Row::Text(text) | Row::Alert(text) | Row::Waiting(text) => {
                line(tree, Kind::Text, text, None);
            }
            Row::Tinted { text, .. } => line(tree, Kind::Text, text, None),
            Row::Button { label, detail, .. } => {
                line(tree, Kind::Button, label, Some(detail.as_str()));
            }
            Row::Pills(pills) => {
                for pill in pills {
                    tree.add(
                        Some(parent),
                        Element::new(
                            format!("notch.tools.{}", slug(&pill.label)),
                            Kind::Button,
                            bounds,
                        )
                        .named(&pill.label)
                        .attr("bounds", "card"),
                    );
                }
            }
            Row::Buttons { buttons, .. } => {
                for button in buttons {
                    line(tree, Kind::Button, &button.label, None);
                }
            }
            Row::Device { alias, model, .. } => {
                tree.add(
                    Some(parent),
                    Element::new("notch.send.device", Kind::Button, bounds)
                        .named(alias)
                        .valued(model)
                        .attr("bounds", "card"),
                );
            }
            Row::Session {
                name, status, busy, ..
            } => {
                line(tree, Kind::Text, name, Some(status.as_str()));
                if let Some(last) = tree.last_mut() {
                    last.attrs.push(("busy".to_string(), busy.to_string()));
                }
            }
            Row::File { name, .. } => line(tree, Kind::Text, name, None),
            Row::Tiles(items) => add_tiles(tree, parent, items, bounds),
            _ => {}
        }
    }
}

fn add_tiles(tree: &mut Tree, parent: usize, items: &[Item], bounds: Bounds) {
    for item in items {
        let element = match item {
            Item::Device {
                name,
                detail,
                enabled,
                default,
                offline,
                ..
            } => {
                let state = match device_state(*offline, *enabled, *default) {
                    DeviceState::Offline => "offline",
                    DeviceState::Disabled => "disabled",
                    DeviceState::Default => "default",
                    DeviceState::Ready => "ready",
                };
                Element::new("notch.send.device", Kind::Button, bounds)
                    .named(name)
                    .valued(detail)
                    .attr("state", state)
                    .attr("default", *default)
            }
            Item::Text(text) => {
                Element::new("notch.send.received", Kind::ListItem, bounds).named(text)
            }
            Item::File(path) => {
                Element::new("notch.send.received", Kind::ListItem, bounds).named(path)
            }
        };
        tree.add(Some(parent), element.attr("bounds", "card"));
    }
}

fn is_incoming(words: &Words<'_>, rows: &[Row]) -> bool {
    rows.iter().any(|row| match row {
        Row::Buttons { buttons, .. } => {
            let has = |word: &str| buttons.iter().any(|button| button.label == word);
            has(words.accept) && has(words.decline)
        }
        _ => false,
    })
}

/// The card on show: a toast for a notice or a popup, else the pane of its cell. `notice` names
/// the kind and level of the notice up, asked only for a notice that is not the update's.
pub fn add_card<A>(
    tree: &mut Tree,
    words: &Words<'_>,
    shown: &Shown<A>,
    bounds: Bounds,
    notice: impl FnOnce() -> Option<(&'static str, &'static str)>,
) {
    let content = &shown.panel.content;
    if shown.notice || shown.popup {
        let source = if shown.update {
            "update"
        } else if shown.notice {
            "notice"
        } else {
            "popup"
        };
        let mut toast = Element::new("notch.toast", Kind::Group, bounds)
            .named(&content.title)
            .attr("source", source);
        if let Some(subtitle) = &content.subtitle {
            toast = toast.valued(subtitle);
        }
        if shown.notice
            && !shown.update
            && let Some((kind, level)) = notice()
        {
            toast = toast.attr("kind", kind);
            let toast = tree.add(None, toast);
            if kind.starts_with("drive_") {
                tree.add(
                    Some(toast),
                    Element::new("notch.alert", Kind::Group, bounds)
                        .named(&content.title)
                        .attr("kind", kind)
                        .attr("level", level),
                );
            }
            add_rows(tree, words, toast, "notch.toast", &content.rows, bounds);
            return;
        }
        let toast = tree.add(None, toast);
        add_rows(tree, words, toast, "notch.toast", &content.rows, bounds);
        if shown.popup && is_incoming(words, &content.rows) {
            let mut incoming = Element::new("notch.send.incoming", Kind::Group, bounds)
                .named(&content.title)
                .attr("state", "pending")
                .attr("bounds", "card");
            if let Some(subtitle) = &content.subtitle {
                incoming = incoming.valued(subtitle);
            }
            tree.add(Some(toast), incoming);
        }
        return;
    }
    let name = layout::cell_at(shown.cell)
        .and_then(Gauge::from_notch_cell)
        .map_or_else(|| "cell".to_string(), gauge_id);
    let card = tree.add(
        None,
        Element::new("notch.card", Kind::Pane, bounds)
            .named(&content.title)
            .attr("cell", &name),
    );
    let scope = format!("notch.card.{name}");
    let inner = tree.add(
        Some(card),
        Element::new(scope.clone(), Kind::Group, bounds).named(&content.title),
    );
    add_rows(tree, words, inner, &scope, &content.rows, bounds);
}

/// [`add_card`] for the card hanging from the notch `window`, while its window is visible.
pub fn add_shown_card<A>(
    tree: &mut Tree,
    words: &Words<'_>,
    cards: &Cards<A>,
    window: isize,
    notice: impl FnOnce() -> Option<(&'static str, &'static str)>,
) {
    if let Some(shown) = cards.shown.as_ref().filter(|shown| shown.key == window)
        && let Some(bounds) = cards.window_key().and_then(shown_key)
    {
        add_card(tree, words, shown, bounds, notice);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::{Button, CardContent, Panel};
    use rightkit_win_ui::glyphs::Symbol;
    use rightkit_win_ui::raii::OwnedWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, WINDOW_STYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
    };
    use windows::core::w;

    const WORDS: Words<'static> = Words {
        tools: "Tools",
        send: "Send",
        accept: "Accept",
        decline: "Decline",
        rows: &[],
    };

    fn notch(transfer: TransferReading) -> Notch<'static> {
        Notch {
            origin: (0, 0),
            edge: Edge::Top,
            dpi: 96,
            watch_milli: 700,
            critical_milli: 900,
            transfer,
            transfer_label: "1 of 2",
            words: WORDS,
        }
    }

    fn view(main: Option<u8>, inner: Option<u8>) -> CellView {
        CellView {
            glyph: "mark",
            main,
            inner,
            stale: false,
            problem: false,
            blocked: false,
            band: None,
            provider: false,
            reading: None,
            warn: false,
            burst: Vec::new(),
            badge: None,
            working: false,
            turn: 0,
            pressed_in: false,
        }
    }

    fn shown(rows: Vec<Row>, popup: bool, notice: bool) -> Shown<()> {
        Shown {
            key: 1,
            cell: usize::MAX,
            panel: Panel::new(CardContent::plain("Title", rows)),
            popup,
            notice,
            update: false,
        }
    }

    fn ids(tree: &Tree) -> Vec<&str> {
        tree.items().iter().map(|item| item.id.as_str()).collect()
    }

    /// A blank card window off every screen's usual area, destroyed on drop.
    fn window(style: WINDOW_STYLE) -> OwnedWindow {
        // SAFETY: a system class and static strings; no parent, menu or creation data.
        let made = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!(""),
                WS_POPUP | style,
                -4000,
                -4000,
                40,
                20,
                None,
                None,
                None,
                None,
            )
        };
        OwnedWindow::adopt(made.expect("a window"))
    }

    #[test]
    fn a_card_is_in_the_tree_only_while_its_window_shows_for_that_notch() {
        let added = |cards: &Cards<()>, notch: isize| {
            let mut tree = Tree::new();
            add_shown_card(&mut tree, &WORDS, cards, notch, || None);
            tree.items().len()
        };
        let mut cards = Cards::<()>::new();
        cards.shown = Some(shown(vec![Row::Note("Low".into())], true, false));
        assert_eq!(added(&cards, 1), 0, "no card window yet");
        cards.window = Some(window(WINDOW_STYLE(0)));
        assert_eq!(added(&cards, 1), 0, "hidden");
        cards.window = Some(window(WS_VISIBLE));
        assert_eq!(added(&cards, 1), 2);
        assert_eq!(added(&cards, 2), 0, "another notch's card");
        cards.shown = None;
        assert_eq!(added(&cards, 1), 0);
    }

    #[test]
    fn a_popup_offering_a_file_says_so() {
        let offer = Row::Buttons {
            buttons: vec![
                Button::new("Accept", Symbol::Check),
                Button::new("Decline", Symbol::Xmark),
            ],
            close: true,
        };
        let mut tree = Tree::new();
        let card = shown(vec![offer], true, false);
        add_card(&mut tree, &WORDS, &card, [0; 4], || None);
        assert_eq!(
            ids(&tree),
            [
                "notch.toast",
                "notch.toast.row",
                "notch.toast.row",
                "notch.send.incoming"
            ]
        );
    }

    #[test]
    fn a_drive_notice_carries_its_alert() {
        let mut tree = Tree::new();
        let card = shown(vec![Row::Note("Low".into())], false, true);
        add_card(&mut tree, &WORDS, &card, [0; 4], || {
            Some(("drive_full", "90"))
        });
        assert_eq!(
            ids(&tree),
            ["notch.toast", "notch.alert", "notch.toast.row"]
        );
    }

    #[test]
    fn rows_are_named_by_what_they_say_on_their_own_card() {
        let rows = [RowName {
            gauge: Gauge::Cpu,
            contains: "free",
            name: "free",
        }];
        let words = Words {
            rows: &rows,
            ..WORDS
        };
        assert_eq!(
            row_id(&words, "notch.card.system", "Free memory"),
            "notch.card.system.free"
        );
        assert_eq!(
            row_id(&words, "notch.card.disks", "Free space"),
            "notch.card.disks.row"
        );
        assert_eq!(slug("Paste last"), "paste_last");
    }

    #[test]
    fn a_queued_transfer_row_says_whether_it_runs() {
        let mut tree = Tree::new();
        let row = Row::Meter {
            label: "Photo".into(),
            trailing: "1 MB".into(),
            fraction: Some(0.5),
            summary: String::new(),
            ramp: false,
        };
        add_rows(&mut tree, &WORDS, 0, "notch.card.send", &[row], [0; 4]);
        assert_eq!(ids(&tree), ["notch.send.queued"]);
        let help = tree.items()[0].help();
        assert!(help.contains("value=50"));
        assert!(help.contains("state=active"));
    }

    #[test]
    fn a_usage_cell_has_a_ring_for_each_reading() {
        let roles = (Some(RingRole::Session), Some(RingRole::Weekly));
        let mut tree = Tree::new();
        let both = view(Some(40), Some(70));
        let notch = notch(TransferReading::default());
        add_gauge(&mut tree, &notch, 0, Gauge::Claude, &both, roles, |_| {});
        assert_eq!(
            ids(&tree),
            [
                "notch.gauge",
                "notch.ring.claude.five_hour",
                "notch.ring.claude.weekly",
                "notch.logo"
            ]
        );
        let second = tree.items()[2].help();
        assert!(second.contains("value=70"));
        assert!(second.contains("second=true"));
        assert!(second.contains("placement=inside"));
        assert!(second.contains("dashed=false"));

        let mut tree = Tree::new();
        let one = view(Some(40), None);
        add_gauge(&mut tree, &notch, 0, Gauge::Claude, &one, roles, |_| {});
        assert_eq!(
            ids(&tree),
            ["notch.gauge", "notch.ring.claude.five_hour", "notch.logo"]
        );
    }

    #[test]
    fn the_transfer_cell_says_where_it_stands() {
        let mut tree = Tree::new();
        let running = notch(TransferReading {
            active: true,
            ..TransferReading::default()
        });
        let cell = view(Some(40), None);
        add_gauge(
            &mut tree,
            &running,
            2,
            Gauge::Send,
            &cell,
            (None, None),
            |_| {},
        );
        assert_eq!(ids(&tree), ["notch.ring.send", "notch.logo"]);
        let help = tree.items()[0].help();
        assert!(help.contains("index=2"));
        assert!(help.contains("state=active"));
        assert!(help.contains("band=none"));
        assert!(help.contains("label=1 of 2"));
        assert!(help.contains("value=40"));

        let mut tree = Tree::new();
        let broken = notch(TransferReading {
            active: true,
            problem: true,
            ..TransferReading::default()
        });
        add_gauge(
            &mut tree,
            &broken,
            2,
            Gauge::Send,
            &cell,
            (None, None),
            |_| {},
        );
        let help = tree.items()[0].help();
        assert!(help.contains("state=problem"));
        assert!(help.contains("band=orange"));
    }
}
