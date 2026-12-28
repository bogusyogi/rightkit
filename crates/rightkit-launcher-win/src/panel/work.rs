//! Work done off the panel's thread, and what the panel does with the answers.

use super::input::QUERY_MAX;
use super::output::{AskState, AskView, Output};
use super::window::{
    PASTE_MS, PASTE_TIMER, Panel, WM_AI_ANSWER, WM_APPS, WM_DEFINE, WM_FILE_ROWS, WM_ICONS,
    WM_OUTPUT, WM_RELATED_ROWS, WM_SLOW_ROWS, with_panel,
};
use super::{Activation, App, Groups, ListHost, Row, View};
use crate::apps::{self, Running};
use crate::{chat, store};
use rightkit_launcher::{
    commands::{self, Outcome},
    dictionary,
    files::Found,
    notes as launcher_notes, picks, rates,
};
use rightkit_win_ui::fileicon;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::SetTimer;

const APPS_FRESH_SECS: u64 = 120;
const ICONS_MAX: usize = 400;
const SCAN_DEPTH: usize = 3;
const USAGE_KEPT: usize = 300;
const CHAT_TITLE: usize = 80;
const FILES_MAX: usize = 6;

static ICONS: Mutex<Option<HashMap<String, Arc<fileicon::Icon>>>> = Mutex::new(None);
static ICONS_ASKED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Rows of a worker thread, with the generation and the text they were made for.
type Rows<A> = (u64, String, Vec<Row<A>>);

pub(super) struct Scanned {
    pub(super) apps: Option<Vec<App>>,
    pub(super) running: Vec<Running>,
}

type FileRows = (u64, String, Vec<Found>, bool);
type AiAnswer = (u32, String, Result<chat::Reply, String>);

/// What worker threads leave for the panel's thread.
pub(super) struct Mail<A> {
    generation: AtomicU64,
    scanning: AtomicBool,
    apps_at: AtomicU64,
    pub(super) scanned: Mutex<Option<Scanned>>,
    pub(super) files: Mutex<Option<FileRows>>,
    pub(super) slow: Mutex<Option<(u64, String, Groups<A>)>>,
    pub(super) related: Mutex<Option<Rows<A>>>,
    answer: Mutex<Option<AiAnswer>>,
    definition: Mutex<Option<(u32, dictionary::Found)>>,
    outcome: Mutex<Option<(u32, Outcome)>>,
}

impl<A> Default for Mail<A> {
    fn default() -> Self {
        Mail {
            generation: AtomicU64::new(0),
            scanning: AtomicBool::new(false),
            apps_at: AtomicU64::new(0),
            scanned: Mutex::new(None),
            files: Mutex::new(None),
            slow: Mutex::new(None),
            related: Mutex::new(None),
            answer: Mutex::new(None),
            definition: Mutex::new(None),
            outcome: Mutex::new(None),
        }
    }
}

impl<A> Mail<A> {
    /// Makes every search in flight stale.
    pub(super) fn next_generation(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
}

fn put<T>(slot: &Mutex<Option<T>>, value: T) {
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(value);
}

fn take<T>(slot: &Mutex<Option<T>>) -> Option<T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner).take()
}

pub(super) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(super) fn clipboard_text() -> Option<String> {
    apps::clipboard_text(QUERY_MAX * 2)
}

/// Creates a note and opens it in its own program.
pub fn open_new_note(dir: &Path, text: &str) -> bool {
    match launcher_notes::create(dir, text, now_secs()) {
        Some(path) => {
            apps::open(&path.to_string_lossy());
            true
        }
        None => false,
    }
}

/// Restores a note from the trash and opens it in its own program.
pub fn open_restored_note(dir: &Path, path: &Path) {
    if launcher_notes::restore(dir, path)
        && let Some(note) = launcher_notes::list(dir, false, "").into_iter().next()
    {
        apps::open(&note.path.to_string_lossy());
    }
}

struct ComApartment(bool);

