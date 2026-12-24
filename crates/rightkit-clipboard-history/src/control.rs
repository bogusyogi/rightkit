//! What the keys, the mouse and the menu do to an open clipboard browser. The host draws it,
//! lays it out and words it: it implements [`BrowserControl`] and keeps the windows.

use crate::browse::{self, Card, DatePick, Picked, Popover, typed_colour};
use crate::drag;
use crate::model::{self, Item, Kind, Snapshot, Status};
use crate::paste::Choice;
use crate::search::{self, Query, View};
use crate::strip::StripGeometry;
use std::time::{Duration, Instant};

/// The most characters of a board name and of a search.
const NAME_MAX: usize = 40;
const SEARCH_MAX: usize = 200;

/// A key the browser reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Escape,
    Return,
    Back,
    Delete,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    /// The number row, `1` as 0, up to [`NUMBERED_CARDS`].
    Digit(usize),
    A,
    B,
    C,
    F,
    P,
    Y,
    Z,
    Other,
}

/// The first cards that a digit key chooses, and so the ones that carry a number.
pub const NUMBERED_CARDS: usize = 9;

impl Key {
    /// The key a Windows virtual-key code stands for.
    pub fn from_vk(vk: u32) -> Key {
        match vk {
            0x08 => Key::Back,
            0x09 => Key::Tab,
            0x0D => Key::Return,
            0x1B => Key::Escape,
            0x23 => Key::End,
            0x24 => Key::Home,
            0x25 => Key::Left,
            0x26 => Key::Up,
            0x27 => Key::Right,
            0x28 => Key::Down,
            0x2E => Key::Delete,
            0x31..=0x39 => Key::Digit((vk - 0x31) as usize),
            0x41 => Key::A,
            0x42 => Key::B,
            0x43 => Key::C,
            0x46 => Key::F,
            0x50 => Key::P,
            0x59 => Key::Y,
            0x5A => Key::Z,
            _ => Key::Other,
        }
    }
}

#[derive(Clone, PartialEq)]
pub enum Tab {
    View(View),
    New,
    Search,
    Filter,
}

/// What a press inside the popover landed on.
#[derive(Clone, PartialEq)]
pub enum PopHit {
    Kind(Option<Kind>),
    App(String),
    Date(DatePick),
    Swatch(usize),
    Hex,
    PickerRow(usize),
}

/// What a press landed on, by the host's layout.
pub enum Hit {
    /// Inside the popover, with the control there if any.
    Popover(Option<PopHit>),
    /// A tab, with its board's id if it is a board.
    Tab(Tab, Option<String>),
    /// The empty view's action.
    Action,
    Card(usize),
    Nothing,
}

/// A board name being typed.
pub struct Naming {
    pub text: Vec<char>,
    /// The board being renamed; a new board otherwise.
    pub rename: Option<String>,
    /// The item a new board takes.
    pub add: Option<String>,
}

/// A passing message over the browser.
pub struct Message {
    pub text: String,
    pub alert: bool,
    pub at: Instant,
    pub millis: u64,
}

/// What the line under the cards says; the host words it.
pub enum Footer {
    ConfirmDelete(usize),
    ConfirmBoard {
        name: String,
        count: usize,
    },
    /// Another process is keeping the history.
    Locked,
    Message {
        text: String,
        alert: bool,
    },
    PinnedMegabytes(u64),
    Items(usize),
}

/// Why the browser has no card to show; the host words it.
pub enum Empty<'a> {
    /// The history is from a newer version.
    Newer,
    Unreadable,
    NoMatches,
    History,
    Pinned,
    /// An empty board, with its name while the board is known.
    Board(Option<&'a str>),
}

/// A deletion waiting for Return.
pub enum Confirm {
    Delete(Vec<String>),
    Board(String),
}

#[derive(Clone)]
pub enum MenuFor {
    Card(String),
    Tab(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuCommand {
    Paste,
    Plain,
    Copy,
    Preview,
    Pin {
        pinned: bool,
    },
    Unboard,
    Lane {
        screenshot: bool,
    },
    Open {
        file: bool,
    },
    Delete,
    NewBoard,
    /// The board at this place in the snapshot.
    Board(usize),
    Rename,
    Colour,
    MoveLeft,
    MoveRight,
    DeleteBoard,
}

pub enum MenuRow {
    Item {
        command: MenuCommand,
        checked: bool,
    },
    Rule,
    /// The boards an item can be added to.
    AddToBoard(Vec<MenuRow>),
}

/// What the host does after a step.
pub enum Do {
    Nothing,
    Redraw,
    Menu(MenuFor, (i32, i32)),
    Drag(usize),
}

/// Something to tell the person; the host words it and picks how long it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    Deleted {
        undoable: bool,
    },
    BadColour,
    /// The store's own refusal.
    Refused(&'static str),
}

enum PressOn {
    Card(usize),
    Tab(String),
}

/// The names of the two tabs that are not boards.
#[derive(Clone, Copy, Debug)]
pub struct TabNames<'a> {
    pub history: &'a str,
    pub pinned: &'a str,
}

/// One pill of the tab row.
pub struct TabPill {
    pub label: String,
    pub tab: Tab,
    /// The id of its board, if it is a board.
    pub board: Option<String>,
    /// The colour of its dot, as `#RRGGBB`.
    pub colour: Option<String>,
    pub selected: bool,
    /// Its name is being typed; `label` is what is typed so far.
    pub editing: bool,
}

