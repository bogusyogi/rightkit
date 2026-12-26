//! Hover card content: the key numbers behind each ring (same information as the Mac
//! hover cards). Pure data; `render.rs` draws it. Unknown values read `--`.

use crate::layout::Edge;
use rightkit_win_ui::glyphs::{Glyph, Symbol, Tile};

/// The icon beside a card's title (the Mac's provider glyph); drawn by `render.rs`. Which
/// glyph a card carries is the host's choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mark {
    /// No icon.
    #[default]
    None,
    /// This glyph.
    Glyph(Glyph),
}

/// The speech-bubble tail: the notch's `edge` (the tail leaves the card on the side facing
/// it) and how far, in device pixels along the card's own axis, it sits from the card's
/// middle so its point stays on the hovered ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tail {
    pub edge: Edge,
    pub offset: i32,
}

/// Colour of a tinted line or a status dot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Amber: a caveat.
    Warning,
    /// Green: all well.
    Good,
    /// Red: stopped.
    Critical,
}

/// The large icon a card leads with, beside its title block.
#[derive(Clone, Debug, PartialEq)]
pub enum Lead {
    /// A colour icon the renderer draws itself.
    Tile(Tile),
    /// The shell's icon for this file when it has one (live cards), else the package tile.
    File(String),
    /// A symbol on a dim disc (a transfer card); `problem` draws it in the warning colour.
    Disc { symbol: Symbol, problem: bool },
    /// A ring's own glyph (the provider's mark, the drive), in red when `problem`.
    Glyph { glyph: Glyph, problem: bool },
}

/// A round button in the header's top right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Head {
    /// Look again. No card builds it now (the Send picker has a "Look again" pill); kept
    /// until `render.rs` drops its arm for it.
    #[allow(dead_code)]
    Refresh,
    /// Sync (SF Symbols' `arrow.triangle.2.circlepath`, as on the Mac).
    Sync,
    /// A scan is running: a spinner where Refresh would be.
    Scanning,
    /// The round close.
    Close,
    /// A bare small cross with no disc (the alert card's dismiss).
    Dismiss,
}

/// One pill of a button row.
#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    pub label: String,
    pub symbol: Option<Symbol>,
    /// A card glyph (a mark, not a symbol) in the symbol's place: the drive alert's "Open
    /// Storage" leads with the drive. `symbol` wins when both are set.
    pub glyph: Option<Glyph>,
    /// A spinner where the symbol would be, and no press: the Mac's "Look again" while a scan
    /// runs. `render.rs` draws it (animated) in place of `symbol`.
    pub busy: bool,
}

impl Button {
    pub fn new(label: impl Into<String>, symbol: Symbol) -> Self {
        Self {
            label: label.into(),
            symbol: Some(symbol),
            glyph: None,
            busy: false,
        }
    }
}

/// What the pointer is over on a card: a header button, or a row's button (index 0 for a
/// row that is one button itself, such as a device).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Head(usize),
    Row(usize, usize),
}

/// Which of a card's buttons are live (have an action): per header button, and per row per
/// button. A dead one reads dimmed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Live {
    pub head: Vec<bool>,
    pub rows: Vec<Vec<bool>>,
}

impl Live {
    pub fn row(&self, row: usize, button: usize) -> bool {
        self.rows
            .get(row)
            .and_then(|buttons| buttons.get(button))
            .copied()
            .unwrap_or(false)
    }
}