impl ComApartment {
    fn enter() -> Self {
        // SAFETY: initialises COM on the calling thread; `Drop` balances a success.
        let entered = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        Self(entered)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful `CoInitializeEx` of `enter`, on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

fn warm_icon(path: &str) -> bool {
    if path.is_empty() || path.starts_with(store::PREFIX) {
        return true;
    }
    let held = {
        let guard = ICONS.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .as_ref()
            .map(|icons| (icons.contains_key(path), icons.len()))
            .unwrap_or((false, 0))
    };
    if held.0 {
        return true;
    }
    if held.1 >= ICONS_MAX {
        return false;
    }
    if let Some(icon) = fileicon::of(path) {
        ICONS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(HashMap::new)
            .insert(path.to_string(), icon);
    }
    true
}

pub(super) fn warm_icons_later(handle: &'static super::Handle, paths: Vec<String>) {
    let fresh: Vec<String> = {
        let mut guard = ICONS_ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        let asked = guard.get_or_insert_with(HashSet::new);
        if asked.len() >= ICONS_MAX {
            asked.clear();
        }
        paths
            .into_iter()
            .filter(|path| asked.insert(path.clone()))
            .collect()
    };
    if fresh.is_empty() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("launcher-icons".to_string())
        .spawn(move || {
            let _com = ComApartment::enter();
            for path in &fresh {
                fetch_icon(path);
            }
            handle.post(WM_ICONS);
        });
    if let Err(error) = spawned {
        crate::host::log_info(
            "launcher_icons_thread_failed",
            &[("error", &error.to_string())],
        );
    }
}

fn fetch_icon(path: &str) {
    if path.is_empty() || cached_icon(path).is_some() {
        return;
    }
    let Some(icon) = fileicon::of(path) else {
        return;
    };
    let mut guard = ICONS.lock().unwrap_or_else(PoisonError::into_inner);
    let icons = guard.get_or_insert_with(HashMap::new);
    if icons.len() >= ICONS_MAX {
        icons.clear();
        if let Some(asked) = ICONS_ASKED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            asked.clear();
        }
    }
    icons.insert(path.to_string(), icon);
}

pub(super) fn cached_icon(path: &str) -> Option<Arc<fileicon::Icon>> {
    ICONS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()?
        .get(path)
        .cloned()
}

/// Held icons, their bytes, and the bytes of the paths asked about.
pub(super) fn icon_sizes() -> (usize, usize, usize) {
    let (icons, bytes) = ICONS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map_or((0, 0), |held| {
            let bytes = held
                .values()
                .map(|icon| std::mem::size_of_val(icon.pixels.as_slice()))
                .sum::<usize>();
            (held.len(), bytes)
        });
    let asked = ICONS_ASKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map_or(0, |asked| asked.iter().map(String::len).sum::<usize>());
    (icons, bytes, asked)
}

fn engine_search(
    method: &str,
    text: &str,
    limit: usize,
    contents_of: &[String],
) -> Option<Vec<Found>> {
    let reply = crate::host::engine_call_within(
        method,
        serde_json::json!({
            "query": text,
            "limit": limit,
            "folders": contents_of,
            "contents": !contents_of.is_empty(),
        }),
        Duration::from_secs(3),
    )
    .ok()?;
    if reply.get("ready").and_then(serde_json::Value::as_bool) != Some(true) {
        return Some(Vec::new());
    }
    let rows = reply.get("rows").and_then(serde_json::Value::as_array)?;
    Some(
        rows.iter()
            .filter(|row| row.get("is_dir").and_then(serde_json::Value::as_bool) != Some(true))
            .filter_map(|row| {
                let path = row.get("path")?.as_str()?;
                let file = Path::new(path);
                Some(Found {
                    name: file.file_name()?.to_string_lossy().into_owned(),
                    path: path.to_string(),
                    folder: file.parent()?.to_string_lossy().into_owned(),
                })
            })
            .collect(),
    )
}

impl<H: ListHost> Panel<H> {
    pub(super) fn recompute(&mut self) {
        let text = self.text();
        self.items = match &self.prompt {
            Some(holder) => self.host.conflict_rows(holder),
            None => {
                let view = View {
                    apps: &self.apps,
                    running: &self.running,
                    pins: &self.pins,
                    usage: &self.usage,
                    rates: self.rates.as_ref(),
                    config: &self.config,
                    chats: &self.chats,
                    held: self
                        .slow
                        .as_ref()
                        .filter(|(of, _)| *of == text)
                        .map_or(&[][..], |(_, groups)| groups.as_slice()),
                    related: self
                        .related
                        .as_ref()
                        .filter(|(of, _)| *of == text)
                        .map_or(&[][..], |(_, rows)| rows.as_slice()),
                    files: if self.file_text == text {
                        self.file_rows.as_slice()
                    } else {
                        &[]
                    },
                };
                self.host.rows(&view, &text)
            }
        };
        self.selected = self.selected.min(self.items.len().saturating_sub(1));
        self.rows_done = Some(Instant::now());
    }