/// What the open browser shows and has picked.
pub struct Browse {
    pub snap: Snapshot,
    pub view: View,
    pub query: Vec<char>,
    pub searching: bool,
    pub select_all: bool,
    pub panel: Picked,
    pub popover: Option<Popover>,
    pub cards: Vec<Card>,
    pub total: usize,
    pub stack_open: Option<String>,
    pub selected: usize,
    pub hovered: Option<usize>,
    pub naming: Option<Naming>,
    pub confirm: Option<Confirm>,
    pub dragging: bool,
    /// The zone's distance from UTC, in seconds.
    pub offset: i64,
    undo: Option<model::Undo>,
    last_click: Option<(Instant, usize)>,
    last_tab: Option<(Instant, String)>,
    press: Option<(PressOn, f32, f32)>,
    tab_drag: Option<String>,
}

impl Default for Browse {
    fn default() -> Self {
        Self::new()
    }
}

impl Browse {
    /// The tab row: history, pinned, the boards in order, then the board being created. A board
    /// being renamed reads what is typed.
    pub fn tabs(&self, names: TabNames<'_>) -> Vec<TabPill> {
        let fixed = |label: &str, view: View| TabPill {
            label: label.to_string(),
            selected: self.view == view,
            tab: Tab::View(view),
            board: None,
            colour: None,
            editing: false,
        };
        let typed = |naming: &Naming| naming.text.iter().collect::<String>();
        let mut pills = vec![
            fixed(names.history, View::History),
            fixed(names.pinned, View::Pinned),
        ];
        for board in &self.snap.boards {
            let renaming = self
                .naming
                .as_ref()
                .filter(|naming| naming.rename.as_deref() == Some(board.id.as_str()));
            let view = View::Board(board.id.clone());
            pills.push(TabPill {
                label: renaming.map_or_else(|| board.name.clone(), typed),
                selected: self.view == view,
                tab: Tab::View(view),
                board: Some(board.id.clone()),
                colour: Some(board.colour.clone()),
                editing: renaming.is_some(),
            });
        }
        if let Some(naming) = self.naming.as_ref().filter(|n| n.rename.is_none()) {
            pills.push(TabPill {
                label: typed(naming),
                tab: Tab::New,
                board: None,
                colour: Some(model::PALETTE[7].1.to_string()),
                selected: false,
                editing: true,
            });
        }
        pills
    }

    /// The footer in order of precedence: a waiting confirmation, a held history, a live
    /// message, the pinned size, then the count of a narrowed list.
    pub fn footer(&self, message: Option<&Message>) -> Option<Footer> {
        match &self.confirm {
            Some(Confirm::Delete(ids)) => return Some(Footer::ConfirmDelete(ids.len())),
            Some(Confirm::Board(id)) => {
                let board = self.snap.boards.iter().find(|b| b.id == *id)?;
                let count = self
                    .snap
                    .items
                    .iter()
                    .filter(|item| item.boards.contains(id))
                    .count();
                return Some(Footer::ConfirmBoard {
                    name: board.name.clone(),
                    count,
                });
            }
            None => {}
        }
        if self.snap.status == Status::Locked {
            return Some(Footer::Locked);
        }
        if let Some(message) = message
            && message.at.elapsed().as_millis() < u128::from(message.millis)
        {
            return Some(Footer::Message {
                text: message.text.clone(),
                alert: message.alert,
            });
        }
        if let Some(mb) = self.snap.pinned_mb {
            return Some(Footer::PinnedMegabytes(mb));
        }
        if !self.text().trim().is_empty() || self.panel.active() || self.stack_open.is_some() {
            return Some(Footer::Items(self.total));
        }
        None
    }

