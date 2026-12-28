//! The launcher's result list and what choosing a row does: which rows a query gets, in what
//! order and how many. The application words them through `ResultHost::text`, supplies the
//! readings only it has and draws each row from its `Action`.

use crate::panel::{self, Activation, Groups, Kept, Row, View};
use crate::{apps, chat, host as panel_host, store};
use rightkit_clipboard_history::model::{self as clip, ClearScope, Kind};
use rightkit_clipboard_history::paste::{self, Choice};
use rightkit_clipboard_history::search as clip_search;
use rightkit_launcher::config::{self, Config};
use rightkit_launcher::files::Found;
use rightkit_launcher::input::{self, Target};
use rightkit_launcher::picks::{self, Age};
use rightkit_launcher::rank::{keyword_argument, score};
use rightkit_launcher::{dictionary, meaning, notes};
use rightkit_win_ui::glyphs::RowGlyph;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const RELATED_LIMIT: Duration = Duration::from_secs(8);

/// An answer to the held-shortcut question.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Conflict {
    /// The launcher takes the key.
    Take,
    /// The other program keeps it.
    Leave,
    /// Another key is chosen in the application.
    Choose,
}

/// What choosing a row is meant to do.
#[derive(Clone)]
pub enum Action {
    Open(String),
    Focus(isize),
    /// A page of the application.
    Page(&'static str),
    QuitAll,
    Copy(String),
    Paste(String),
    Command(String),
    NoteNew(String),
    NoteRestore(String),
    Inert,
    /// A clipboard history item.
    Clip(String, Kind),
    /// Asks before clearing clipboard history.
    ClipAsk(ClearScope),
    ClipClear(ClearScope),
    AskChatGpt(String),
    Conflict(Conflict),
    AiAsk(String),
    ChatOpen(String),
    Define(String),
    NoteEdit(String),
    /// One of the application's [`SystemAction`]s, by id.
    System(&'static str),
}

type Item = Row<Action>;

/// The name a file or folder row is titled with.
fn file_label(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Whether what an "open" row names, an address as typed or else a file, starts with `http`.
fn names_web(target: &str) -> bool {
    match input::typed_target(target, None) {
        Some(Target::Address) => target.starts_with("http"),
        _ => file_label(Path::new(target)).starts_with("http"),
    }
}

/// The mark a row shows where it has no file icon, from its section and what choosing it does.
/// `own_section` is the application's section, whose rows open its pages: `pages` gives the
/// marks of those, and any other page of it shows the drive. A note row titled `new_note`, the
/// words of [`Text::NewNote`], shows the compose mark.
pub fn row_glyph(
    row: &Row<Action>,
    own_section: &str,
    pages: &[(&str, RowGlyph)],
    new_note: &str,
) -> RowGlyph {
    match (row.section, &row.action) {
        ("answer", _) => RowGlyph::Calc,
        ("open", Action::Open(target)) if names_web(target) => RowGlyph::Globe,
        ("open", _) => RowGlyph::Folder,
        ("quicklinks", _) => RowGlyph::Link,
        ("clipboard" | "files", _) => RowGlyph::Doc,
        ("snippets", _) => RowGlyph::Quote,
        ("commands", _) => RowGlyph::Terminal,
        ("notes", Action::NoteNew(_)) => RowGlyph::Compose,
        ("notes", _) if row.title == new_note => RowGlyph::Compose,
        ("notes" | "dictionary", _) => RowGlyph::Note,
        ("actions", Action::AskChatGpt(_)) => RowGlyph::Bubble,
        ("actions", Action::AiAsk(_)) => RowGlyph::Sparkles,
        ("chat", _) => RowGlyph::Bubble,
        ("actions", _) => RowGlyph::Magnifier,
        ("hotkey", _) => RowGlyph::Sliders,
        (_, Action::System(_)) => RowGlyph::Power,
        (section, action) if section == own_section => pages
            .iter()
            .find(|(id, _)| matches!(action, Action::Page(page) if page == id))
            .map_or(RowGlyph::Drive, |&(_, glyph)| glyph),
        ("running", Action::QuitAll) => RowGlyph::Power,
        _ => RowGlyph::App,
    }
}

/// Where a typed question goes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AskTarget {
    Off,
    /// Answered in the launcher, and kept as a chat.
    Panel,
    ChatGpt,
}

impl AskTarget {
    /// The target of the stored ask setting (`inLauncher`, `chatgpt`); anything else is off.
    pub fn of_setting(value: &str) -> Self {
        match value {
            "inLauncher" => AskTarget::Panel,
            "chatgpt" => AskTarget::ChatGpt,
            _ => AskTarget::Off,
        }
    }
}

/// The most rows of each kind, and the clipboard characters a placeholder takes.
#[derive(Clone, Copy)]
pub struct Limits {
    pub links: usize,
    pub recent: usize,
    pub running: usize,
    pub apps: usize,
    pub notes: usize,
    pub chats: usize,
    pub own: usize,
    pub clips: usize,
    pub clipboard_chars: usize,
}

/// The user's choices and the application's ids, read when rows are built or chosen.
pub struct Options {
    pub limits: Limits,
    pub ask_target: AskTarget,
    pub calculator: bool,
    pub web_search: bool,
    pub web_engine: String,
    pub dictionary: bool,
    pub clipboard: bool,
    /// Whether the application's own pages and drive rows are listed.
    pub own_commands: bool,
    pub note_editor: bool,
    /// The section of the application's own rows.
    pub own_section: &'static str,
    pub usage_page: &'static str,
    pub storage_page: &'static str,
    pub cleanup_page: &'static str,
    /// The engine method that answers the saved cleanup report.
    pub cleanup_method: &'static str,
    /// Words that make the drive rows and the saved cleanup report all match.
    pub storage_words: &'static [&'static str],
    /// What is typed, in any case, for the row that closes every program.
    pub quit_all_query: &'static str,
}

/// One of the application's pages: its row title, page id and subtitle.
pub struct Page {
    pub title: &'static str,
    pub page: &'static str,
    pub note: &'static str,
}

/// A usage reading: listed when the query scores on `title` or starts one of `words`.
pub struct UsageRow {
    pub title: String,
    pub words: &'static [&'static str],
    pub summary: String,
}