    fn refresh_rows(&mut self) {
        if self.output.is_none() && self.prompt.is_none() {
            self.recompute();
            self.draw();
        }
    }

    pub(super) fn spawn_scan(&mut self) {
        if self.mail.scanning.swap(true, Ordering::AcqRel) {
            return;
        }
        let mail = Arc::clone(&self.mail);
        let handle = self.handle;
        let base = self.dir();
        let spawned = std::thread::Builder::new()
            .name("launcher-scan".to_string())
            .spawn(move || {
                let _com = ComApartment::enter();
                let now = now_secs();
                let last = mail.apps_at.load(Ordering::Relaxed);
                let apps = (last == 0 || now.saturating_sub(last) > APPS_FRESH_SECS).then(|| {
                    apps::scan_apps(SCAN_DEPTH)
                        .into_iter()
                        .map(|(name, path)| App { name, path })
                        .collect::<Vec<_>>()
                });
                if apps.is_some() {
                    mail.apps_at.store(now.max(1), Ordering::Relaxed);
                }
                let running = apps::running();
                let mut paths: Vec<String> = running.iter().map(|app| app.path.clone()).collect();
                if let Some(apps) = &apps {
                    paths.extend(apps.iter().map(|app| app.path.clone()));
                }
                {
                    let mut slot = mail.scanned.lock().unwrap_or_else(PoisonError::into_inner);
                    let kept = slot.take().and_then(|old| old.apps);
                    *slot = Some(Scanned {
                        apps: apps.or(kept),
                        running,
                    });
                }
                handle.post(WM_APPS);
                if let Some(base) = base {
                    launcher_notes::purge(&base, now);
                }
                for (done, path) in paths.iter().enumerate() {
                    if !warm_icon(path) {
                        break;
                    }
                    if done % 25 == 24 {
                        handle.post(WM_ICONS);
                    }
                }
                handle.post(WM_ICONS);
                mail.scanning.store(false, Ordering::Release);
            });
        if spawned.is_err() {
            self.mail.scanning.store(false, Ordering::Release);
        }
    }

    pub(super) fn take_scanned(&mut self) {
        let Some(scanned) = take(&self.mail.scanned) else {
            return;
        };
        if let Some(apps) = scanned.apps {
            self.apps = apps;
        }
        self.running = scanned.running;
        if self.shown {
            self.refresh_rows();
        }
    }

    pub(super) fn run_searches(&mut self) {
        self.run_slow_rows();
        self.run_related();
        self.run_file_search();
    }

    fn run_slow_rows(&mut self) {
        let text = self.text();
        if text.is_empty() {
            self.slow = None;
            return;
        }
        let job = self.host.background_rows(&self.config, &text);
        let generation = self.mail.generation();
        let mail = Arc::clone(&self.mail);
        let handle = self.handle;
        let spawned = std::thread::Builder::new()
            .name("launcher-rows".to_string())
            .spawn(move || {
                let rows = job();
                if mail.generation() != generation {
                    return;
                }
                put(&mail.slow, (generation, text, rows));
                handle.post(WM_SLOW_ROWS);
            });
        if spawned.is_err() {
            self.host.log("launcher", &[("rows", "no_thread")]);
        }
    }