    pub fn empty(&self) -> Empty<'_> {
        match self.snap.status {
            Status::Newer => Empty::Newer,
            Status::Unreadable => Empty::Unreadable,
            _ if !self.text().trim().is_empty() || self.panel.active() => Empty::NoMatches,
            _ => match &self.view {
                View::History => Empty::History,
                View::Pinned => Empty::Pinned,
                View::Board(id) => Empty::Board(
                    self.snap
                        .boards
                        .iter()
                        .find(|b| b.id == *id)
                        .map(|b| b.name.as_str()),
                ),
            },
        }
    }

    pub fn new() -> Browse {
        Browse {
            snap: Snapshot {
                items: Vec::new(),
                boards: Vec::new(),
                status: Status::Ready,
                pinned_mb: None,
                last_board: None,
            },
            view: View::History,
            query: Vec::new(),
            searching: false,
            select_all: false,
            panel: Picked::default(),
            popover: None,
            cards: Vec::new(),
            total: 0,
            stack_open: None,
            selected: 0,
            hovered: None,
            naming: None,
            confirm: None,
            dragging: false,
            offset: 0,
            undo: None,
            last_click: None,
            last_tab: None,
            press: None,
            tab_drag: None,
        }
    }

    /// Starts an opening over a fresh snapshot. `restore` returns to the board the last one
    /// was left on.
    pub fn begin(&mut self, restore: bool) {
        self.snap = model::snapshot();
        if restore
            && let Some(id) = self.snap.last_board.clone()
            && self.snap.boards.iter().any(|b| b.id == id)
        {
            self.view = View::Board(id);
        }
        if let View::Board(id) = &self.view
            && !self.snap.boards.iter().any(|b| b.id == *id)
        {
            self.view = View::History;
        }
        self.query.clear();
        self.searching = false;
        self.select_all = false;
        self.panel = Picked::default();
        self.popover = None;
        self.stack_open = None;
        self.naming = None;
        self.confirm = None;
        self.selected = 0;
        self.hovered = None;
        self.press = None;
        self.tab_drag = None;
        self.dragging = false;
    }

    /// Drops what an opening held. `remember` keeps the board it was left on.
    pub fn finish(&mut self, remember: bool) {
        if remember {
            let id = match &self.view {
                View::Board(id) => Some(id.clone()),
                _ => None,
            };
            model::with(|store| store.remember_board(id.as_deref()));
        }
        self.snap.items.clear();
        self.cards.clear();
        self.undo = None;
    }

    /// Forgets a press and a tab drag; true when a tab drag held the pointer.
    pub fn let_go(&mut self) -> bool {
        self.press = None;
        self.tab_drag.take().is_some()
    }

    pub fn text(&self) -> String {
        self.query.iter().collect()
    }

    pub fn query(&self) -> Query {
        self.panel.query(&self.text(), model::now(), self.offset)
    }

    pub fn recompute(&mut self) {
        let found = search::search(
            &self.snap.items,
            &self.snap.boards,
            &self.view,
            &self.query(),
            model::now(),
            usize::MAX,
        );
        self.total = found.len();
        let grouping = self.text().trim().is_empty() && !self.panel.active();
        self.cards = browse::cards(
            found,
            &self.snap.items,
            self.stack_open.as_deref(),
            grouping,
        );
        self.selected = self.selected.min(self.cards.len().saturating_sub(1));
        if self.hovered.is_some_and(|at| at >= self.cards.len()) {
            self.hovered = None;
        }
    }

    pub fn selected_item(&self) -> Option<&Item> {
        self.cards
            .get(self.selected)
            .map(|card| &self.snap.items[card.item])
    }

    /// Selects the card that shows the item `id`, if one does.
    pub fn select(&mut self, id: &str) {
        if let Some(at) = self
            .cards
            .iter()
            .position(|c| self.snap.items[c.item].id == id)
        {
            self.selected = at;
        }
    }

    pub fn views(&self) -> Vec<View> {
        let mut views = vec![View::History, View::Pinned];
        views.extend(self.snap.boards.iter().map(|b| View::Board(b.id.clone())));
        views
    }

    /// The rows of the menu opened on a card or a board tab.
    pub fn menu_rows(&self, what: &MenuFor) -> Vec<MenuRow> {
        let row = |command| MenuRow::Item {
            command,
            checked: false,
        };
        match what {
            MenuFor::Card(id) => {
                let Some(item) = self.snap.items.iter().find(|i| i.id == *id) else {
                    return Vec::new();
                };
                let mut rows = vec![row(MenuCommand::Paste)];
                if item.kind != Kind::Image {
                    rows.push(row(MenuCommand::Plain));
                }
                rows.push(row(MenuCommand::Copy));
                rows.push(row(MenuCommand::Preview));
                rows.push(MenuRow::Rule);
                rows.push(row(MenuCommand::Pin {
                    pinned: item.pinned,
                }));
                let mut boards: Vec<MenuRow> = self
                    .snap
                    .boards
                    .iter()
                    .enumerate()
                    .map(|(n, board)| MenuRow::Item {
                        command: MenuCommand::Board(n),
                        checked: item.boards.contains(&board.id),
                    })
                    .collect();
                if !boards.is_empty() {
                    boards.push(MenuRow::Rule);
                }
                boards.push(row(MenuCommand::NewBoard));
                rows.push(MenuRow::AddToBoard(boards));
                if matches!(self.view, View::Board(_)) {
                    rows.push(row(MenuCommand::Unboard));
                }
                if item.kind == Kind::Image {
                    rows.push(row(MenuCommand::Lane {
                        screenshot: item.screenshot,
                    }));
                }
                rows.push(MenuRow::Rule);
                match item.kind {
                    Kind::Link => rows.push(row(MenuCommand::Open { file: false })),
                    Kind::File => rows.push(row(MenuCommand::Open { file: true })),
                    _ => {}
                }
                rows.push(row(MenuCommand::Delete));
                rows
            }
            MenuFor::Tab(_) => vec![
                row(MenuCommand::Rename),
                row(MenuCommand::Colour),
                row(MenuCommand::MoveLeft),
                row(MenuCommand::MoveRight),
                MenuRow::Rule,
                row(MenuCommand::DeleteBoard),
            ],
        }
    }
}

/// The browser's behaviour. The host supplies its state and its windows.
pub trait BrowserControl {
    fn browse(&self) -> &Browse;
    fn browse_mut(&mut self) -> &mut Browse;

    fn shown(&self) -> bool;
    fn closing(&self) -> bool;
    fn close(&mut self, animate: bool, give_back: bool);
    /// Closes and puts the item where it was asked to go.
    fn paste(&mut self, id: &str, choice: Choice);
    /// Opens a link or reveals a file.
    fn open_item(&mut self, id: &str);
    fn open_history_folder(&mut self);
    /// Whether Return pastes plain text and Shift+Return the original.
    fn plain_default(&self) -> bool;

    fn preview_wanted(&self) -> bool;
    fn open_preview(&mut self);
    fn toggle_preview(&mut self);
    fn hide_preview(&mut self, animate: bool);
    fn refresh_preview(&mut self);

    /// The cards were worked out again.
    fn cards_changed(&mut self, count: usize);
    fn geometry(&self) -> StripGeometry;
    /// Starts the row over at its beginning.
    fn reset_scroll(&mut self);
    /// Brings the selected card into view.
    fn reveal(&mut self);
    fn relayout(&mut self);
    fn start_animation(&mut self);
    fn notice(&mut self, notice: Notice);