/// A system action of the application's, listed when the query scores on `title`.
pub struct SystemAction {
    pub id: &'static str,
    pub title: String,
    pub note: String,
}

/// A drive and its sizes as the application writes them.
pub struct Drive {
    pub root: String,
    pub used_fraction: f32,
    pub free: String,
    pub total: String,
}

/// How full a drive is: from 90 percent almost full, from 70 filling up.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fullness {
    Room,
    Filling,
    AlmostFull,
}

/// A title or subtitle the application words.
pub enum Text<'a> {
    Pinned,
    PinnedRunning,
    Running,
    RunningCloses,
    QuitAll,
    QuitAllNote,
    Conversion {
        amount: &'a str,
        from: &'a str,
        target: &'a str,
    },
    CopyResult(&'a str),
    Open(&'a str),
    OpenInBrowser,
    AskEmpty,
    AskEmptyChatGpt,
    AskEmptyPanel,
    AskPanel(&'a str),
    AskPanelNote,
    AskChatGpt(&'a str),
    AskChatGptNote,
    Search {
        engine: &'a str,
        query: &'a str,
    },
    SearchNote,
    NoChats,
    NoChatsNote,
    Define(&'a str),
    DefineNote,
    UseShortcut,
    UseShortcutNote(&'a str),
    KeepShortcut(&'a str),
    KeepShortcutNote,
    ChooseShortcut,
    ChooseShortcutNote,
    NewNote,
    NewNoteEmpty,
    NoNotes,
    NoteDeleted(&'a str),
    NoteEdited {
        when: &'a str,
        pinned: bool,
    },
    Drive {
        letter: &'a str,
        free: &'a str,
        total: &'a str,
    },
    DriveUsed {
        percent: u32,
        fullness: Fullness,
    },
    Cleanup {
        items: usize,
        freed: &'a str,
    },
    CleanupFound(Age),
    CleanupOpen,
    CleanupNone,
    ClearNote(ClearScope),
    ClearConfirm(usize),
    ClearConfirmNote(ClearScope),
    FilesCapped,
    FilesCappedNote,
}

/// The application's part of the result list and of its actions.
pub trait ResultHost: Copy + Send + 'static {
    fn text(&self, text: Text<'_>) -> String;
    fn options(&self) -> Options;
    /// Where notes are kept.
    fn notes_dir(&self) -> Option<PathBuf>;
    /// Today, as the `{date}` placeholder writes it.
    fn today(&self) -> String;
    /// Seconds east of UTC, for dates in a clipboard query.
    fn utc_offset(&self) -> i64;
    fn pages(&self) -> Vec<Page>;
    fn usage_rows(&self) -> Vec<UsageRow>;
    fn system_actions(&self) -> Vec<SystemAction> {
        Vec::new()
    }
    /// Runs the chosen [`SystemAction`].
    fn run_system_action(&self, _id: &'static str) {}
    fn drives(&self) -> Vec<Drive>;
    fn size_text(&self, bytes: u64) -> String;
    fn open_page(&self, page: &'static str);
    /// Opens the place where the launcher's key is chosen.
    fn choose_hotkey(&self);
    /// Shows a clipboard item in the history browser.
    fn open_clip_at(&self, id: &str);
    fn copy_text(&self, text: &str) -> bool;
    /// A file taken along with the next question.
    fn take_attachment(&self) -> Option<PathBuf>;
    /// The question was not answered; its attachment is kept elsewhere.
    fn ask_failed(&self, question: &str, attachment: &Path);
}

fn exists(path: &str) -> bool {
    path.starts_with(store::PREFIX) || Path::new(path).exists()
}

fn clipboard_text(chars: usize) -> String {
    apps::clipboard_text(chars).unwrap_or_default()
}

/// `body` with the clipboard and date placeholders filled.
pub fn snippet_text<H: ResultHost>(host: H, body: &str) -> String {
    let clipboard = clipboard_text(host.options().limits.clipboard_chars);
    config::fill(
        body,
        &[
            ("argument", ""),
            ("clipboard", &clipboard),
            ("date", &host.today()),
        ],
    )
}

/// The rows of `query`; for an empty query the pinned, recent and running programs.
pub fn rows<H: ResultHost>(host: H, view: &View<'_, Action>, text: &str) -> Vec<Item> {
    let options = host.options();
    if text.is_empty() {
        let mut items = pinned_items(host, view);
        items.extend(recent_items(host, view, &options));
        items.extend(running_items(host, view, &options));
        return items;
    }
    let mut items = answer_items(host, view, text, &options);
    items.extend(view.group("open"));
    items.extend(app_items(host, view, text, &options));
    items.extend(view.group("quicklinks"));
    items.extend(view.group("snippets"));
    items.extend(command_items(view.config, text, &options));
    items.extend(view.files.iter().cloned());
    items.extend(view.group("notes"));
    items.extend(own_items(host, text, &options));
    items.extend(view.group("storage"));
    items.extend(view.group("clips"));
    let related: Vec<Item> = view
        .related
        .iter()
        .filter(|row| !items.iter().any(|listed| same_target(listed, row)))
        .cloned()
        .collect();
    items.extend(related);
    items.extend(dictionary_items(host, text, &options));
    items.extend(chat_items(host, view, text, &options));
    items.extend(action_items(host, view, text, &options));
    items
}

/// Whether two rows lead to one item. A title alone does not say: two notes may share one.
fn same_target(a: &Item, b: &Item) -> bool {
    match (&a.action, &b.action) {
        (Action::Open(a) | Action::NoteEdit(a), Action::Open(b) | Action::NoteEdit(b))
        | (Action::Paste(a), Action::Paste(b))
        | (Action::Clip(a, _), Action::Clip(b, _)) => a == b,
        _ => false,
    }
}

/// The rows that are slow to build, as a job for a worker thread.
pub fn background_rows<H: ResultHost>(
    host: H,
    config: &Config,
    text: &str,
) -> Box<dyn FnOnce() -> Groups<Action> + Send> {
    let (config, text) = (config.clone(), text.to_string());
    Box::new(move || {
        let options = host.options();
        vec![
            ("open", open_rows(host, &text)),
            ("quicklinks", quicklink_rows(host, &config, &text, &options)),
            ("snippets", snippet_rows(host, &config, &text, &options)),
            ("notes", note_rows(host, &config, &text, &options)),
            ("clips", clip_rows(host, &text, &options)),
            ("storage", storage_rows(host, &text, &options)),
        ]
    })
}

/// The sections whose titles count as name matches.
const NAMED: [&str; 9] = [
    "open",
    "apps",
    "running",
    "quicklinks",
    "snippets",
    "commands",
    "files",
    "notes",
    "clipboard",
];
const NOTES_SEARCHED: usize = 500;
const NOTE_CHARS: usize = 8 * 1024;

static SENT: AtomicBool = AtomicBool::new(false);

/// The rows found by meaning while the host's `launcherMeaningSearch` switch is on: notes,
/// snippets and clipboard text go to the engine's `launcher.related`, which answers keys. With
/// the switch off nothing is read or sent beyond one call that makes the engine drop vectors.
pub fn related_rows<H: ResultHost>(
    host: H,
    config: &Config,
    text: &str,
    listed: &[Item],
) -> Option<Box<dyn FnOnce() -> Vec<Item> + Send>> {
    if !panel_host::switch_on("launcherMeaningSearch") {
        return SENT.swap(false, Ordering::AcqRel).then(|| {
            Box::new(|| {
                if let Err(_unreachable) = panel_host::engine_call_within(
                    "launcher.related",
                    serde_json::json!({ "off": true }),
                    RELATED_LIMIT,
                ) {
                    SENT.store(true, Ordering::Release);
                }
                Vec::new()
            }) as Box<dyn FnOnce() -> Vec<Item> + Send>
        });
    }
    if text.trim().is_empty() {
        return None;
    }
    let names: Vec<String> = listed
        .iter()
        .filter(|row| NAMED.contains(&row.section))
        .map(|row| row.title.clone())
        .collect();
    if !meaning::eligible(
        meaning::Sources::ALL,
        text,
        names.iter().map(String::as_str),
    ) {
        return None;
    }
    let (config, text) = (config.clone(), text.to_string());
    Some(Box::new(move || meant_rows(host, &config, &text, &names)))
}

fn meant_rows<H: ResultHost>(host: H, config: &Config, text: &str, names: &[String]) -> Vec<Item> {
    let options = host.options();
    let mut texts: Vec<(String, meaning::Kind, String)> = Vec::new();
    let mut rows: BTreeMap<String, Item> = BTreeMap::new();
    if let Some(base) = host.notes_dir().filter(|_| !config.notes_off) {
        for note in notes::list(&base, false, "")
            .into_iter()
            .take(NOTES_SEARCHED)
        {
            let Ok(body) = std::fs::read_to_string(&note.path) else {
                continue;
            };
            let body: String = body.chars().take(NOTE_CHARS).collect();
            let path = note.path.to_string_lossy().into_owned();
            let key = format!("note:{path}");
            texts.push((key.clone(), meaning::Kind::Note, body.clone()));
            let action = if options.note_editor {
                Action::NoteEdit(path)
            } else {
                Action::Open(path)
            };
            rows.insert(
                key,
                Item::new("related", note.title, first_line(&body), action),
            );
        }
    }
    for snippet in &config.snippets {
        let key = format!("snippet:{}", snippet.name);
        let body = format!("{}\n{}", snippet.name, snippet.body);
        texts.push((key.clone(), meaning::Kind::Snippet, body));
        rows.insert(
            key,
            Item::new(
                "related",
                snippet.name.clone(),
                first_line(&snippet.body),
                Action::Paste(snippet_text(host, &snippet.body)),
            ),
        );
    }
    if options.clipboard {
        for item in clip::snapshot().items.iter().filter(|item| !item.concealed) {
            let Some(body) = item.spoken().map(|(_, preview)| preview) else {
                continue;
            };
            let key = format!("clip:{}", item.id);
            texts.push((key.clone(), meaning::Kind::Clipboard, body.to_string()));
            rows.insert(
                key,
                Item::new(
                    "related",
                    first_line(body),
                    String::new(),
                    Action::Clip(item.id.clone(), item.kind),
                ),
            );
        }
    }
    let request = meaning::request(text, names, || {
        let texts = texts.iter().map(|(key, kind, body)| meaning::Text {
            key,
            kind: *kind,
            body,
            private: false,
        });
        texts.collect::<Vec<_>>()
    });
    let Some(params) = request else {
        return Vec::new();
    };
    SENT.store(true, Ordering::Release);
    let Ok(answer) = panel_host::engine_call_within("launcher.related", params, RELATED_LIMIT)
    else {
        return Vec::new();
    };
    answer["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|key| rows.remove(key.as_str()?))
        .collect()
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .chars()
        .take(120)
        .collect()
}

/// The found files, with a note when the search stopped at its memory limit.
pub fn file_rows<H: ResultHost>(host: H, found: Vec<Found>, capped: bool) -> Vec<Item> {
    let mut rows: Vec<Item> = found
        .into_iter()
        .map(|found| Item {
            icon: Some(found.path.clone()),
            ..Item::new("files", found.name, found.folder, Action::Open(found.path))
        })
        .collect();
    if capped {
        rows.push(inert(
            "files",
            host.text(Text::FilesCapped),
            host.text(Text::FilesCappedNote),
        ));
    }
    rows
}

fn app_item(section: &'static str, name: &str, path: &str, window: isize) -> Item {
    Item {
        section,
        title: name.to_string(),
        subtitle: None,
        icon: Some(path.to_string()),
        pin: Some(path.to_string()),
        window,
        usage: Some(format!("app:{path}")),
        kept: None,
        action: if window != 0 && section == "running" {
            Action::Focus(window)
        } else {
            Action::Open(path.to_string())
        },
    }
}

fn running_by_path(view: &View<'_, Action>) -> BTreeMap<String, isize> {
    view.running
        .iter()
        .map(|app| (app.path.to_lowercase(), app.window))
        .collect()
}

fn pinned_items<H: ResultHost>(host: H, view: &View<'_, Action>) -> Vec<Item> {
    let running = running_by_path(view);
    view.pins
        .iter()
        .filter(|path| exists(path))
        .map(|path| {
            let window = running.get(&path.to_lowercase()).copied().unwrap_or(0);
            let subtitle = if window != 0 {
                host.text(Text::PinnedRunning)
            } else {
                host.text(Text::Pinned)
            };
            Item {
                subtitle: Some(subtitle),
                ..app_item("pinned", &apps::program_name(path), path, window)
            }
        })
        .collect()
}

fn recent_items<H: ResultHost>(host: H, view: &View<'_, Action>, options: &Options) -> Vec<Item> {
    let running = running_by_path(view);
    picks::recent(
        view.usage,
        "app:",
        10,
        options.limits.recent,
        picks::now_seconds(),
        |path| !view.pins.iter().any(|pin| pin == path) && exists(path),
    )
    .into_iter()
    .map(|path| {
        let window = running.get(&path.to_lowercase()).copied().unwrap_or(0);
        Item {
            subtitle: (window != 0).then(|| host.text(Text::Running)),
            ..app_item("apps", &apps::program_name(&path), &path, window)
        }
    })
    .collect()
}

fn running_items<H: ResultHost>(host: H, view: &View<'_, Action>, options: &Options) -> Vec<Item> {
    view.running
        .iter()
        .take(options.limits.running)
        .map(|app| {
            let subtitle = if view.pins.contains(&app.path) {
                host.text(Text::PinnedRunning)
            } else {
                host.text(Text::RunningCloses)
            };
            Item {
                subtitle: Some(subtitle),
                ..app_item("running", &app.name, &app.path, app.window)
            }
        })
        .collect()
}

fn inert(section: &'static str, title: String, subtitle: String) -> Item {
    Item::new(section, title, subtitle, Action::Inert)
}

fn app_items<H: ResultHost>(
    host: H,
    view: &View<'_, Action>,
    text: &str,
    options: &Options,
) -> Vec<Item> {
    let limit = options.limits.apps;
    let mut out = Vec::new();
    if text.eq_ignore_ascii_case(options.quit_all_query) {
        out.push(Item::new(
            "running",
            host.text(Text::QuitAll),
            host.text(Text::QuitAllNote),
            Action::QuitAll,
        ));
    }
    let now = picks::now_seconds();
    let found = picks::ranked(
        text,
        view.apps,
        |app| &app.name,
        |app| view.usage.bonus(&format!("app:{}", app.path), now),
        limit,
    );
    for app in found {
        let pinned = view.pins.contains(&app.path);
        out.push(Item {
            subtitle: pinned.then(|| host.text(Text::Pinned)),
            ..app_item("apps", &app.name, &app.path, 0)
        });
    }
    for app in view.running {
        if out.len() > limit {
            break;
        }
        let listed = out
            .iter()
            .any(|item| item.title.eq_ignore_ascii_case(&app.name));
        if !listed && score(text, &app.name).is_some() {
            out.push(Item {
                subtitle: Some(host.text(Text::RunningCloses)),
                ..app_item("running", &app.name, &app.path, app.window)
            });
        }
    }
    out
}

fn answer_items<H: ResultHost>(
    host: H,
    view: &View<'_, Action>,
    text: &str,
    options: &Options,
) -> Vec<Item> {
    let answer = picks::answer(
        text,
        view.rates,
        options.calculator,
        |amount, from, target| {
            host.text(Text::Conversion {
                amount,
                from,
                target,
            })
        },
    );
    answer
        .map(|answer| {
            let note = answer
                .detail
                .unwrap_or_else(|| host.text(Text::CopyResult(text)));
            Item::new("answer", answer.title, note, Action::Copy(answer.copy))
        })
        .into_iter()
        .collect()
}

fn open_rows<H: ResultHost>(host: H, text: &str) -> Vec<Item> {
    let home = rightkit_env::var_os("USERPROFILE");
    let path = match input::typed_target(text, home.as_deref()) {
        Some(Target::Address) => {
            return vec![Item::new(
                "open",
                host.text(Text::Open(text)),
                host.text(Text::OpenInBrowser),
                Action::Open(text.to_string()),
            )];
        }
        Some(Target::Path(path)) => path,
        None => return Vec::new(),
    };
    if !path.exists() {
        return Vec::new();
    }
    let shown = path.to_string_lossy().into_owned();
    let name = file_label(&path);
    vec![Item {
        icon: Some(shown.clone()),
        ..Item::new(
            "open",
            host.text(Text::Open(&name)),
            shown.clone(),
            Action::Open(shown),
        )
    }]
}

fn quicklink_rows<H: ResultHost>(
    host: H,
    config: &Config,
    text: &str,
    options: &Options,
) -> Vec<Item> {
    let chars = options.limits.clipboard_chars;
    picks::quicklinks(
        config,
        text,
        || clipboard_text(chars),
        &host.today(),
        options.limits.links,
    )
    .into_iter()
    .map(|(title, target)| Item::new("quicklinks", title, target.clone(), Action::Open(target)))
    .collect()
}

fn snippet_rows<H: ResultHost>(
    host: H,
    config: &Config,
    text: &str,
    options: &Options,
) -> Vec<Item> {
    let chars = options.limits.clipboard_chars;
    picks::snippets(
        config,
        text,
        || clipboard_text(chars),
        &host.today(),
        options.limits.links,
    )
    .into_iter()
    .map(|found| {
        Item::new(
            "snippets",
            found.title,
            found.first_line,
            Action::Paste(found.body),
        )
    })
    .collect()
}

fn command_items(config: &Config, text: &str, options: &Options) -> Vec<Item> {
    picks::commands(config, text, options.limits.links)
        .into_iter()
        .map(|(title, shown, line)| Item::new("commands", title, shown, Action::Command(line)))
        .collect()
}

fn action_items<H: ResultHost>(
    host: H,
    view: &View<'_, Action>,
    text: &str,
    options: &Options,
) -> Vec<Item> {
    let mut out = Vec::new();
    if text.is_empty() {
        return out;
    }
    let argument = keyword_argument(text, "ask").or_else(|| keyword_argument(text, "ai"));
    let target = options.ask_target;
    if argument.as_deref() == Some("") && target != AskTarget::Off {
        if target == AskTarget::Panel && !view.chats.is_empty() {
            return chat_rows(host, view, "", options);
        }
        let subtitle = if target == AskTarget::ChatGpt {
            host.text(Text::AskEmptyChatGpt)
        } else {
            host.text(Text::AskEmptyPanel)
        };
        out.push(inert("actions", host.text(Text::AskEmpty), subtitle));
        return out;
    }
    let question = argument
        .filter(|question| !question.is_empty())
        .unwrap_or_else(|| text.to_string());
    let shown: String = question.chars().take(80).collect();
    match target {
        AskTarget::Panel => out.push(Item::new(
            "actions",
            host.text(Text::AskPanel(&shown)),
            host.text(Text::AskPanelNote),
            Action::AiAsk(question),
        )),
        AskTarget::ChatGpt => out.push(Item::new(
            "actions",
            host.text(Text::AskChatGpt(&shown)),
            host.text(Text::AskChatGptNote),
            Action::AskChatGpt(question),
        )),
        AskTarget::Off => {}
    }
    if options.web_search {
        let (name, base) = config::web_engine(&options.web_engine);
        let shown: String = text.chars().take(80).collect();
        out.push(Item::new(
            "actions",
            host.text(Text::Search {
                engine: name,
                query: &shown,
            }),
            host.text(Text::SearchNote),
            Action::Open(format!("{base}{}", config::encode_query(text))),
        ));
    }
    out
}

fn chat_items<H: ResultHost>(
    host: H,
    view: &View<'_, Action>,
    text: &str,
    options: &Options,
) -> Vec<Item> {
    if options.ask_target != AskTarget::Panel {
        return Vec::new();
    }
    let Some(argument) = keyword_argument(text, "chat") else {
        return Vec::new();
    };
    chat_rows(host, view, &argument, options)
}

fn chat_rows<H: ResultHost>(
    host: H,
    view: &View<'_, Action>,
    argument: &str,
    options: &Options,
) -> Vec<Item> {
    let wanted = argument.to_lowercase();
    let mut shown: Vec<&chat::Entry> = view
        .chats
        .iter()
        .filter(|entry| {
            wanted.is_empty()
                || entry.question.to_lowercase().contains(&wanted)
                || entry.answer.to_lowercase().contains(&wanted)
        })
        .collect();
    shown.sort_by_key(|entry| !entry.pinned);
    if shown.is_empty() {
        return vec![inert(
            "chat",
            host.text(Text::NoChats),
            host.text(Text::NoChatsNote),
        )];
    }
    shown
        .into_iter()
        .take(options.limits.chats)
        .map(|entry| {
            let line: String = entry
                .answer
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .chars()
                .take(120)
                .collect();
            let subtitle = if entry.pinned {
                format!("{} \u{00B7} {line}", host.text(Text::Pinned))
            } else {
                line
            };
            Item {
                kept: Some(Kept::Chat(entry.id.clone())),
                ..Item::new(
                    "chat",
                    entry.question.chars().take(120).collect(),
                    subtitle,
                    Action::ChatOpen(entry.id.clone()),
                )
            }
        })
        .collect()
}

fn dictionary_items<H: ResultHost>(host: H, text: &str, options: &Options) -> Vec<Item> {
    if !options.dictionary {
        return Vec::new();
    }
    let Some(argument) = keyword_argument(text, "define") else {
        return Vec::new();
    };
    let Some(word) = dictionary::word_of(&argument) else {
        return Vec::new();
    };
    vec![Item::new(
        "dictionary",
        host.text(Text::Define(&word)),
        host.text(Text::DefineNote),
        Action::Define(word),
    )]
}

/// The rows of the held-shortcut question, naming the program that holds the key.
pub fn conflict_rows<H: ResultHost>(host: H, holder: &str) -> Vec<Item> {
    vec![
        Item::new(
            "hotkey",
            host.text(Text::UseShortcut),
            host.text(Text::UseShortcutNote(holder)),
            Action::Conflict(Conflict::Take),
        ),
        Item::new(
            "hotkey",
            host.text(Text::KeepShortcut(holder)),
            host.text(Text::KeepShortcutNote),
            Action::Conflict(Conflict::Leave),
        ),
        Item::new(
            "hotkey",
            host.text(Text::ChooseShortcut),
            host.text(Text::ChooseShortcutNote),
            Action::Conflict(Conflict::Choose),
        ),
    ]
}

fn note_rows<H: ResultHost>(host: H, config: &Config, text: &str, options: &Options) -> Vec<Item> {
    if config.notes_off {
        return Vec::new();
    }
    let Some(base) = host.notes_dir() else {
        return Vec::new();
    };
    let now = picks::now_seconds() as u64;
    let mut out = Vec::new();
    if let Some(start) = keyword_argument(text, "note") {
        let subtitle = if start.is_empty() {
            host.text(Text::NewNoteEmpty)
        } else {
            start.chars().take(140).collect()
        };
        out.push(Item::new(
            "notes",
            host.text(Text::NewNote),
            subtitle,
            Action::NoteNew(start),
        ));
        return out;
    }
    let Some(wanted) = keyword_argument(text, "notes") else {
        return out;
    };
    let trash = wanted.eq_ignore_ascii_case("trash");
    let query = if trash { "" } else { wanted.as_str() };
    for note in notes::list(&base, trash, query)
        .into_iter()
        .take(options.limits.notes)
    {
        let path = note.path.to_string_lossy().into_owned();
        let kept = (!trash).then(|| Kept::Note(note.path.clone()));
        let when = notes::ago(note.at, now);
        let (subtitle, action) = if trash {
            (
                host.text(Text::NoteDeleted(&when)),
                Action::NoteRestore(path),
            )
        } else {
            (
                host.text(Text::NoteEdited {
                    when: &when,
                    pinned: note.pinned,
                }),
                Action::NoteEdit(path),
            )
        };
        out.push(Item {
            kept,
            ..Item::new("notes", note.title, subtitle, action)
        });
    }
    if out.is_empty() && !trash {
        out.push(Item::new(
            "notes",
            host.text(Text::NewNote),
            host.text(Text::NoNotes),
            Action::NoteNew(String::new()),
        ));
    }
    out
}

fn own_items<H: ResultHost>(host: H, text: &str, options: &Options) -> Vec<Item> {
    if text.chars().count() < 2 || !options.own_commands {
        return Vec::new();
    }
    let limit = options.limits.own;
    let mut out: Vec<Item> = host
        .pages()
        .into_iter()
        .filter(|page| score(text, page.title).is_some())
        .take(limit)
        .map(|page| {
            Item::new(
                options.own_section,
                page.title.to_string(),
                page.note.to_string(),
                Action::Page(page.page),
            )
        })
        .collect();
    out.extend(
        host.system_actions()
            .into_iter()
            .filter(|action| score(text, &action.title).is_some())
            .map(|action| {
                Item::new(
                    options.own_section,
                    action.title,
                    action.note,
                    Action::System(action.id),
                )
            }),
    );
    if options.clipboard {
        for scope in ClearScope::ALL {
            if score(text, &scope.title()).is_some() {
                out.push(clip_clear_item(host, scope));
            }
        }
    }
    let typed = text.trim().to_lowercase();
    for reading in host.usage_rows() {
        if out.len() >= limit {
            break;
        }
        let by_word = !typed.is_empty() && reading.words.iter().any(|w| w.starts_with(&typed));
        if score(text, &reading.title).is_some() || by_word {
            out.push(Item::new(
                options.own_section,
                reading.title,
                reading.summary,
                Action::Page(options.usage_page),
            ));
        }
    }
    out
}

fn storage_rows<H: ResultHost>(host: H, text: &str, options: &Options) -> Vec<Item> {
    if text.chars().count() < 2 || !options.own_commands {
        return Vec::new();
    }
    let generic = options
        .storage_words
        .iter()
        .any(|&word| score(text, word).is_some());
    let mut out: Vec<Item> = Vec::new();
    for drive in host.drives() {
        let letter = drive.root.trim_end_matches('\\');
        if !generic && score(text, letter).is_none() {
            continue;
        }
        let used = f64::from(drive.used_fraction);
        let fullness = if used >= 0.9 {
            Fullness::AlmostFull
        } else if used >= 0.7 {
            Fullness::Filling
        } else {
            Fullness::Room
        };
        out.push(Item::new(
            options.own_section,
            host.text(Text::Drive {
                letter,
                free: &drive.free,
                total: &drive.total,
            }),
            host.text(Text::DriveUsed {
                percent: (used * 100.0).round() as u32,
                fullness,
            }),
            Action::Page(options.storage_page),
        ));
    }
    if generic {
        out.push(cleanup_item(host, options));
    }
    out
}

fn cleanup_item<H: ResultHost>(host: H, options: &Options) -> Item {
    let saved = panel_host::engine_call_within(
        options.cleanup_method,
        serde_json::json!({}),
        Duration::from_secs(1),
    )
    .ok();
    let report = saved.as_ref().and_then(|data| {
        let items = data.get("findings")?.as_array()?.len();
        let safe = data.get("safe_bytes").and_then(serde_json::Value::as_f64)?;
        let scanned = data.get("scanned_at").and_then(serde_json::Value::as_f64)?;
        Some((items, safe, scanned))
    });
    let (title, note) = match report {
        Some((items, safe, scanned)) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(scanned);
            let freed = host.size_text(safe.max(0.0) as u64);
            (
                host.text(Text::Cleanup {
                    items,
                    freed: &freed,
                }),
                host.text(Text::CleanupFound(picks::age(scanned, now))),
            )
        }
        None => (host.text(Text::CleanupOpen), host.text(Text::CleanupNone)),
    };
    Item::new(
        options.own_section,
        title,
        note,
        Action::Page(options.cleanup_page),
    )
}

fn clip_rows<H: ResultHost>(host: H, text: &str, options: &Options) -> Vec<Item> {
    if !options.clipboard {
        return Vec::new();
    }
    let Some(argument) =
        keyword_argument(text, "clip").or_else(|| keyword_argument(text, "clipboard"))
    else {
        return Vec::new();
    };
    let offset = host.utc_offset();
    let snapshot = clip::snapshot();
    let now = clip::now();
    let query = clip_search::parse_query(&argument, offset);
    clip_search::search(
        &snapshot.items,
        &snapshot.boards,
        &clip_search::View::History,
        &query,
        now,
        options.limits.clips,
    )
    .into_iter()
    .map(|index| {
        let item = &snapshot.items[index];
        let title: String = item
            .spoken()
            .map_or("", |(_, preview)| preview)
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .chars()
            .take(120)
            .collect();
        let title = if title.is_empty() {
            item.kind.as_str().to_string()
        } else {
            title
        };
        let mut parts = vec![notes::ago(item.used as u64, now as u64)];
        if let Some(app) = &item.source {
            parts.push(app.name.clone());
        }
        let mut kind = item.kind.as_str().to_string();
        kind[..1].make_ascii_uppercase();
        parts.push(kind);
        Item::new(
            "clipboard",
            title,
            parts.join(" \u{00B7} "),
            Action::Clip(item.id.clone(), item.kind),
        )
    })
    .collect()
}

fn clip_clear_item<H: ResultHost>(host: H, scope: ClearScope) -> Item {
    Item::new(
        "clipboard",
        scope.title(),
        host.text(Text::ClearNote(scope)),
        Action::ClipAsk(scope),
    )
}

fn clip_confirm_item<H: ResultHost>(host: H, scope: ClearScope, count: usize) -> Item {
    Item::new(
        "clipboard",
        host.text(Text::ClearConfirm(count)),
        host.text(Text::ClearConfirmNote(scope)),
        Action::ClipClear(scope),
    )
}

/// What choosing `row` does; `previous` is the window that had the keyboard.
pub fn activate<H: ResultHost>(host: H, row: &Item, previous: isize) -> Activation<Action> {
    let note_editor = host.options().note_editor;
    match row.action.clone() {
        Action::Command(line) => Activation::Command {
            title: row.title.clone(),
            line,
        },
        Action::AiAsk(question) => ask(host, question),
        Action::ChatOpen(id) => Activation::Chat { id },
        Action::Define(word) => Activation::Define {
            title: host.text(Text::Define(&word)),
            word,
        },
        Action::NoteEdit(path) => Activation::Edit { path },
        Action::NoteNew(text) if note_editor => Activation::NewNote { text },
        Action::NoteRestore(path) if note_editor => Activation::RestoreNote { path },
        Action::ClipAsk(scope) => {
            let count = clip::with(|store| store.scope_count(scope, clip::now()));
            Activation::Rows(vec![clip_confirm_item(host, scope, count)])
        }
        Action::Clip(id, _) => Activation::close(move || {
            paste::choose(&id, Choice::Paste, previous);
        }),
        Action::Copy(text) => Activation::Close {
            give_back: true,
            paste: false,
            then: Some(Box::new(move || host.copy_text(&text))),
        },
        Action::Paste(text) => Activation::Close {
            give_back: true,
            paste: true,
            then: Some(Box::new(move || host.copy_text(&text))),
        },
        Action::Open(target) => Activation::close(move || apps::open(&target)),
        Action::Focus(window) => Activation::close(move || apps::focus(window)),
        Action::Page(page) => Activation::close(move || host.open_page(page)),
        Action::NoteNew(text) => Activation::close(move || {
            let made = host
                .notes_dir()
                .is_some_and(|base| panel::open_new_note(&base, &text));
            if !made {
                panel_host::log_info("launcher", &[("note", "not_made")]);
            }
        }),
        Action::NoteRestore(path) => Activation::close(move || {
            if let Some(base) = host.notes_dir() {
                panel::open_restored_note(&base, Path::new(&path));
            }
        }),
        Action::Inert => Activation::close(|| {}),
        Action::ClipClear(scope) => Activation::close(move || {
            clip::with(|store| store.clear_scope(scope, clip::now()));
        }),
        Action::AskChatGpt(question) => {
            Activation::close(move || apps::open(&config::chatgpt_url(&question)))
        }
        Action::Conflict(Conflict::Choose) => Activation::close(move || host.choose_hotkey()),
        Action::Conflict(answer) => Activation::ConflictAnswer {
            take: answer == Conflict::Take,
        },
        Action::QuitAll => Activation::close(apps::quit_all),
        Action::System(id) => Activation::close(move || host.run_system_action(id)),
    }
}

/// What Return does on a clipboard row: Ctrl shows it in the history, Shift pastes it plain.
pub fn enter<H: ResultHost>(
    host: H,
    row: &Item,
    ctrl: bool,
    shift: bool,
    previous: isize,
) -> Option<Activation<Action>> {
    let Action::Clip(id, _) = row.action.clone() else {
        return None;
    };
    Some(Activation::close(move || {
        if ctrl {
            host.open_clip_at(&id);
        } else {
            let choice = if shift { Choice::Plain } else { Choice::Paste };
            paste::choose(&id, choice, previous);
        }
    }))
}

fn ask<H: ResultHost>(host: H, question: String) -> Activation<Action> {
    let attachment = host.take_attachment();
    let shown: String = question.chars().take(60).collect();
    let asked = question.clone();
    Activation::Ask {
        title: host.text(Text::AskPanel(&shown)),
        question,
        job: Box::new(move || {
            let answer = chat::ask(&asked);
            if let Some(file) = attachment
                && answer.is_err()
            {
                host.ask_failed(&asked, &file);
            }
            answer
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(section: &'static str, action: Action) -> RowGlyph {
        let row = Item::new(section, String::new(), String::new(), action);
        let pages = [("cleanup", RowGlyph::Sparkles)];
        row_glyph(&row, "own", &pages, "New note")
    }

    #[test]
    fn a_row_is_marked_by_its_section_and_action() {
        let address = Action::Open("http://a".to_string());
        assert_eq!(mark("open", address), RowGlyph::Globe);
        let folder = Action::Open("C:\\a".to_string());
        assert_eq!(mark("open", folder), RowGlyph::Folder);
        let web_file = Action::Open("C:\\a\\httpd.conf".to_string());
        assert_eq!(mark("open", web_file), RowGlyph::Globe);
        let shouted = Action::Open("HTTP://a/httpd".to_string());
        assert_eq!(mark("open", shouted), RowGlyph::Folder);
        let note = Action::NoteNew(String::new());
        assert_eq!(mark("notes", note), RowGlyph::Compose);
        let saved = Action::NoteEdit(String::new());
        assert_eq!(mark("notes", saved), RowGlyph::Note);
        let edit = Action::NoteEdit(String::new());
        let titled = Item::new("notes", "New note".to_string(), String::new(), edit);
        assert_eq!(
            row_glyph(&titled, "own", &[], "New note"),
            RowGlyph::Compose
        );
        assert_eq!(mark("own", Action::Page("cleanup")), RowGlyph::Sparkles);
        assert_eq!(mark("own", Action::Page("storage")), RowGlyph::Drive);
        assert_eq!(mark("running", Action::QuitAll), RowGlyph::Power);
        assert_eq!(mark("running", Action::Focus(1)), RowGlyph::App);
    }
}