    fn run_related(&mut self) {
        let text = self.text();
        let Some(job) = self.host.related_rows(&self.config, &text, &self.items) else {
            self.related = None;
            return;
        };
        let generation = self.mail.generation();
        let mail = Arc::clone(&self.mail);
        let handle = self.handle;
        let spawned = std::thread::Builder::new()
            .name("launcher-related".to_string())
            .spawn(move || {
                std::thread::sleep(rightkit_launcher::meaning::PAUSE);
                if mail.generation() != generation {
                    return;
                }
                let rows = job();
                if mail.generation() != generation {
                    return;
                }
                put(&mail.related, (generation, text, rows));
                handle.post(WM_RELATED_ROWS);
            });
        if spawned.is_err() {
            self.host.log("launcher", &[("related", "no_thread")]);
        }
    }

    pub(super) fn take_related_rows(&mut self) {
        let Some((generation, text, rows)) = take(&self.mail.related) else {
            return;
        };
        if generation != self.mail.generation() || !self.shown || self.text() != text {
            return;
        }
        self.related = Some((text, rows));
        self.refresh_rows();
    }

    pub(super) fn take_slow_rows(&mut self) {
        let Some((generation, text, rows)) = take(&self.mail.slow) else {
            return;
        };
        if generation != self.mail.generation() || !self.shown || self.text() != text {
            return;
        }
        self.slow = Some((text, rows));
        self.refresh_rows();
    }

    fn file_walk(&self) -> Option<Vec<String>> {
        (!self.config.file_folders.is_empty() || self.host.switches().all_files)
            .then(|| self.config.file_folders.clone())
    }

    pub(super) fn start_files(&mut self) {
        self.file_rows.clear();
        self.file_text.clear();
        self.spec.files.configure(self.file_walk());
    }

    pub(super) fn revise_files(&mut self) {
        if self.shown && self.output.is_none() {
            self.run_file_search();
        }
    }

    fn run_file_search(&mut self) {
        let text = self.text();
        if text.chars().count() < 2 {
            self.file_rows.clear();
            self.file_text.clear();
            return;
        }
        let index = if self.file_walk().is_some() {
            self.spec.files.cached().1
        } else {
            None
        };
        let switches = self.host.switches();
        if index.is_none() && !switches.file_results {
            self.file_rows.clear();
            self.file_text.clear();
            return;
        }
        if index.is_none() && switches.all_files {
            return;
        }
        let folders = self.config.file_folders.clone();
        let generation = self.mail.generation();
        let mail = Arc::clone(&self.mail);
        let handle = self.handle;
        let method = self.spec.search_method;
        let spawned = std::thread::Builder::new()
            .name("launcher-find".to_string())
            .spawn(move || {
                let stale = || mail.generation() != generation;
                let (mut found, capped) = match index {
                    Some(index) => {
                        let wanted = text.to_lowercase();
                        let holds = |_: &str, name: &str| {
                            name.to_lowercase()
                                .contains(&wanted)
                                .then(|| -(name.chars().count() as i32))
                        };
                        let Some(found) = index.search(&text, FILES_MAX, holds, stale) else {
                            return;
                        };
                        (found, index.capped())
                    }
                    None => {
                        let Some(found) = engine_search(method, &text, FILES_MAX, &[]) else {
                            return;
                        };
                        (found, false)
                    }
                };
                if !folders.is_empty()
                    && found.len() < FILES_MAX
                    && !stale()
                    && let Some(matched) = engine_search(method, &text, FILES_MAX, &folders)
                {
                    for hit in matched {
                        if found.len() < FILES_MAX
                            && !found.iter().any(|held| held.path == hit.path)
                        {
                            found.push(hit);
                        }
                    }
                }
                for hit in &found {
                    warm_icon(&hit.path);
                }
                if stale() {
                    return;
                }
                put(&mail.files, (generation, text, found, capped));
                handle.post(WM_FILE_ROWS);
            });
        if spawned.is_err() {
            self.host.log("launcher", &[("files", "no_thread")]);
        }
    }