    fn hit(&self, x: f32, y: f32) -> Hit;
    fn card_at(&self, x: f32, y: f32) -> Option<usize>;
    fn board_tab_at(&self, x: f32, y: f32) -> Option<String>;
    /// Every tab's rectangle on screen.
    fn tabs_on_screen(&self) -> Vec<([i32; 4], Tab, Option<String>)>;
    /// Every card's rectangle on screen, in order.
    fn cards_on_screen(&self) -> Vec<[i32; 4]>;
    fn double_click(&self) -> Duration;
    /// How far the pointer moves before a press is a drag.
    fn drag_threshold(&self) -> f32;
    fn capture_pointer(&mut self);
    fn release_pointer(&mut self);

    fn recompute(&mut self) {
        self.browse_mut().recompute();
        let count = self.browse().cards.len();
        self.cards_changed(count);
    }

    fn refresh(&mut self) {
        self.browse_mut().snap = model::snapshot();
        self.recompute();
    }

    fn after_change(&mut self) {
        self.relayout();
        self.reveal();
        self.refresh_preview();
    }

    fn choose(&mut self, choice: Choice) {
        let Some(item) = self.browse().selected_item() else {
            return;
        };
        let (id, kind) = (item.id.clone(), item.kind);
        let choice = if choice == Choice::Plain && kind == Kind::Image {
            Choice::Paste
        } else {
            choice
        };
        self.paste(&id, choice);
    }

    fn choose_default(&mut self, shift: bool) {
        let swap = self.plain_default();
        self.choose(if shift != swap {
            Choice::Plain
        } else {
            Choice::Paste
        });
    }

    /// Deletes the selected card; a stack asks first.
    fn delete_selected(&mut self) {
        let browse = self.browse();
        let Some(card) = browse.cards.get(browse.selected).copied() else {
            return;
        };
        let id = browse.snap.items[card.item].id.clone();
        if card.stack > 1 {
            let ids = model::with(|store| store.stack_of(&id));
            self.browse_mut().confirm = Some(Confirm::Delete(ids));
            self.relayout();
            return;
        }
        self.delete_ids(&[id]);
    }

    fn delete_ids(&mut self, ids: &[String]) {
        let mut last = None;
        for id in ids {
            last = model::with(|store| store.delete(id, model::now())).or(last);
        }
        let undo = if ids.len() == 1 { last } else { None };
        let undoable = undo.is_some();
        self.browse_mut().undo = undo;
        self.notice(Notice::Deleted { undoable });
        self.browse_mut().stack_open = None;
        self.refresh();
        self.after_change();
    }

    /// Restores the last deleted item while its time lasts; true when it did.
    fn undo_delete(&mut self) -> bool {
        if let Some(undo) = self.browse_mut().undo.take()
            && model::now() - undo.at <= model::UNDO_SECONDS
        {
            model::with(|store| store.restore(undo));
            return true;
        }
        false
    }

    fn move_by(&mut self, delta: isize) -> Do {
        if self.browse().cards.is_empty() {
            return Do::Nothing;
        }
        let next = self.geometry().moved(self.browse().selected, delta);
        self.browse_mut().selected = next;
        self.reveal();
        self.refresh_preview();
        self.start_animation();
        Do::Redraw
    }

    fn set_view(&mut self, view: View) -> Do {
        let browse = self.browse_mut();
        browse.view = view;
        browse.stack_open = None;
        browse.selected = 0;
        browse.popover = None;
        self.reset_scroll();
        self.recompute();
        self.after_change();
        Do::Redraw
    }

    fn step_view(&mut self, delta: isize) -> Do {
        let views = self.browse().views();
        let at = views
            .iter()
            .position(|v| *v == self.browse().view)
            .unwrap_or(0) as isize;
        let next = (at + delta).rem_euclid(views.len() as isize) as usize;
        self.set_view(views[next].clone())
    }

    /// The search or the filters changed.
    fn edited(&mut self) -> Do {
        let browse = self.browse_mut();
        browse.select_all = false;
        browse.selected = 0;
        browse.stack_open = None;
        self.reset_scroll();
        self.recompute();
        self.after_change();
        Do::Redraw
    }

    fn typed(&mut self, c: char) -> Do {
        if c < ' ' || c == '\u{7f}' || self.closing() {
            return Do::Nothing;
        }
        let browse = self.browse_mut();
        if let Some(naming) = browse.naming.as_mut() {
            if naming.text.len() < NAME_MAX {
                naming.text.push(c);
            }
            return Do::Redraw;
        }
        if browse.confirm.is_some() {
            return Do::Nothing;
        }
        if browse
            .popover
            .as_mut()
            .is_some_and(|popover| popover.typed(c))
        {
            return Do::Redraw;
        }
        if c == ' ' && browse.query.is_empty() && !browse.searching {
            self.toggle_preview();
            return Do::Redraw;
        }
        if browse.select_all {
            browse.query.clear();
        }
        if browse.query.len() < SEARCH_MAX {
            browse.query.push(c);
        }
        browse.searching = true;
        browse.popover = None;
        self.edited()
    }