/// One pill of a `Row::Pills`.
#[derive(Clone, Debug, PartialEq)]
pub struct Pill {
    pub symbol: Symbol,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// Label on the left, quieter value on the right (a device on the Send card is one such
    /// row with an action).
    Pair { label: String, value: String },
    /// An agent session: a status ring (turning while `busy`, a half ring in the watch colour
    /// while `waiting` on the person, a closed ring otherwise, the Mac's `StatusRing`), the
    /// session's name, and a quieter status at the right.
    Session {
        name: String,
        status: String,
        busy: bool,
        waiting: bool,
    },
    /// A full-width button plate, the Mac's "Copy last" and "Paste clipboard" rows: an optional
    /// symbol, the label, and a quieter detail at the right. Without a detail the symbol and
    /// label sit in the plate's middle. Whatever does not fit is cut with an ellipsis.
    Button {
        symbol: Option<Symbol>,
        label: String,
        detail: String,
    },
    /// A row of the Tools card's pill grid: one or two equal pills, each a symbol and a label
    /// centred in its plate (the Mac's `sendBarButton` in a two-column grid).
    Pills(Vec<Pill>),
    /// One metered window: label and trailing text on a line, a bar (none without a share),
    /// then the summary line.
    Meter {
        label: String,
        trailing: String,
        fraction: Option<f32>,
        summary: String,
        /// A usage window: its bar follows the colour transition setting.
        ramp: bool,
    },
    /// A model's or feature's own limits (the Mac's grouped box): its title in bold over a
    /// rounded inset box holding `Meter` rows.
    Group { title: String, rows: Vec<Row> },
    /// Secondary-ink paragraph.
    Note(String),
    /// Primary-ink paragraph.
    Text(String),
    /// Critical-ink line that says the subject is stopped (a spent limit).
    Alert(String),
    /// A line in a tone (the amber caveat under a disk image's detail).
    Tinted { text: String, tone: Tone },
    /// Side-by-side pills, then an optional round close.
    Buttons { buttons: Vec<Button>, close: bool },
    /// A bare progress bar; `None` is indeterminate.
    Progress(Option<f32>),
    /// A nearby device: its symbol, its name in bold, its model beneath and a send arrow.
    Device {
        symbol: Symbol,
        alias: String,
        model: String,
    },
    /// A file or picture on a card: its thumbnail (`the host thumbnail`, else the shell icon
    /// `fileicon::of`) and its name. A received file on the Send card's shelf (press, move to drag
    /// it out; a double-click opens it; on the shelf `name` carries the whole detail line, `"name · size · from <device> · <age>"`) and an image in the copy burst's hover preview.
    File { name: String, path: String },
    /// A spinner with a line beside it.
    Waiting(String),
    /// The Send hover card's tiles (#471): three to a row. Each slot is one tile: a received
    /// image as its thumbnail, text as a short preview, any other file as its icon, or a
    /// "Paste and send to" box for a computer.
    Tiles(Vec<Item>),
}

/// The one popup card up: sharing's first, then an installer's, a disk image's and the copy
/// burst's. The later ones are asked only when nothing came before.
pub fn popup_by_precedence<P>(
    sharing: Option<P>,
    installer: impl FnOnce() -> Option<P>,
    disk_image: impl FnOnce() -> Option<P>,
    copy_burst: impl FnOnce() -> Option<P>,
) -> Option<P> {
    sharing
        .or_else(installer)
        .or_else(disk_image)
        .or_else(copy_burst)
}

/// How a computer's box stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceState {
    Offline,
    Disabled,
    Default,
    Ready,
}

/// The state an [`Item::Device`]'s switches amount to, offline first.
pub fn device_state(offline: bool, enabled: bool, default: bool) -> DeviceState {
    if offline {
        DeviceState::Offline
    } else if !enabled {
        DeviceState::Disabled
    } else if default {
        DeviceState::Default
    } else {
        DeviceState::Ready
    }
}

/// One received item in a `Row::Tiles`.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A file on disk.
    File(String),
    /// A received message.
    Text(String),
    /// A "Paste and send to" box: a computer's symbol, name and "Default · Nearby" style line;
    /// dimmed when it cannot be pressed.
    Device {
        symbol: Symbol,
        name: String,
        detail: String,
        enabled: bool,
        /// The default computer: drawn with the 1 px light outline.
        default: bool,
        /// Not reachable: drawn at 40% like the Mac's.
        offline: bool,
    },
}

