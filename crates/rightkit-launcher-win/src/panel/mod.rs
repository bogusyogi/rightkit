//! The launcher panel: a layered window with a query field, a sectioned result list, a command
//! output view, an answer view and a note editor. The application supplies the colours and
//! metrics (`Theme`), its texts (`Words`), and the result list and its actions
//! (`ListHost`).

mod draw;
mod input;
mod output;
mod window;
mod work;

pub use window::{Handle, start};
pub use work::{open_new_note, open_restored_note};

use crate::apps::Running;
use crate::chat;
use rightkit_launcher::{
    config::Config,
    files::{Found, LiveFileIndex},
    rates,
    usage::Usage,
};
use rightkit_win_ui::canvas::Canvas;
use std::path::PathBuf;

/// The colours, alphas and logical-pixel metrics of the panel.
pub struct Theme {
    pub ink: u32,
    pub fill: u32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    /// Where the panel sits in the spare height of the work area, from 0 (top) to 1 (bottom).
    pub drop: f32,
    pub edge_width: f32,
    pub edge_alpha: f32,
    pub divider_alpha: f32,
    pub field_height: f32,
    pub field_pad: f32,
    pub field_text: f32,
    pub field_magnifier: f32,
    pub field_indent: f32,
    pub field_lift: f32,
    pub magnifier_alpha: f32,
    pub placeholder_alpha: f32,
    pub caret_alpha: f32,
    pub row_height: f32,
    pub row_inset: f32,
    pub row_pad: f32,
    pub row_radius: f32,
    pub selected_alpha: f32,
    pub icon: f32,
    pub icon_gap: f32,
    pub mark_alpha: f32,
    pub title_text: f32,
    pub title_rise: f32,
    pub subtitle_text: f32,
    pub subtitle_mid: f32,
    pub subtitle_alpha: f32,
    pub hint_lift: f32,
    pub hint_alpha: f32,
    pub header_text: f32,
    pub header_line: f32,
    pub header_mid: f32,
    pub header_alpha: f32,
    pub header_top_first: f32,
    pub header_top: f32,
    pub header_bottom: f32,
    pub list_bottom: f32,
    pub note_text: f32,
    pub note_lift: f32,
    pub note_alpha: f32,
    pub output_text: f32,
    pub output_line: f32,
    pub output_pad: f32,
    pub output_alpha: f32,
    pub editor_text: f32,
    pub editor_wrap: usize,
    pub editor_alpha: f32,
    pub ask_text: f32,
    pub ask_title_block: f32,
    pub ask_head: f32,
    pub ask_meta: f32,
    pub ask_code: f32,
    pub ask_title: f32,
    pub ask_line: f32,
    pub ask_section_gap: f32,
    pub ask_paragraph_gap: f32,
    pub ask_heading_gap: f32,
    pub ask_indent: f32,
    pub ask_heading_alpha: f32,
    pub ask_body_alpha: f32,
    pub ask_meta_alpha: f32,
    pub ask_code_alpha: f32,
    pub ask_pending_alpha: f32,
}

/// The panel's own texts in the user's language.
#[derive(Clone, Copy)]
pub struct Words {
    /// Precedes the row number in the shortcut hint.
    pub alt: &'static str,
    pub placeholder: &'static str,
    pub type_to_search: &'static str,
    pub no_matches: &'static str,
    pub back: &'static str,
    pub note: &'static str,
    pub note_hint: &'static str,
    pub ask_pending: &'static str,
    pub ask_retry: &'static str,
    pub ask_not_started: &'static str,
    pub looking_up: &'static str,
    pub lookup_not_started: &'static str,
    pub no_entry: &'static str,
    pub dictionary_unreachable: &'static str,
    pub running: &'static str,
    pub timed_out: &'static str,
    /// Accessibility names of the panel, its query field and its answer view.
    pub panel_name: &'static str,
    pub input_name: &'static str,
    pub answer_name: &'static str,
}

/// What the panel is built from; fixed for the life of its thread.
pub struct Spec {
    pub class_name: &'static str,
    pub window_title: &'static str,
    pub thread_name: &'static str,
    pub theme: &'static Theme,
    /// The file index behind the file results; its revision callback calls
    /// [`Handle::files_revised`].
    pub files: &'static LiveFileIndex,
    /// The engine method that searches file names.
    pub search_method: &'static str,
    /// The accessibility area and the prefix of its element ids.
    pub a11y_area: &'static str,
    pub a11y_id: &'static str,
    /// The section Tab moves through.
    pub action_section: &'static str,
    /// The section whose rows are counted as apps in the query log.
    pub apps_section: &'static str,
    /// The section whose rows are running programs.
    pub running_section: &'static str,
}