    fn escape(&mut self) -> Do {
        if self.browse_mut().confirm.take().is_some() {
            self.relayout();
            return Do::Redraw;
        }
        if self.browse_mut().naming.take().is_some() {
            return Do::Redraw;
        }
        if self.browse_mut().popover.take().is_some() {
            return Do::Redraw;
        }
        if self.preview_wanted() {
            self.hide_preview(true);
            return Do::Redraw;
        }
        if self.browse_mut().stack_open.take().is_some() {
            self.recompute();
            self.after_change();
            return Do::Redraw;
        }
        let browse = self.browse_mut();
        if !browse.query.is_empty() || browse.searching || browse.panel.active() {
            browse.query.clear();
            browse.searching = false;
            browse.panel = Picked::default();
            return self.edited();
        }
        self.close(true, true);
        Do::Nothing
    }

    fn key(&mut self, key: Key, ctrl: bool, shift: bool, alt: bool) -> Do {
        if self.closing() {
            return Do::Nothing;
        }
        if key == Key::Escape {
            return self.escape();
        }
        if self.browse().naming.is_some() {
            return self.naming_key(key);
        }
        if let Some(confirm) = self.browse_mut().confirm.take() {
            if key == Key::Return {
                match confirm {
                    Confirm::Delete(ids) => self.delete_ids(&ids),
                    Confirm::Board(id) => {
                        model::with(|store| store.board_delete(&id));
                        if self.browse().view == View::Board(id) {
                            self.browse_mut().view = View::History;
                        }
                        self.refresh();
                        self.recompute();
                        self.after_change();
                    }
                }
                self.relayout();
            } else {
                self.browse_mut().confirm = Some(confirm);
            }
            return Do::Redraw;
        }
        if matches!(self.browse().popover, Some(Popover::Colour { .. })) {
            return self.hex_key(key);
        }
        if matches!(self.browse().popover, Some(Popover::Picker { .. })) && !ctrl {
            return self.picker_key(key);
        }
        if alt
            && shift
            && !ctrl
            && let Key::Digit(n) = key
        {
            if n < self.browse().cards.len() {
                self.browse_mut().selected = n;
                self.choose(Choice::Plain);
            }
            return Do::Nothing;
        }
        if ctrl && alt {
            return self.reorder(key);
        }
        if ctrl {
            return self.ctrl_key(key, shift);
        }
        match key {
            Key::Left | Key::Up => self.move_by(-1),
            Key::Right | Key::Down => self.move_by(1),
            Key::Home => self.move_by(-(self.browse().cards.len() as isize)),
            Key::End => self.move_by(self.browse().cards.len() as isize),
            Key::Tab => self.step_view(if shift { -1 } else { 1 }),
            Key::Return if alt => {
                self.choose(Choice::CopyOnly);
                Do::Nothing
            }
            Key::Return => {
                let browse = self.browse();
                let stack = browse
                    .cards
                    .get(browse.selected)
                    .is_some_and(|c| c.stack > 1);
                if stack && browse.stack_open.is_none() {
                    let id = browse
                        .selected_item()
                        .and_then(|i| i.stack_id().map(str::to_string));
                    let browse = self.browse_mut();
                    browse.stack_open = id;
                    browse.selected = 0;
                    self.recompute();
                    self.after_change();
                    return Do::Redraw;
                }
                self.choose_default(shift);
                Do::Nothing
            }
            Key::Back | Key::Delete => {
                if self.browse().query.is_empty() {
                    self.delete_selected();
                    Do::Redraw
                } else {
                    let browse = self.browse_mut();
                    if browse.select_all {
                        browse.query.clear();
                    } else {
                        browse.query.pop();
                    }
                    self.edited()
                }
            }
            _ => Do::Nothing,
        }
    }

    fn ctrl_key(&mut self, key: Key, shift: bool) -> Do {
        match key {
            Key::Digit(n) => {
                if shift {
                    return Do::Nothing;
                }
                if n < self.browse().cards.len() {
                    self.browse_mut().selected = n;
                    self.choose_default(false);
                }
                Do::Nothing
            }
            Key::Tab => self.step_view(if shift { -1 } else { 1 }),
            Key::Return | Key::C => {
                self.choose(Choice::CopyOnly);
                Do::Nothing
            }
            Key::P => {
                if let Some(item) = self.browse().selected_item() {
                    let (id, pinned) = (item.id.clone(), item.pinned);
                    model::with(|store| store.set_pinned(&id, !pinned));
                    self.refresh();
                }
                Do::Redraw
            }
            Key::B => {
                if self.browse().selected_item().is_some() {
                    self.browse_mut().popover = Some(Popover::Picker {
                        query: Vec::new(),
                        selected: 0,
                    });
                }
                Do::Redraw
            }
            Key::Y => {
                self.toggle_preview();
                Do::Redraw
            }
            Key::F => {
                self.browse_mut().searching = true;
                Do::Redraw
            }
            Key::A => {
                let browse = self.browse_mut();
                browse.select_all = !browse.query.is_empty();
                Do::Redraw
            }
            Key::Z => {
                if self.undo_delete() {
                    self.clear_notice();
                    self.refresh();
                    self.after_change();
                }
                Do::Redraw
            }
            Key::Back => {
                self.delete_selected();
                Do::Redraw
            }
            _ => Do::Nothing,
        }
    }

    /// Takes down the message a restored deletion left.
    fn clear_notice(&mut self);

    fn reorder(&mut self, key: Key) -> Do {
        let delta = match key {
            Key::Left => -1,
            Key::Right => 1,
            _ => return Do::Nothing,
        };
        if let View::Board(id) = self.browse().view.clone()
            && let Some(item) = self.browse().selected_item()
        {
            let item_id = item.id.clone();
            model::with(|store| store.board_item_move(&item_id, &id, delta));
            self.refresh();
            self.browse_mut().select(&item_id);
            self.reveal();
        }
        Do::Redraw
    }