impl Row {
    /// How many things on the row can be pressed: its buttons, or the row itself.
    pub fn slots(&self) -> usize {
        match self {
            Row::Buttons { buttons, close } => buttons.len() + usize::from(*close),
            Row::Pills(pills) => pills.len(),
            Row::Tiles(items) => items.len(),
            _ => 1,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardContent {
    pub title: String,
    /// The large icon beside the title block: makes the card a banner (icon, then title,
    /// detail and the buttons at the bottom), like the Mac's disk image and update cards.
    pub lead: Option<Lead>,
    /// Round buttons at the header's top right, left to right.
    pub head: Vec<Head>,
    /// The wide card of the disk image and update cards.
    pub wide: bool,
    /// The detail line reads in the warning colour.
    pub problem: bool,
    /// The Mac's fixed card height, in DIPs, when it has one.
    pub height: Option<f32>,
    /// Quiet text on the title's line, at the right.
    pub accessory: Option<String>,
    /// Quiet line under the title (such as an account's plan).
    pub subtitle: Option<String>,
    pub mark: Mark,
    /// The header's round buttons sit centred on the title row without making the header
    /// taller (the Mac's provider cards, whose sync button shares the row with the title).
    pub inline_head: bool,
    /// The Send hover card: laid out in the Send metrics with whole-pixel heights.
    pub send: bool,
    pub tail: Option<Tail>,
    /// The update card's heavier progress bar (the Mac draws it 16 design px tall).
    pub heavy_bar: bool,
    pub rows: Vec<Row>,
    /// What is left of a toast that goes by itself, 1 to 0: drawn as the life ring round its
    /// × (liquid-motion pass §4). `None` for a card that stays until answered.
    pub life: Option<f32>,
    /// The Mac's `.working` mark: draw the small animated spinner as the toast's inline glyph in
    /// place of `lead`'s icon (`lead` stays `Some`, which keeps the toast layout).
    pub spinner: bool,
}

impl CardContent {
    /// A card with a title and rows and nothing else.
    pub fn plain(title: impl Into<String>, rows: Vec<Row>) -> Self {
        Self {
            title: title.into(),
            rows,
            ..Self::default()
        }
    }
}

/// Appends the meters of an account's windows: meters of one group share a titled box, and
/// `details` go before the first grouped window, or after the last window when none is grouped.
pub fn push_windows(
    rows: &mut Vec<Row>,
    windows: impl IntoIterator<Item = (Option<String>, Row)>,
    details: Vec<Row>,
) {
    let mut details = Some(details);
    for (group, meter) in windows {
        if group.is_some() {
            rows.extend(details.take().into_iter().flatten());
        }
        let shares_box = matches!(
            rows.last(),
            Some(Row::Group { title, .. }) if Some(title) == group.as_ref()
        );
        if let (true, Some(Row::Group { rows: inner, .. })) = (shares_box, rows.last_mut()) {
            inner.push(meter);
        } else if let Some(title) = group {
            rows.push(Row::Group {
                title,
                rows: vec![meter],
            });
        } else {
            rows.push(meter);
        }
    }
    rows.extend(details.into_iter().flatten());
}

/// A card and what each of its buttons does, `A` being the host's action. A button with no
/// action reads dimmed.
#[derive(Clone, Debug, PartialEq)]
pub struct Panel<A> {
    pub content: CardContent,
    pub actions: Vec<Vec<Option<A>>>,
    pub head: Vec<Option<A>>,
}

impl<A> Default for Panel<A> {
    fn default() -> Self {
        Self {
            content: CardContent::default(),
            actions: Vec::new(),
            head: Vec::new(),
        }
    }
}

impl<A: Clone> Panel<A> {
    pub fn new(content: CardContent) -> Self {
        let actions = content.rows.iter().map(|r| vec![None; r.slots()]).collect();
        let head = vec![None; content.head.len()];
        Self {
            content,
            actions,
            head,
        }
    }

    /// Gives every slot of the nth [`Row::Session`] the action of the nth process, where that
    /// session has one.
    pub fn session_actions(
        &mut self,
        processes: Vec<Option<(u32, u64)>>,
        action: impl Fn(u32, u64) -> A,
    ) {
        let rows = self
            .content
            .rows
            .iter()
            .zip(&mut self.actions)
            .filter(|(row, _)| matches!(row, Row::Session { .. }));
        for ((_, slots), process) in rows.zip(processes) {
            if let Some((pid, started_ms)) = process {
                slots.fill(Some(action(pid, started_ms)));
            }
        }
    }

    /// Gives every slot of row `row` the same action.
    pub fn fill_row(&mut self, row: usize, action: A) {
        if let Some(slots) = self.actions.get_mut(row) {
            slots.fill(Some(action));
        }
    }

    /// The first of the rows' actions that `pick` takes.
    pub fn first_of<T>(&self, pick: impl Fn(A) -> Option<T>) -> Option<T> {
        self.actions
            .iter()
            .flatten()
            .flatten()
            .cloned()
            .find_map(pick)
    }

    /// A press on a panel that asks a question, answered from the panel as it was drawn: the
    /// question it was drawn for and the answer under `hit`, `None` when the press was on no
    /// answer. `None` altogether when the panel asks nothing. Whatever holds the card's place by
    /// now is not looked at, so a press never answers a question the person did not see.
    pub fn drawn_answer<Q, C>(
        &self,
        hit: Option<Hit>,
        ask: impl Fn(A) -> Option<(Q, C)>,
    ) -> Option<(Q, Option<C>)> {
        let question = self.first_of(|action| ask(action).map(|(question, _)| question))?;
        let answer = hit
            .and_then(|hit| self.action(hit))
            .and_then(&ask)
            .map(|(_, answer)| answer);
        Some((question, answer))
    }

    pub fn row(&mut self, row: Row, action: Option<A>) {
        self.content.rows.push(row);
        self.actions.push(vec![action]);
    }

    pub fn buttons(&mut self, row: Row, actions: Vec<Option<A>>) {
        self.content.rows.push(row);
        self.actions.push(actions);
    }

    pub fn heads(&mut self, heads: Vec<(Head, Option<A>)>) {
        self.content.head = heads.iter().map(|(head, _)| *head).collect();
        self.head = heads.into_iter().map(|(_, action)| action).collect();
    }

    pub fn live(&self) -> Live {
        Live {
            head: self.head.iter().map(Option::is_some).collect(),
            rows: self
                .actions
                .iter()
                .map(|row| row.iter().map(Option::is_some).collect())
                .collect(),
        }
    }

    pub fn action(&self, hit: Hit) -> Option<A> {
        match hit {
            Hit::Head(index) => self.head.get(index).cloned().flatten(),
            Hit::Row(row, button) => self
                .actions
                .get(row)
                .and_then(|buttons| buttons.get(button))
                .cloned()
                .flatten(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    enum Action {
        Ask(u8, bool),
        Close,
    }

    fn ask(action: Action) -> Option<(u8, bool)> {
        match action {
            Action::Ask(question, answer) => Some((question, answer)),
            Action::Close => None,
        }
    }

    fn question(id: u8) -> Panel<Action> {
        let mut panel = Panel::default();
        panel.buttons(
            Row::Buttons {
                buttons: Vec::new(),
                close: true,
            },
            vec![
                Some(Action::Ask(id, true)),
                Some(Action::Ask(id, false)),
                Some(Action::Close),
            ],
        );
        panel
    }

    #[test]
    fn a_press_is_answered_from_the_panel_it_landed_on() {
        let panel = question(7);
        assert_eq!(
            panel.drawn_answer(Some(Hit::Row(0, 1)), ask),
            Some((7, Some(false)))
        );
        assert_eq!(
            panel.drawn_answer(Some(Hit::Row(0, 2)), ask),
            Some((7, None))
        );
        assert_eq!(panel.drawn_answer(None, ask), Some((7, None)));
    }

    #[test]
    fn a_panel_that_asks_nothing_has_no_answer() {
        let mut panel: Panel<Action> = Panel::default();
        panel.row(Row::Note("done".into()), Some(Action::Close));
        assert_eq!(panel.drawn_answer(Some(Hit::Row(0, 0)), ask), None);
    }

    #[test]
    fn a_filled_row_takes_the_action_in_every_slot() {
        let mut panel = question(1);
        panel.fill_row(0, Action::Close);
        assert_eq!(panel.actions, vec![vec![Some(Action::Close); 3]]);
        panel.fill_row(4, Action::Close);
        assert_eq!(panel.actions.len(), 1);
    }
}