    pub(super) fn take_file_rows(&mut self) {
        let Some((generation, text, found, capped)) = take(&self.mail.files) else {
            return;
        };
        if generation != self.mail.generation() || !self.shown || self.text() != text {
            return;
        }
        self.file_rows = self.host.file_rows(found, capped);
        self.file_text = text;
        self.refresh_rows();
    }

    pub(super) fn take_rates(&mut self) {
        if !self.host.switches().currency {
            return;
        }
        let Some(dir) = self.dir() else {
            return;
        };
        self.rates = rates::load(&dir);
        if self.shown && self.output.is_none() {
            self.recompute();
            self.draw();
        }
    }

    fn next_output(&mut self, title: String, lines: Vec<String>, ask: Option<AskView>) -> u32 {
        self.runs = self.runs.wrapping_add(1);
        let run = self.runs;
        self.output = Some(Output {
            title,
            lines,
            top: 0,
            run,
            ask,
        });
        run
    }

    fn start_ai(
        &mut self,
        title: String,
        question: String,
        job: Box<dyn FnOnce() -> Result<chat::Reply, String> + Send>,
    ) {
        let words = self.host.words();
        let view = AskView::new(AskState::Pending, words.ask_pending);
        let run = self.next_output(title, Vec::new(), Some(view));
        let mail = Arc::clone(&self.mail);
        let handle = self.handle;
        let spawned = std::thread::Builder::new()
            .name("launcher-ai".to_string())
            .spawn(move || {
                let answer = job();
                put(&mail.answer, (run, question, answer));
                handle.post(WM_AI_ANSWER);
            });
        if spawned.is_err()
            && let Some(output) = self.output.as_mut()
        {
            output.ask = Some(AskView::error(words.ask_not_started, words.ask_retry));
        }
        self.draw();
    }

    pub(super) fn take_ai_answer(&mut self) {
        let Some((run, question, answer)) = take(&self.mail.answer) else {
            return;
        };
        let view = match answer {
            Ok(reply) => {
                chat::record(&mut self.chats, &question, &reply.answer);
                if let Some(dir) = self.dir() {
                    chat::save(&dir, &self.chats);
                }
                let mut view = AskView::new(AskState::Answer, &reply.answer);
                view.provider = reply.provider;
                view
            }
            Err(reason) => AskView::error(&reason, self.host.words().ask_retry),
        };
        let Some(output) = self.output.as_mut().filter(|output| output.run == run) else {
            return;
        };
        output.lines = Vec::new();
        output.ask = Some(view);
        output.top = 0;
        if self.shown {
            self.draw();
        }
    }

    fn open_chat(&mut self, id: &str) {
        let Some(entry) = self.chats.iter().find(|entry| entry.id == id).cloned() else {
            return;
        };
        let view = AskView::new(AskState::Answer, &entry.answer);
        let title = entry.question.chars().take(CHAT_TITLE).collect();
        self.next_output(title, Vec::new(), Some(view));
        self.draw();
    }

    fn start_define(&mut self, title: String, word: String) {
        let words = self.host.words();
        let run = self.next_output(title, vec![words.looking_up.to_string()], None);
        let mail = Arc::clone(&self.mail);
        let handle = self.handle;
        let spawned = std::thread::Builder::new()
            .name("launcher-define".to_string())
            .spawn(move || {
                let found = dictionary::lookup(&word);
                put(&mail.definition, (run, found));
                handle.post(WM_DEFINE);
            });
        if spawned.is_err()
            && let Some(output) = self.output.as_mut()
        {
            output.lines = vec![words.lookup_not_started.to_string()];
        }
        self.draw();
    }