    fn naming_key(&mut self, key: Key) -> Do {
        match key {
            Key::Back => {
                if let Some(naming) = self.browse_mut().naming.as_mut() {
                    naming.text.pop();
                }
            }
            Key::Return => {
                let Some(naming) = self.browse_mut().naming.take() else {
                    return Do::Nothing;
                };
                let name: String = naming.text.iter().collect();
                let result = match &naming.rename {
                    Some(id) => model::with(|store| {
                        store.board_rename(id, name.trim()).map(|()| id.clone())
                    }),
                    None => model::with(|store| store.board_create(name.trim(), model::now())),
                };
                match result {
                    Ok(id) => {
                        if let Some(item) = &naming.add {
                            model::with(|store| store.board_toggle(item, &id));
                        }
                        self.refresh();
                        self.after_change();
                    }
                    Err(why) => {
                        self.notice(Notice::Refused(why));
                        self.browse_mut().naming = Some(naming);
                    }
                }
            }
            _ => return Do::Nothing,
        }
        Do::Redraw
    }

    fn hex_key(&mut self, key: Key) -> Do {
        let Some(Popover::Colour { board, hex }) = self.browse_mut().popover.as_mut() else {
            return Do::Nothing;
        };
        match key {
            Key::Back => {
                hex.pop();
            }
            Key::Return => {
                if let Some(colour) = typed_colour(hex) {
                    let board = board.clone();
                    model::with(|store| store.board_colour(&board, &colour));
                    self.browse_mut().popover = None;
                    self.refresh();
                    self.after_change();
                } else {
                    self.notice(Notice::BadColour);
                }
            }
            _ => return Do::Nothing,
        }
        Do::Redraw
    }

    fn picker_key(&mut self, key: Key) -> Do {
        let Some(Popover::Picker { query, selected }) = self.browse_mut().popover.as_mut() else {
            return Do::Nothing;
        };
        match key {
            Key::Up => *selected = selected.saturating_sub(1),
            Key::Down => *selected += 1,
            Key::Back => {
                query.pop();
                *selected = 0;
            }
            Key::Return => {
                let at = *selected;
                return self.pick_board(at);
            }
            _ => return Do::Nothing,
        }
        let browse = self.browse();
        let text: String = match &browse.popover {
            Some(Popover::Picker { query, .. }) => query.iter().collect(),
            _ => String::new(),
        };
        let rows = browse::picker_rows(&browse.snap.boards, browse.selected_item(), &text).len();
        if let Some(Popover::Picker { selected, .. }) = self.browse_mut().popover.as_mut() {
            *selected = (*selected).min(rows.saturating_sub(1));
        }
        Do::Redraw
    }

    fn pick_board(&mut self, index: usize) -> Do {
        let browse = self.browse();
        let Some(Popover::Picker { query, .. }) = &browse.popover else {
            return Do::Nothing;
        };
        let text: String = query.iter().collect();
        let rows = browse::picker_rows(&browse.snap.boards, browse.selected_item(), &text);
        let (Some(row), Some(item)) = (rows.get(index), browse.selected_item()) else {
            return Do::Nothing;
        };
        let item_id = item.id.clone();
        if row.new {
            let title = row.title.clone();
            match model::with(|store| store.board_create(&title, model::now())) {
                Ok(board) => {
                    model::with(|store| store.board_toggle(&item_id, &board));
                }
                Err(why) => {
                    self.notice(Notice::Refused(why));
                    return Do::Redraw;
                }
            }
        } else {
            let board = row.id.clone();
            model::with(|store| store.board_toggle(&item_id, &board));
        }
        self.browse_mut().popover = None;
        self.refresh();
        self.after_change();
        Do::Redraw
    }

    /// `several` adds a kind to the picked ones in place of replacing them.
    fn apply_hit(&mut self, hit: PopHit, several: bool) -> Do {
        match hit {
            PopHit::Kind(kind) => self.browse_mut().panel.pick_kind(kind, several),
            PopHit::App(id) => self.browse_mut().panel.toggle_app(id),
            PopHit::Date(date) => self.browse_mut().panel.date = date,
            PopHit::Swatch(n) => {
                if let Some(Popover::Colour { board, .. }) = self.browse().popover.clone() {
                    let hex = model::PALETTE[n].1;
                    model::with(|store| store.board_colour(&board, hex));
                    self.refresh();
                    self.after_change();
                }
                return Do::Redraw;
            }
            PopHit::Hex => return Do::Redraw,
            PopHit::PickerRow(n) => return self.pick_board(n),
        }
        self.edited()
    }