/// The user's choices, read when they are needed.
#[derive(Clone, Copy, Default)]
pub struct Switches {
    pub note_editor: bool,
    pub currency: bool,
    /// Ask the engine's file search when no index is held.
    pub file_results: bool,
    /// The application indexes all files.
    pub all_files: bool,
    pub keep_chats: bool,
}

/// The chord that opens the panel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hotkey {
    AltSpace,
    CtrlSpace,
}

impl Hotkey {
    pub(crate) fn chord(self) -> &'static str {
        match self {
            Hotkey::AltSpace => "Alt+Space",
            Hotkey::CtrlSpace => "Ctrl+Space",
        }
    }
}

/// How the hot key stands when it is not simply registered.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HotkeyStatus {
    /// Another program holds Alt+Space and the key hook takes it.
    AltTaken,
    /// Another program holds Alt+Space and the user has not decided.
    AltUndecided,
    /// Another program keeps Alt+Space.
    AltKept,
    /// Another program holds Ctrl+Space.
    CtrlRefused,
}

impl HotkeyStatus {
    /// Whether the person still has something to settle: the shortcut neither works nor was
    /// left to the other program.
    pub fn is_problem(self) -> bool {
        matches!(self, HotkeyStatus::AltUndecided | HotkeyStatus::CtrlRefused)
    }
}

/// What a row holds that the panel can pin or delete.
#[derive(Clone)]
pub enum Kept {
    Note(PathBuf),
    Chat(String),
}

/// Builds rows on a worker thread.
pub type RowsJob<A> = Box<dyn FnOnce() -> Vec<Row<A>> + Send>;

/// One result.
#[derive(Clone)]
pub struct Row<A> {
    /// A stable key; consecutive rows with one key share a heading.
    pub section: &'static str,
    pub title: String,
    pub subtitle: Option<String>,
    /// The file whose shell icon the row shows.
    pub icon: Option<String>,
    /// The path Alt+P pins.
    pub pin: Option<String>,
    /// The window Alt+Q closes, or 0.
    pub window: isize,
    /// The key under which choosing the row is counted.
    pub usage: Option<String>,
    pub kept: Option<Kept>,
    pub action: A,
}

impl<A> Row<A> {
    /// A row with a title, a subtitle and an action.
    pub fn new(section: &'static str, title: String, subtitle: String, action: A) -> Self {
        Row {
            section,
            title,
            subtitle: Some(subtitle),
            icon: None,
            pin: None,
            window: 0,
            usage: None,
            kept: None,
            action,
        }
    }
}

/// Rows built off the panel's thread, by group name.
pub type Groups<A> = Vec<(&'static str, Vec<Row<A>>)>;

/// An installed program.
pub struct App {
    pub name: String,
    pub path: String,
}

/// What the application builds its result list from.
pub struct View<'a, A> {
    pub apps: &'a [App],
    pub running: &'a [Running],
    pub pins: &'a [String],
    pub usage: &'a Usage,
    pub rates: Option<&'a rates::Rates>,
    pub config: &'a Config,
    pub chats: &'a [chat::Entry],
    /// The background rows built for the current query, or none.
    pub held: &'a [(&'static str, Vec<Row<A>>)],
    /// The file rows found for the current query, or none.
    pub files: &'a [Row<A>],
    /// The rows found by meaning for the current query, or none.
    pub related: &'a [Row<A>],
}

impl<A: Clone> View<'_, A> {
    /// The held background rows of `group`.
    pub fn group(&self, group: &str) -> Vec<Row<A>> {
        self.held
            .iter()
            .filter(|(name, _)| *name == group)
            .flat_map(|(_, rows)| rows.iter().cloned())
            .collect()
    }
}