    pub(super) fn take_definition(&mut self) {
        let Some((run, found)) = take(&self.mail.definition) else {
            return;
        };
        let words = self.host.words();
        let Some(output) = self.output.as_mut().filter(|output| output.run == run) else {
            return;
        };
        output.lines = match found {
            dictionary::Found::Entry(lines) => lines,
            dictionary::Found::NoEntry => vec![words.no_entry.to_string()],
            dictionary::Found::Unavailable => vec![words.dictionary_unreachable.to_string()],
        };
        output.top = 0;
        if self.shown {
            self.draw();
        }
    }

    fn start_command(&mut self, title: String, line: String) {
        let running = self.host.words().running.to_string();
        let run = self.next_output(title, vec![running], None);
        let mail = Arc::clone(&self.mail);
        let handle = self.handle;
        commands::spawn(line, move |outcome| {
            put(&mail.outcome, (run, outcome));
            handle.post(WM_OUTPUT);
        });
        self.draw();
    }

    pub(super) fn take_outcome(&mut self) {
        let Some((run, outcome)) = take(&self.mail.outcome) else {
            return;
        };
        let words = self.host.words();
        let Some(output) = self.output.as_mut().filter(|output| output.run == run) else {
            return;
        };
        let text = match outcome {
            Outcome::Output(text) | Outcome::Failed(text) => text,
            Outcome::TimedOut => words.timed_out.to_string(),
        };
        output.lines = text.lines().map(str::to_string).collect();
        output.top = 0;
        if self.shown {
            self.draw();
        }
    }
}

/// Carries out what the application chose. `usage` is counted when the choice closes the panel.
pub(super) fn apply<H: ListHost>(usage: Option<String>, activation: Activation<H::Action>) {
    match activation {
        Activation::Nothing => {}
        Activation::Redraw => {
            with_panel::<H, _>(|panel| panel.draw());
        }
        Activation::Rows(rows) => {
            with_panel::<H, _>(|panel| {
                panel.items = rows;
                panel.selected = 0;
                panel.draw();
            });
        }
        Activation::Close {
            give_back,
            paste,
            then,
        } => {
            with_panel::<H, _>(|panel| {
                if let Some(key) = &usage {
                    panel.usage.record(key, picks::now_seconds(), USAGE_KEPT);
                    panel.write_kept("usage.json", &panel.usage.to_json());
                }
                panel.hide(give_back);
            });
            let done = then.is_some_and(|then| then());
            if paste && done {
                with_panel::<H, _>(|panel| {
                    // SAFETY: a timer on the panel's own window.
                    let _ =
                        unsafe { SetTimer(Some(panel.window.hwnd()), PASTE_TIMER, PASTE_MS, None) };
                });
            }
        }
        Activation::Command { title, line } => {
            with_panel::<H, _>(|panel| panel.start_command(title, line));
        }
        Activation::Ask {
            title,
            question,
            job,
        } => {
            with_panel::<H, _>(|panel| panel.start_ai(title, question, job));
        }
        Activation::Chat { id } => {
            with_panel::<H, _>(|panel| panel.open_chat(&id));
        }
        Activation::Define { title, word } => {
            with_panel::<H, _>(|panel| panel.start_define(title, word));
        }
        Activation::Edit { path } => {
            let opened = with_panel::<H, _>(|panel| {
                panel.host.switches().note_editor && panel.open_editor(Path::new(&path))
            })
            .unwrap_or(true);
            if !opened {
                with_panel::<H, _>(|panel| panel.hide(false));
                apps::open(&path);
            }
        }
        Activation::NewNote { text } => {
            with_panel::<H, _>(|panel| panel.new_note(&text));
        }
        Activation::RestoreNote { path } => {
            with_panel::<H, _>(|panel| panel.restore_note(&path));
        }
        Activation::ConflictAnswer { take } => {
            with_panel::<H, _>(|panel| {
                panel.hide(false);
                panel.host.save_conflict_answer(take);
                panel.settle_alt_conflict();
            });
        }
    }
}