    fn press(&mut self, x: f32, y: f32, several: bool) -> Do {
        if self.browse().naming.is_some() || self.browse().confirm.is_some() || self.closing() {
            return Do::Nothing;
        }
        match self.hit(x, y) {
            Hit::Popover(Some(hit)) => self.apply_hit(hit, several),
            Hit::Popover(None) | Hit::Nothing => Do::Nothing,
            Hit::Tab(Tab::View(view), board) => {
                if let Some(id) = &board {
                    let within = self.double_click();
                    let browse = self.browse_mut();
                    let double = browse
                        .last_tab
                        .as_ref()
                        .is_some_and(|(at, was)| was == id && at.elapsed() < within);
                    browse.last_tab = Some((Instant::now(), id.clone()));
                    browse.press = Some((PressOn::Tab(id.clone()), x, y));
                    if double {
                        browse.last_tab = None;
                        browse.press = None;
                        return self.begin_rename(id);
                    }
                }
                self.set_view(view)
            }
            Hit::Tab(Tab::New, _) => {
                let browse = self.browse_mut();
                browse.popover = None;
                browse.naming = Some(Naming {
                    text: Vec::new(),
                    rename: None,
                    add: None,
                });
                Do::Redraw
            }
            Hit::Tab(Tab::Search, _) => {
                self.browse_mut().searching = true;
                Do::Redraw
            }
            Hit::Tab(Tab::Filter, _) => {
                let browse = self.browse_mut();
                browse.popover = match browse.popover {
                    Some(Popover::Filters) => None,
                    _ => Some(Popover::Filters),
                };
                Do::Redraw
            }
            Hit::Action => {
                self.open_history_folder();
                Do::Nothing
            }
            Hit::Card(index) => {
                let within = self.double_click();
                let browse = self.browse_mut();
                let changed = browse.selected != index;
                browse.selected = index;
                browse.press = Some((PressOn::Card(index), x, y));
                let double = browse
                    .last_click
                    .is_some_and(|(at, was)| was == index && at.elapsed() < within);
                browse.last_click = Some((Instant::now(), index));
                if double {
                    browse.last_click = None;
                    browse.press = None;
                    return self.key(Key::Return, false, false, false);
                }
                if changed {
                    self.refresh_preview();
                    self.start_animation();
                }
                Do::Redraw
            }
        }
    }

    fn begin_rename(&mut self, id: &str) -> Do {
        let browse = self.browse_mut();
        let name = browse
            .snap
            .boards
            .iter()
            .find(|b| b.id == id)
            .map_or(String::new(), |b| b.name.clone());
        browse.popover = None;
        browse.naming = Some(Naming {
            text: name.chars().collect(),
            rename: Some(id.to_string()),
            add: None,
        });
        Do::Redraw
    }

    fn right_click(&mut self, x: f32, y: f32, screen: (i32, i32)) -> Do {
        if self.browse().naming.is_some() || self.closing() {
            return Do::Nothing;
        }
        if let Some(id) = self.board_tab_at(x, y) {
            return Do::Menu(MenuFor::Tab(id), screen);
        }
        match self.card_at(x, y) {
            Some(index) => {
                let browse = self.browse_mut();
                browse.selected = index;
                let id = browse.snap.items[browse.cards[index].item].id.clone();
                Do::Menu(MenuFor::Card(id), screen)
            }
            None => Do::Nothing,
        }
    }

    /// The pointer moved; `down` while the left button is held.
    fn moved(&mut self, x: f32, y: f32, down: bool) -> Do {
        let far = self.drag_threshold();
        let browse = self.browse_mut();
        if down
            && let Some((on, px, py)) = &browse.press
            && (x - px).hypot(y - py) > far
        {
            match on {
                PressOn::Card(index) => {
                    let index = *index;
                    browse.press = None;
                    return Do::Drag(index);
                }
                PressOn::Tab(id) => {
                    if browse.tab_drag.is_none() {
                        browse.tab_drag = Some(id.clone());
                        self.capture_pointer();
                    }
                }
            }
        }
        if !down {
            self.browse_mut().press = None;
        }
        let now = self.card_at(x, y);
        if now != self.browse().hovered {
            self.browse_mut().hovered = now;
            self.start_animation();
        }
        Do::Nothing
    }

    fn released(&mut self, x: f32, y: f32) -> Do {
        let browse = self.browse_mut();
        browse.press = None;
        let Some(id) = browse.tab_drag.take() else {
            return Do::Nothing;
        };
        self.release_pointer();
        if let Some(target) = self.board_tab_at(x, y)
            && target != id
        {
            let order: Vec<&str> = self
                .browse()
                .snap
                .boards
                .iter()
                .map(|b| b.id.as_str())
                .collect();
            if let (Some(from), Some(to)) = (
                order.iter().position(|b| *b == id),
                order.iter().position(|b| *b == target),
            ) {
                let delta = to as i32 - from as i32;
                model::with(|store| store.board_move(&id, delta));
                self.refresh();
                self.after_change();
                return Do::Redraw;
            }
        }
        Do::Nothing
    }

    /// What the card at `index` is dragged as, and its item's id.
    fn begin_drag(&mut self, index: usize) -> Option<(drag::Drag, String)> {
        let browse = self.browse();
        let item = browse
            .snap
            .items
            .get(browse.cards.get(index)?.item)?
            .clone();
        let on_board = matches!(browse.view, View::Board(_));
        let formats = drag::formats_for(&item)?;
        let tabs = self
            .tabs_on_screen()
            .into_iter()
            .filter_map(|(rect, tab, board)| match (tab, board) {
                (_, Some(id)) => Some((rect, id)),
                (Tab::View(View::History), _) => Some((rect, "history".to_string())),
                (Tab::View(View::Pinned), _) => Some((rect, "pinned".to_string())),
                _ => None,
            })
            .collect();
        let cards = if on_board {
            self.cards_on_screen()
                .into_iter()
                .enumerate()
                .map(|(n, rect)| (rect, n))
                .collect()
        } else {
            Vec::new()
        };
        self.browse_mut().dragging = true;
        Some((
            drag::Drag {
                formats,
                tabs,
                cards,
            },
            item.id,
        ))
    }