/// What the panel does after a row is chosen.
pub enum Activation<A> {
    Nothing,
    Redraw,
    /// Replaces the result list, for a confirmation.
    Rows(Vec<Row<A>>),
    /// Counts the choice, hides the panel, then runs `then`. With `paste`, a `then` that
    /// answers true is followed by Ctrl+V in the window that gets the focus back.
    Close {
        give_back: bool,
        paste: bool,
        then: Option<Box<dyn FnOnce() -> bool>>,
    },
    /// Runs `line` and shows its output.
    Command {
        title: String,
        line: String,
    },
    /// Asks a question off the panel's thread and shows the answer.
    Ask {
        title: String,
        question: String,
        job: Box<dyn FnOnce() -> Result<chat::Reply, String> + Send>,
    },
    /// Shows a kept chat.
    Chat {
        id: String,
    },
    /// Looks `word` up and shows the entry.
    Define {
        title: String,
        word: String,
    },
    /// Edits the note at `path`, or opens it elsewhere when the editor cannot.
    Edit {
        path: String,
    },
    /// Starts a note in the editor.
    NewNote {
        text: String,
    },
    /// Takes a note out of the trash into the editor.
    RestoreNote {
        path: String,
    },
    /// The answer to the Alt+Space question.
    ConflictAnswer {
        take: bool,
    },
}

impl<A> Activation<A> {
    /// Hides the panel, then runs `then`.
    pub fn close(then: impl FnOnce() + 'static) -> Self {
        Activation::Close {
            give_back: false,
            paste: false,
            then: Some(Box::new(move || {
                then();
                false
            })),
        }
    }
}

/// The application's result list and actions.
pub trait ListHost: Send + 'static {
    type Action: Clone + Send + 'static;

    fn words(&self) -> Words;

    /// The heading of a section.
    fn section_title(&self, section: &'static str) -> &'static str;

    /// The result list for `query`; empty for the resting list.
    fn rows(&mut self, view: &View<'_, Self::Action>, query: &str) -> Vec<Row<Self::Action>>;

    /// The rows that are slow to build, as a job for a worker thread.
    fn background_rows(
        &self,
        config: &Config,
        query: &str,
    ) -> Box<dyn FnOnce() -> Groups<Self::Action> + Send>;

    /// Rows found by meaning, as a job for a worker thread; it starts [`meaning::PAUSE`] after
    /// the last key and is dropped by the next one. `listed` is what is shown by name.
    ///
    /// [`meaning::PAUSE`]: rightkit_launcher::meaning::PAUSE
    fn related_rows(
        &self,
        _config: &Config,
        _query: &str,
        _listed: &[Row<Self::Action>],
    ) -> Option<RowsJob<Self::Action>> {
        None
    }

    /// Rows for the file names found; `capped` when the index stopped at its limit.
    fn file_rows(&self, found: Vec<Found>, capped: bool) -> Vec<Row<Self::Action>>;

    /// The mark of a row that has no shell icon, centred on `centre`.
    fn draw_mark(
        &self,
        canvas: &mut Canvas,
        row: &Row<Self::Action>,
        centre: (f32, f32),
        size: f32,
        alpha: f32,
    );

    /// What choosing `row` does.
    fn activate(&mut self, row: &Row<Self::Action>, previous: isize) -> Activation<Self::Action>;

    /// What Return does instead of [`ListHost::activate`], if anything.
    fn enter(
        &mut self,
        _row: &Row<Self::Action>,
        _ctrl: bool,
        _shift: bool,
        _previous: isize,
    ) -> Option<Activation<Self::Action>> {
        None
    }

    fn data_dir(&self) -> Option<PathBuf>;

    fn switches(&self) -> Switches;

    /// The chord to register, or none while the launcher is off.
    fn hotkey(&self) -> Option<Hotkey>;

    /// Whether the user gave Alt+Space to this program (`true`), to the other (`false`), or has
    /// not decided.
    fn conflict_answer(&self) -> Option<bool>;

    fn save_conflict_answer(&mut self, take: bool);

    /// The heading of the Alt+Space question, naming the program that holds the key.
    fn conflict_title(&self, holder: &str) -> String;

    /// The program that holds Alt+Space, as far as the application can tell.
    fn conflict_holder(&self) -> String;

    /// The rows of the Alt+Space question.
    fn conflict_rows(&self, holder: &str) -> Vec<Row<Self::Action>>;

    /// Starts or stops the keyboard hook that takes a held Alt+Space.
    fn needs_hook(&self, on: bool);

    /// The hot key's state changed; read it with [`Handle::status`].
    fn status_changed(&self) {}

    /// Writes an event to the application's log.
    fn log(&self, event: &str, fields: &[(&str, &str)]);

    /// Writes a state to the log when it changed.
    fn log_state(&self, event: &str, fields: &[(&str, &str)]);

    fn win32_error(&self, op: &str, error: &windows::core::Error, ctx: &str);

    /// The pins changed.
    fn pins_changed(&self, pins: &[String]);
}