    fn end_drag(&mut self, outcome: drag::Outcome, item_id: &str, from: usize) {
        self.browse_mut().dragging = false;
        match outcome.landing {
            Some(drag::Landing::Tab(tab)) => {
                match tab.as_str() {
                    "history" => {}
                    "pinned" => model::with(|store| store.set_pinned(item_id, true)),
                    board => {
                        let on = self
                            .browse()
                            .snap
                            .items
                            .iter()
                            .find(|i| i.id == item_id)
                            .is_some_and(|i| i.boards.iter().any(|b| b == board));
                        if !on {
                            model::with(|store| store.board_toggle(item_id, board));
                        }
                    }
                }
                self.refresh();
                self.after_change();
            }
            Some(drag::Landing::Card(to)) => {
                if let View::Board(board) = self.browse().view.clone()
                    && to != from
                {
                    let delta = to as i32 - from as i32;
                    model::with(|store| store.board_item_move(item_id, &board, delta));
                    self.refresh();
                    self.after_change();
                }
            }
            None if outcome.accepted => self.close(true, false),
            None => {}
        }
    }

    fn menu_command(&mut self, what: &MenuFor, command: MenuCommand) {
        match what {
            MenuFor::Card(id) => match command {
                MenuCommand::Paste => self.choose(Choice::Paste),
                MenuCommand::Plain => self.choose(Choice::Plain),
                MenuCommand::Copy => self.choose(Choice::CopyOnly),
                MenuCommand::Preview => {
                    self.open_preview();
                    return;
                }
                MenuCommand::Pin { .. } => {
                    let pinned = self
                        .browse()
                        .snap
                        .items
                        .iter()
                        .find(|i| i.id == *id)
                        .is_some_and(|i| i.pinned);
                    model::with(|store| store.set_pinned(id, !pinned));
                }
                MenuCommand::Unboard => {
                    if let View::Board(board) = self.browse().view.clone() {
                        model::with(|store| store.board_toggle(id, &board));
                    }
                }
                MenuCommand::Lane { .. } => {
                    let screenshot = self
                        .browse()
                        .snap
                        .items
                        .iter()
                        .find(|i| i.id == *id)
                        .is_some_and(|i| i.screenshot);
                    model::with(|store| store.set_lane(id, !screenshot));
                }
                MenuCommand::Open { .. } => self.open_item(id),
                MenuCommand::Delete => {
                    self.delete_selected();
                    return;
                }
                MenuCommand::NewBoard => {
                    self.browse_mut().naming = Some(Naming {
                        text: Vec::new(),
                        rename: None,
                        add: Some(id.clone()),
                    });
                    return;
                }
                MenuCommand::Board(n) => {
                    if let Some(board) = self.browse().snap.boards.get(n) {
                        let board = board.id.clone();
                        model::with(|store| store.board_toggle(id, &board));
                    }
                }
                _ => return,
            },
            MenuFor::Tab(board) => match command {
                MenuCommand::Rename => {
                    self.begin_rename(board);
                    return;
                }
                MenuCommand::Colour => {
                    self.browse_mut().popover = Some(Popover::Colour {
                        board: board.clone(),
                        hex: String::new(),
                    });
                    return;
                }
                MenuCommand::MoveLeft => model::with(|store| store.board_move(board, -1)),
                MenuCommand::MoveRight => model::with(|store| store.board_move(board, 1)),
                MenuCommand::DeleteBoard => {
                    self.browse_mut().confirm = Some(Confirm::Board(board.clone()));
                    self.relayout();
                    return;
                }
                _ => return,
            },
        }
        if self.shown() {
            self.refresh();
            self.after_change();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_keys_read_as_the_browsers_keys() {
        assert_eq!(Key::from_vk(0x31), Key::Digit(0));
        assert_eq!(Key::from_vk(0x39), Key::Digit(NUMBERED_CARDS - 1));
        assert_eq!(Key::from_vk(0x30), Key::Other);
        assert_eq!(Key::from_vk(0x1B), Key::Escape);
        assert_eq!(Key::from_vk(0x5A), Key::Z);
    }

    #[test]
    fn the_tab_row_ends_with_the_board_being_created() {
        let mut browse = Browse::new();
        browse.view = View::Pinned;
        browse.naming = Some(Naming {
            text: vec!['a', 'b'],
            rename: None,
            add: None,
        });
        let pills = browse.tabs(TabNames {
            history: "History",
            pinned: "Pinned",
        });
        let labels: Vec<&str> = pills.iter().map(|pill| pill.label.as_str()).collect();
        assert_eq!(labels, ["History", "Pinned", "ab"]);
        let selected: Vec<bool> = pills.iter().map(|pill| pill.selected).collect();
        assert_eq!(selected, [false, true, false]);
        assert!(pills[2].editing);
        assert_eq!(pills[2].colour.as_deref(), Some(model::PALETTE[7].1));
    }

    #[test]
    fn a_board_tab_offers_rename_colour_moves_and_delete() {
        let rows = Browse::new().menu_rows(&MenuFor::Tab("b".into()));
        let commands: Vec<MenuCommand> = rows
            .iter()
            .filter_map(|row| match row {
                MenuRow::Item { command, .. } => Some(*command),
                _ => None,
            })
            .collect();
        assert_eq!(
            commands,
            [
                MenuCommand::Rename,
                MenuCommand::Colour,
                MenuCommand::MoveLeft,
                MenuCommand::MoveRight,
                MenuCommand::DeleteBoard
            ]
        );
    }
}
