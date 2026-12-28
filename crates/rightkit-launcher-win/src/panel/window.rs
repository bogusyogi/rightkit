//! The panel's thread, window, hot key and visibility.

use super::output::{Note, Output};
use super::work::Mail;
use super::{App, Hotkey, HotkeyStatus, ListHost, Row, Spec};
use crate::apps::Running;
use crate::{app_keys, chat, type_ahead};
use rightkit_hotkeys::windows::GlobalHotkeys;
use rightkit_launcher::{
    config::{self, Config},
    json, rates,
    usage::Usage,
};
use rightkit_win_ui::canvas::Canvas;
use rightkit_win_ui::raii::{ClassGuard, OwnedWindow, hwnd_from_key, hwnd_key};
use rightkit_win_ui::surface::{self, TextPainter};
use std::any::Any;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR};

pub(super) const WM_SYNC: u32 = WM_APP + 1;
pub(super) const WM_TOGGLE: u32 = WM_APP + 2;
pub(super) const WM_OUTPUT: u32 = WM_APP + 3;
pub(super) const WM_RATES: u32 = WM_APP + 4;
pub(super) const WM_KEYWORD: u32 = WM_APP + 5;
pub(super) const WM_PROMPT: u32 = WM_APP + 6;
pub(super) const WM_APPS: u32 = WM_APP + 7;
pub(super) const WM_FILE_ROWS: u32 = WM_APP + 8;
pub(super) const WM_ICONS: u32 = WM_APP + 9;
pub(super) const WM_SLOW_ROWS: u32 = WM_APP + 10;
pub(super) const WM_AI_ANSWER: u32 = WM_APP + 11;
pub(super) const WM_DEFINE: u32 = WM_APP + 12;
pub(super) const WM_FILES_REVISED: u32 = WM_APP + 13;
pub(super) const WM_OPEN: u32 = WM_APP + 14;
pub(super) const WM_RELATED_ROWS: u32 = WM_APP + 15;

pub(super) const REFRESH_TIMER: usize = 1;
pub(super) const PASTE_TIMER: usize = 2;
pub(super) const QUERY_TIMER: usize = 4;
pub(super) const PASTE_MS: u32 = 120;
const FILE_MAX: usize = 256 * 1024;
const VK_TAB: u32 = 0x09;

/// The application's way to a running panel, from any thread.
pub struct Handle {
    thread: AtomicU32,
    hook_takes: AtomicBool,
    hotkey_at: AtomicU64,
    panel_up: AtomicBool,
    status: AtomicU8,
    keyword: Mutex<Option<&'static str>>,
    epoch: OnceLock<Instant>,
}

impl Default for Handle {
    fn default() -> Self {
        Self::new()
    }
}

impl Handle {
    pub const fn new() -> Self {
        Handle {
            thread: AtomicU32::new(0),
            hook_takes: AtomicBool::new(false),
            hotkey_at: AtomicU64::new(0),
            panel_up: AtomicBool::new(false),
            status: AtomicU8::new(0),
            keyword: Mutex::new(None),
            epoch: OnceLock::new(),
        }
    }

    pub(super) fn post(&self, message: u32) {
        let id = self.thread.load(Ordering::Relaxed);
        if id != 0 {
            // SAFETY: PostThreadMessageW takes plain values and no pointers; an id that names no
            // live thread only makes it fail.
            quiet(unsafe { PostThreadMessageW(id, message, WPARAM(0), LPARAM(0)) });
        }
    }

    /// Re-reads the hot key and the user's answer about it.
    pub fn sync(&self) {
        self.post(WM_SYNC);
    }

    pub fn toggle(&self) {
        self.post(WM_TOGGLE);
    }

    /// Shows the panel if it is hidden.
    pub fn open(&self) {
        self.post(WM_OPEN);
    }

    /// Shows the panel with `keyword` typed.
    pub fn open_with(&self, keyword: &'static str) {
        *self.keyword.lock().unwrap_or_else(PoisonError::into_inner) = Some(keyword);
        self.post(WM_KEYWORD);
    }

    pub fn rates_ready(&self) {
        self.post(WM_RATES);
    }

    pub fn files_revised(&self) {
        self.post(WM_FILES_REVISED);
    }

    /// Takes a Space pressed with Alt while the key hook holds the chord; true when taken.
    pub fn alt_space(&self, vk: u32, shift: bool, repeat: bool) -> bool {
        const VK_SPACE: u32 = 0x20;
        if vk != VK_SPACE || shift || !self.hook_takes.load(Ordering::Relaxed) {
            return false;
        }
        if !repeat {
            self.note_hotkey();
            self.post(WM_TOGGLE);
        }
        true
    }

    pub fn status(&self) -> Option<HotkeyStatus> {
        match self.status.load(Ordering::Relaxed) {
            1 => Some(HotkeyStatus::AltTaken),
            2 => Some(HotkeyStatus::AltUndecided),
            3 => Some(HotkeyStatus::AltKept),
            4 => Some(HotkeyStatus::CtrlRefused),
            _ => None,
        }
    }

    fn set_status(&self, next: Option<HotkeyStatus>) -> bool {
        let code = match next {
            None => 0,
            Some(HotkeyStatus::AltTaken) => 1,
            Some(HotkeyStatus::AltUndecided) => 2,
            Some(HotkeyStatus::AltKept) => 3,
            Some(HotkeyStatus::CtrlRefused) => 4,
        };
        self.status.swap(code, Ordering::Relaxed) != code
    }

    fn mono_ms(&self) -> u64 {
        self.epoch.get_or_init(Instant::now).elapsed().as_millis() as u64
    }

    fn note_hotkey(&self) {
        if !self.panel_up.load(Ordering::Relaxed) {
            type_ahead::begin();
        }
        self.hotkey_at.store(self.mono_ms() + 1, Ordering::Relaxed);
    }
}

pub(super) fn quiet<T>(result: windows::core::Result<T>) {
    drop(result);
}

fn answer_code(answer: Option<bool>) -> u8 {
    match answer {
        None => 1,
        Some(true) => 2,
        Some(false) => 3,
    }
}

pub(super) enum Do {
    Nothing,
    Redraw,
    Hide,
    Run(usize),
}

pub(super) struct Panel<H: ListHost> {
    pub(super) host: H,
    pub(super) spec: Spec,
    pub(super) handle: &'static Handle,
    pub(super) mail: Arc<Mail<H::Action>>,
    pub(super) window: OwnedWindow,
    pub(super) painter: TextPainter,
    keys: Option<GlobalHotkeys>,
    hot: Option<rightkit_hotkeys::Chord>,
    applied: Option<Hotkey>,
    settled: u8,
    prompted: bool,
    pub(super) shown: bool,
    pub(super) scale: f32,
    pub(super) origin: (i32, i32),
    pub(super) previous: isize,
    pub(super) query: Vec<char>,
    pub(super) caret: usize,
    pub(super) high: Option<u16>,
    pub(super) items: Vec<Row<H::Action>>,
    pub(super) selected: usize,
    pub(super) tops: Vec<f32>,
    pub(super) scroll: f32,
    pub(super) apps: Vec<App>,
    pub(super) running: Vec<Running>,
    pub(super) pins: Vec<String>,
    pub(super) config: Config,
    pub(super) output: Option<Output>,
    pub(super) editor: Option<Note>,
    pub(super) runs: u32,
    pub(super) file_rows: Vec<Row<H::Action>>,
    pub(super) file_text: String,
    pub(super) prompt: Option<String>,
    pub(super) rows_done: Option<Instant>,
    pub(super) edits: u64,
    pub(super) before_tab: usize,
    pub(super) rates: Option<rates::Rates>,
    pub(super) usage: Usage,
    pub(super) slow: Option<(String, super::Groups<H::Action>)>,
    pub(super) related: Option<(String, Vec<super::Row<H::Action>>)>,
    pub(super) chats: Vec<chat::Entry>,
    opened_at: Option<Instant>,
    memory_logged: bool,
}

thread_local! {
    static PANEL: RefCell<Option<Box<dyn Any>>> = const { RefCell::new(None) };
}

pub(super) fn with_panel<H: ListHost, R>(f: impl FnOnce(&mut Panel<H>) -> R) -> Option<R> {
    PANEL.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut()?.downcast_mut::<Panel<H>>().map(f)
    })
}

impl<H: ListHost> Panel<H> {
    pub(super) fn text(&self) -> String {
        self.query.iter().collect::<String>().trim().to_string()
    }

    pub(super) fn dir(&self) -> Option<std::path::PathBuf> {
        self.host.data_dir()
    }

    pub(super) fn write_kept(&self, name: &str, body: &str) {
        let Some(dir) = self.dir() else {
            return;
        };
        if std::fs::create_dir_all(&dir).is_ok()
            && let Err(error) = rightkit_fs::atomic_write(&dir.join(name), body.as_bytes())
        {
            self.host.log(
                "launcher_keep_failed",
                &[("name", name), ("error", &error.to_string())],
            );
        }
    }

    fn read_kept(&self, name: &str) -> Option<json::Value> {
        let bytes = std::fs::read(self.dir()?.join(name)).ok()?;
        json::parse(&bytes, FILE_MAX)
    }

    fn load_pins(&self) -> Vec<String> {
        match self.read_kept("pins.json") {
            Some(json::Value::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        }
    }

    pub(super) fn save_pins(&self) {
        let items: Vec<String> = self.pins.iter().map(|pin| config::quoted(pin)).collect();
        self.write_kept("pins.json", &format!("[{}]", items.join(",")));
        self.host.pins_changed(&self.pins);
    }

    pub(super) fn open_keyword(&mut self, keyword: &str) {
        if !self.shown {
            self.show();
        }
        self.query = keyword.chars().collect();
        self.caret = self.query.len();
        self.selected = 0;
        self.scroll = 0.0;
        self.recompute();
        self.draw();
    }

    fn refresh_sources(&mut self) {
        self.config = config::parse(&crate::host::launcher_config_json());
        let switches = self.host.switches();
        self.chats = if switches.keep_chats {
            self.dir().map(|dir| chat::load(&dir)).unwrap_or_default()
        } else {
            Vec::new()
        };
        self.pins = if self.config.pinned.is_empty() {
            self.load_pins()
        } else {
            self.config.pinned.clone()
        };
        self.rates = None;
        if switches.currency
            && let Some(dir) = self.dir()
        {
            self.rates = rates::load(&dir);
            rates::refresh_in_background(&dir);
        }
    }

    fn show(&mut self) {
        let began = Instant::now();
        let pressed = self.handle.hotkey_at.swap(0, Ordering::Relaxed);
        let mut point = POINT::default();
        // SAFETY: `point` is a live, writable POINT.
        if let Err(error) = unsafe { GetCursorPos(&mut point) } {
            self.host.win32_error("GetCursorPos", &error, "");
        }
        let Some(monitor) = rightkit_overlay::windows::monitor_at(point.x, point.y) else {
            type_ahead::release();
            return;
        };
        let theme = self.spec.theme;
        self.scale = monitor.scale() as f32;
        let work = (
            monitor.work.left as i32,
            monitor.work.top as i32,
            monitor.work.right as i32,
            monitor.work.bottom as i32,
        );
        let width = (theme.width * self.scale).round() as i32;
        let height = (theme.height * self.scale).round() as i32;
        self.origin = (
            work.0 + (work.2 - work.0 - width) / 2,
            work.1 + ((work.3 - work.1 - height) as f32 * theme.drop) as i32,
        );
        // SAFETY: a plain query of the foreground window.
        self.previous = hwnd_key(unsafe { GetForegroundWindow() });
        self.query.clear();
        self.caret = 0;
        self.high = None;
        self.selected = 0;
        self.scroll = 0.0;
        if self.opened_at.is_none() {
            self.log_memory("never_opened");
        }
        self.opened_at = Some(began);
        let hwnd = self.window.hwnd();
        let blank = Canvas::new(width.max(1) as usize, height.max(1) as usize);
        if let Err(error) = surface::present(hwnd, &blank, Some(self.origin)) {
            self.host
                .win32_error("UpdateLayeredWindow", &error, "launcher");
        }
        // SAFETY: plain query; a stale or null window handle only yields 0.
        let front = unsafe { GetWindowThreadProcessId(hwnd_from_key(self.previous), None) };
        // SAFETY: a plain query of the calling thread's id.
        let own = unsafe { GetCurrentThreadId() };
        let joined =
            // SAFETY: thread ids are plain values; a refused attach answers false and is not
            // undone below.
            front != 0 && front != own && unsafe { AttachThreadInput(own, front, true) }.as_bool();
        // SAFETY: calls on this thread's own window with a handle that stays live.
        unsafe {
            let _was_visible = ShowWindow(hwnd, SW_SHOW);
            let _brought_forward = SetForegroundWindow(hwnd);
            if let Err(error) = SetFocus(Some(hwnd)) {
                self.host.win32_error("SetFocus", &error, "");
            }
        }
        if joined {
            // SAFETY: undoes the attachment made just above.
            let _input_attached = unsafe { AttachThreadInput(own, front, false) };
        }
        self.refresh_sources();
        self.spawn_scan();
        if self.prompt.is_none() {
            self.start_files();
        }
        let early = type_ahead::take();
        if !early.is_empty() {
            self.insert(&early);
        }
        self.recompute();
        self.shown = true;
        self.handle.panel_up.store(true, Ordering::Relaxed);
        let rows_ms = began.elapsed().as_secs_f32() * 1000.0;
        self.draw();
        let drawn_ms = began.elapsed().as_secs_f32() * 1000.0;
        let (source, visible_ms) = if pressed > 0 {
            (
                "hotkey",
                (self.handle.mono_ms() + 1).saturating_sub(pressed) as f32,
            )
        } else {
            ("other", began.elapsed().as_secs_f32() * 1000.0)
        };
        self.host.log(
            "launcher_open",
            &[
                ("source", source),
                ("visible_ms", &format!("{visible_ms:.1}")),
                ("rows_ms", &format!("{rows_ms:.1}")),
                ("drawn_ms", &format!("{drawn_ms:.1}")),
                ("prompt", if self.prompt.is_some() { "yes" } else { "no" }),
            ],
        );
    }

    pub(super) fn hide(&mut self, give_back: bool) {
        if !self.shown {
            return;
        }
        self.shown = false;
        rightkit_a11y_win::clear(self.spec.a11y_area);
        self.handle.panel_up.store(false, Ordering::Relaxed);
        if !std::mem::replace(&mut self.memory_logged, true) {
            self.log_memory("first_hide");
        }
        let hwnd = self.window.hwnd();
        // SAFETY: calls on this thread's own window; a timer that is not set only makes KillTimer
        // fail.
        unsafe {
            quiet(KillTimer(Some(hwnd), REFRESH_TIMER));
            let _was_visible = ShowWindow(hwnd, SW_HIDE);
        }
        let previous = hwnd_from_key(self.previous);
        // SAFETY: IsWindow takes any handle value and answers whether it names a live window.
        if give_back && self.previous != 0 && unsafe { IsWindow(Some(previous)) }.as_bool() {
            // SAFETY: SetForegroundWindow takes a handle value only; IsWindow just confirmed it.
            let _brought_forward = unsafe { SetForegroundWindow(previous) };
        }
        self.finish_editor();
        self.items.clear();
        self.tops.clear();
        self.output = None;
        self.slow = None;
        self.related = None;
        self.file_rows.clear();
        self.file_text.clear();
        self.prompt = None;
        self.mail.next_generation();
        // SAFETY: calls on this thread's own window; a timer that is not set only makes KillTimer
        // fail.
        quiet(unsafe { KillTimer(Some(hwnd), QUERY_TIMER) });
    }

    fn set_status(&self, next: Option<HotkeyStatus>) {
        if self.handle.set_status(next) {
            self.host.status_changed();
        }
    }

    fn sync_hotkey(&mut self) {
        let want = self.host.hotkey();
        if want == self.applied {
            return;
        }
        if let (Some(keys), Some(old)) = (&self.keys, self.hot.take())
            && let Err(error) = keys.unregister(&old)
        {
            self.host.log(
                "launcher_hotkey_unregister_failed",
                &[("error", &format!("{error:?}"))],
            );
        }
        self.handle.hook_takes.store(false, Ordering::Relaxed);
        self.host.needs_hook(false);
        self.applied = want;
        let Some(chord) = want else {
            self.hide(true);
            self.set_status(None);
            self.host.log_state("launcher_hotkey", &[("chord", "off")]);
            return;
        };
        self.spawn_scan();
        let text = chord.chord();
        let name = chord_name(chord);
        if self.keys.is_none() {
            let handle = self.handle;
            self.keys = GlobalHotkeys::new(move |_| {
                handle.note_hotkey();
                handle.post(WM_TOGGLE);
            })
            .ok();
        }
        let asked = rightkit_hotkeys::parse_chord(text).ok();
        let outcome = match (&self.keys, &asked) {
            (Some(keys), Some(asked)) => keys.register(asked).map_err(|error| error.message()),
            _ => Err("no hot key loop".to_string()),
        };
        let taken = outcome.is_ok();
        self.hot = asked.filter(|_| taken);
        if taken {
            self.set_status(None);
            self.host.log_state(
                "launcher_hotkey",
                &[("chord", name), ("result", "registered")],
            );
            return;
        }
        if let Err(why) = &outcome {
            self.host
                .log_state("launcher_hotkey_refused", &[("chord", text), ("why", why)]);
        }
        match chord {
            Hotkey::AltSpace => self.settle_alt_conflict(),
            Hotkey::CtrlSpace => {
                self.set_status(Some(HotkeyStatus::CtrlRefused));
                self.host.log_state(
                    "launcher_hotkey",
                    &[("chord", name), ("result", "held_by_another_app")],
                );
            }
        }
    }

    pub(super) fn settle_alt_conflict(&mut self) {
        let answer = self.host.conflict_answer();
        self.settled = answer_code(answer);
        let (take, status, result) = match answer {
            Some(true) => (
                true,
                HotkeyStatus::AltTaken,
                "held_by_another_app_taken_by_key_hook",
            ),
            Some(false) => (false, HotkeyStatus::AltKept, "held_by_another_app_kept"),
            None => (
                false,
                HotkeyStatus::AltUndecided,
                "held_by_another_app_undecided",
            ),
        };
        self.handle.hook_takes.store(take, Ordering::Relaxed);
        self.host.needs_hook(take);
        self.set_status(Some(status));
        self.host.log_state(
            "launcher_hotkey",
            &[("chord", chord_name(Hotkey::AltSpace)), ("result", result)],
        );
        if answer.is_none() && !std::mem::replace(&mut self.prompted, true) {
            self.handle.post(WM_PROMPT);
        }
    }

    fn refused_alt(&self) -> bool {
        self.applied == Some(Hotkey::AltSpace) && self.hot.is_none()
    }

    fn resettle_if_answer_changed(&mut self) {
        if !self.refused_alt() || self.settled == answer_code(self.host.conflict_answer()) {
            return;
        }
        if self.host.conflict_answer().is_none() {
            self.prompted = false;
        }
        self.settle_alt_conflict();
    }

    fn show_prompt(&mut self) {
        if !self.refused_alt() || self.host.conflict_answer().is_some() {
            return;
        }
        let holder = self.host.conflict_holder();
        type_ahead::release();
        self.prompt = Some(holder);
        if self.shown {
            self.recompute();
            self.draw();
        } else {
            self.show();
        }
    }

    fn toggle_panel(&mut self) {
        if self.shown {
            self.handle.hotkey_at.store(0, Ordering::Relaxed);
            self.hide(true);
        } else {
            self.show();
        }
    }

    fn report_query(&mut self, began: Instant, edits_before: u64) {
        if self.edits == edits_before {
            return;
        }
        let drawn_ms = began.elapsed().as_secs_f32() * 1000.0;
        let rows_ms = self.rows_done.map_or(drawn_ms, |done| {
            done.duration_since(began).as_secs_f32() * 1000.0
        });
        let chars = self.query.len().to_string();
        let rows = self.items.len().to_string();
        let apps = self
            .items
            .iter()
            .filter(|item| item.section == self.spec.apps_section)
            .count()
            .to_string();
        let mut order: Vec<&str> = Vec::new();
        for item in &self.items {
            if order.last() != Some(&item.section) {
                order.push(item.section);
            }
        }
        let sections = order.join(",");
        let first_action = self
            .items
            .iter()
            .find(|item| item.section == self.spec.action_section)
            .map(|item| item.title.split(':').next().unwrap_or_default().to_string())
            .unwrap_or_default();
        self.host.log(
            "launcher_query",
            &[
                ("chars", &chars),
                ("rows", &rows),
                ("apps", &apps),
                ("sections", &sections),
                ("first_action", &first_action),
                ("rows_ms", &format!("{rows_ms:.1}")),
                ("drawn_ms", &format!("{drawn_ms:.1}")),
            ],
        );
    }

    fn log_memory(&self, when: &str) {
        let Ok(usage) = rightkit_child_process::process_usage() else {
            return;
        };
        let mb = |bytes: u64| format!("{:.1}", bytes as f64 / 1_048_576.0);
        let (icons, icon_bytes, icons_asked_bytes) = super::work::icon_sizes();
        let item_bytes = |item: &Row<H::Action>| {
            std::mem::size_of::<Row<H::Action>>()
                + item.title.len()
                + item.subtitle.as_ref().map_or(0, String::len)
                + item.icon.as_ref().map_or(0, String::len)
                + item.pin.as_ref().map_or(0, String::len)
                + item.usage.as_ref().map_or(0, String::len)
        };
        let group_bytes = |text: &str, groups: &super::Groups<H::Action>| {
            text.len()
                + groups
                    .iter()
                    .flat_map(|(_, rows)| rows)
                    .map(item_bytes)
                    .sum::<usize>()
        };
        let items_bytes = self.items.iter().map(item_bytes).sum::<usize>();
        let file_rows_bytes = self.file_rows.iter().map(item_bytes).sum::<usize>();
        let slow_panel_bytes = self
            .slow
            .as_ref()
            .map_or(0, |(text, groups)| group_bytes(text, groups));
        let slow_rows_bytes = self
            .mail
            .slow
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map_or(0, |(_, text, groups)| group_bytes(text, groups));
        let chats_bytes = self
            .chats
            .iter()
            .map(|chat| chat.id.len() + chat.question.len() + chat.answer.len())
            .sum::<usize>();
        let config = &self.config;
        let config_bytes = config.pinned.iter().map(String::len).sum::<usize>()
            + config
                .quicklinks
                .iter()
                .map(|link| link.name.len() + link.keyword.len() + link.template.len())
                .sum::<usize>()
            + config
                .snippets
                .iter()
                .map(|snippet| snippet.name.len() + snippet.keyword.len() + snippet.body.len())
                .sum::<usize>()
            + config.file_folders.iter().map(String::len).sum::<usize>()
            + config
                .commands
                .iter()
                .map(|command| command.name.len() + command.keyword.len() + command.line.len())
                .sum::<usize>()
            + config
                .app_hotkeys
                .iter()
                .map(|hotkey| hotkey.path.len() + hotkey.hotkey.len())
                .sum::<usize>();
        let apps_bytes = self
            .apps
            .iter()
            .map(|app| app.name.len() + app.path.len())
            .sum::<usize>();
        let running_bytes = self
            .running
            .iter()
            .map(|running| running.name.len() + running.path.len())
            .sum::<usize>();
        let file_cache_bytes = self
            .mail
            .files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map_or(0, |rows| {
                rows.2
                    .iter()
                    .map(|found| found.name.len() + found.path.len() + found.folder.len())
                    .sum::<usize>()
            });
        let scanned_apps_bytes = self
            .mail
            .scanned
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|scanned| scanned.apps.as_ref())
            .map_or(0, |apps| {
                apps.iter()
                    .map(|app| app.name.len() + app.path.len())
                    .sum::<usize>()
            });
        self.host.log(
            "launcher_memory",
            &[
                ("resident_mb", &mb(usage.resident_bytes)),
                ("footprint_mb", &mb(usage.footprint_bytes)),
                ("items", &self.items.len().to_string()),
                ("apps", &self.apps.len().to_string()),
                ("file_rows", &self.file_rows.len().to_string()),
                ("chats", &self.chats.len().to_string()),
                ("pins", &self.pins.len().to_string()),
                ("icons", &icons.to_string()),
                ("icon_bytes", &icon_bytes.to_string()),
                ("items_bytes", &items_bytes.to_string()),
                ("file_rows_bytes", &file_rows_bytes.to_string()),
                ("apps_bytes", &apps_bytes.to_string()),
                ("running_bytes", &running_bytes.to_string()),
                ("scanned_apps_bytes", &scanned_apps_bytes.to_string()),
                ("file_cache_bytes", &file_cache_bytes.to_string()),
                ("icons_asked_bytes", &icons_asked_bytes.to_string()),
                ("slow_panel_bytes", &slow_panel_bytes.to_string()),
                ("slow_rows_bytes", &slow_rows_bytes.to_string()),
                ("chats_bytes", &chats_bytes.to_string()),
                ("config_bytes", &config_bytes.to_string()),
                ("usage_bytes", &self.usage.held_bytes().to_string()),
                ("painter_bytes", &self.painter.held_bytes().to_string()),
                ("when", when),
            ],
        );
    }
}

fn chord_name(chord: Hotkey) -> &'static str {
    match chord {
        Hotkey::AltSpace => "altSpace",
        Hotkey::CtrlSpace => "ctrlSpace",
    }
}

fn key_down(vk: i32) -> bool {
    // SAFETY: a plain query of a key's state.
    (unsafe { GetKeyState(vk) }) < 0
}

extern "system" fn panel_proc<H: ListHost>(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let vk = wparam.0 as u32;
    match message {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            // SAFETY: validates the client area of the window being painted; no pointers.
            let _validated = unsafe { ValidateRect(Some(hwnd), None) };
            return LRESULT(0);
        }
        WM_ACTIVATE if wparam.0 & 0xFFFF == 0 => {
            with_panel::<H, _>(|panel| panel.hide(false));
            return LRESULT(0);
        }
        WM_CLOSE => {
            with_panel::<H, _>(|panel| panel.hide(true));
            return LRESULT(0);
        }
        WM_CHAR => {
            let began = Instant::now();
            let before = with_panel::<H, _>(|panel| panel.edits).unwrap_or(0);
            let action = with_panel::<H, _>(|panel| panel.typed(wparam.0 as u16));
            carry_out::<H>(action.unwrap_or(Do::Nothing));
            with_panel::<H, _>(|panel| panel.report_query(began, before));
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let began = Instant::now();
            let before = with_panel::<H, _>(|panel| panel.edits).unwrap_or(0);
            let ctrl = key_down(VK_CONTROL.0 as i32);
            let shift = key_down(0x10);
            if vk == VK_TAB {
                let action = with_panel::<H, _>(|panel| {
                    if panel.tab(shift) {
                        Do::Redraw
                    } else {
                        Do::Nothing
                    }
                });
                carry_out::<H>(action.unwrap_or(Do::Nothing));
            } else {
                let instead = with_panel::<H, _>(|panel| panel.enter(vk, ctrl, shift)).flatten();
                match instead {
                    Some(activation) => super::work::apply::<H>(None, activation),
                    None => {
                        let action = with_panel::<H, _>(|panel| panel.key(vk, ctrl));
                        carry_out::<H>(action.unwrap_or(Do::Nothing));
                    }
                }
            }
            with_panel::<H, _>(|panel| panel.report_query(began, before));
            return LRESULT(0);
        }
        WM_SYSKEYDOWN => {
            if let Some(Some(action)) = with_panel::<H, _>(|panel| panel.alt_key(vk)) {
                carry_out::<H>(action);
                return LRESULT(0);
            }
        }
        WM_SYSCHAR => return LRESULT(0),
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let action = with_panel::<H, _>(|panel| panel.click(x, y));
            carry_out::<H>(action.unwrap_or(Do::Nothing));
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            let action = with_panel::<H, _>(|panel| panel.move_by(if delta > 0 { -1 } else { 1 }));
            carry_out::<H>(action.unwrap_or(Do::Nothing));
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == PASTE_TIMER => {
            // SAFETY: calls on this thread's own window; a timer that is not set only makes
            // KillTimer fail.
            quiet(unsafe { KillTimer(Some(hwnd), PASTE_TIMER) });
            crate::host::paste();
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == QUERY_TIMER => {
            // SAFETY: as above.
            quiet(unsafe { KillTimer(Some(hwnd), QUERY_TIMER) });
            with_panel::<H, _>(|panel| {
                if panel.shown && panel.output.is_none() && panel.prompt.is_none() {
                    panel.run_searches();
                }
            });
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == REFRESH_TIMER => {
            // SAFETY: as above.
            quiet(unsafe { KillTimer(Some(hwnd), REFRESH_TIMER) });
            with_panel::<H, _>(|panel| panel.spawn_scan());
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: default processing of the unchanged message.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn carry_out<H: ListHost>(action: Do) {
    match action {
        Do::Nothing => {}
        Do::Redraw => {
            with_panel::<H, _>(|panel| panel.draw());
        }
        Do::Hide => {
            with_panel::<H, _>(|panel| panel.hide(true));
        }
        Do::Run(position) => {
            let chosen = with_panel::<H, _>(|panel| {
                let row = panel.items.get(position)?.clone();
                let activation = panel.host.activate(&row, panel.previous);
                Some((row, activation))
            })
            .flatten();
            if let Some((row, activation)) = chosen {
                super::work::apply::<H>(row.usage, activation);
            }
        }
    }
}

/// Starts the panel on its own thread. The panel reads the launcher configuration and switches
/// per-program shortcuts through the installed [`crate::host::PanelHost`].
pub fn start<H: ListHost>(handle: &'static Handle, spec: Spec, host: H) -> std::io::Result<()> {
    sync_app_keys();
    std::thread::Builder::new()
        .name(spec.thread_name.to_string())
        .spawn(move || thread_main(handle, spec, host))
        .map(drop)
}

/// Registers the per-program shortcuts of the current configuration.
pub(super) fn sync_app_keys() {
    app_keys::sync(config::parse(&crate::host::launcher_config_json()).app_hotkeys);
}

fn thread_main<H: ListHost>(handle: &'static Handle, spec: Spec, host: H) {
    // SAFETY: a null module name asks for the calling process's own module handle.
    let Some(instance) = unsafe { GetModuleHandleW(None) }.ok().map(HINSTANCE::from) else {
        return;
    };
    let class_name = HSTRING::from(spec.class_name);
    let class = PCWSTR(class_name.as_ptr());
    let _class = match ClassGuard::register(class, Some(panel_proc::<H>), instance) {
        Ok(guard) => guard,
        Err(error) => {
            host.win32_error("RegisterClassW", &error, "launcher");
            return;
        }
    };
    let window = match OwnedWindow::overlay(
        class,
        spec.window_title,
        (0, 0, 0, 0),
        rightkit_overlay::OverlayStyle::KEYBOARD,
        instance,
    ) {
        Ok(window) => window,
        Err(error) => {
            host.win32_error("CreateWindowExW", &error, "launcher");
            return;
        }
    };
    let Some(painter) = TextPainter::new() else {
        return;
    };
    let mut panel = Panel {
        host,
        spec,
        handle,
        mail: Arc::new(Mail::default()),
        window,
        painter,
        keys: None,
        hot: None,
        applied: None,
        settled: 0,
        prompted: false,
        shown: false,
        scale: 1.0,
        origin: (0, 0),
        previous: 0,
        query: Vec::new(),
        caret: 0,
        high: None,
        items: Vec::new(),
        selected: 0,
        tops: Vec::new(),
        scroll: 0.0,
        apps: Vec::new(),
        running: Vec::<Running>::new(),
        pins: Vec::new(),
        config: Config::default(),
        output: None,
        editor: None,
        runs: 0,
        file_rows: Vec::new(),
        file_text: String::new(),
        prompt: None,
        rows_done: None,
        edits: 0,
        before_tab: 0,
        rates: None,
        usage: Usage::from_document(None),
        slow: None,
        related: None,
        chats: Vec::new(),
        opened_at: None,
        memory_logged: false,
    };
    panel.usage = Usage::from_document(panel.read_kept("usage.json"));
    PANEL.with(|cell| *cell.borrow_mut() = Some(Box::new(panel)));

    let mut message = MSG::default();
    // SAFETY: `message` is a live MSG; the call only creates this thread's message queue.
    let _had_message = unsafe { PeekMessageW(&mut message, None, WM_USER, WM_USER, PM_NOREMOVE) };
    // SAFETY: a plain query of the calling thread's id.
    handle
        .thread
        .store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
    with_panel::<H, _>(|panel| panel.sync_hotkey());
    with_panel::<H, _>(|panel| {
        let _ = panel.render();
    });

    // SAFETY: `message` is a live MSG owned by this loop.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        if !message.hwnd.0.is_null() {
            // SAFETY: `message` was just filled by GetMessageW and outlives both calls.
            unsafe {
                let _translated = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            continue;
        }
        match message.message {
            WM_SYNC => {
                with_panel::<H, _>(|panel| {
                    panel.sync_hotkey();
                    panel.resettle_if_answer_changed();
                });
            }
            WM_TOGGLE => {
                with_panel::<H, _>(|panel| panel.toggle_panel());
            }
            WM_OPEN => {
                with_panel::<H, _>(|panel| {
                    if !panel.shown {
                        panel.show();
                    }
                });
            }
            WM_KEYWORD => {
                let keyword = handle
                    .keyword
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                if let Some(keyword) = keyword {
                    with_panel::<H, _>(|panel| panel.open_keyword(keyword));
                }
            }
            WM_PROMPT => {
                with_panel::<H, _>(|panel| panel.show_prompt());
            }
            WM_OUTPUT => {
                with_panel::<H, _>(|panel| panel.take_outcome());
            }
            WM_RATES => {
                with_panel::<H, _>(|panel| panel.take_rates());
            }
            WM_APPS => {
                with_panel::<H, _>(|panel| panel.take_scanned());
            }
            WM_FILE_ROWS => {
                with_panel::<H, _>(|panel| panel.take_file_rows());
            }
            WM_FILES_REVISED => {
                with_panel::<H, _>(|panel| panel.revise_files());
            }
            WM_SLOW_ROWS => {
                with_panel::<H, _>(|panel| panel.take_slow_rows());
            }
            WM_RELATED_ROWS => {
                with_panel::<H, _>(|panel| panel.take_related_rows());
            }
            WM_AI_ANSWER => {
                with_panel::<H, _>(|panel| panel.take_ai_answer());
            }
            WM_DEFINE => {
                with_panel::<H, _>(|panel| panel.take_definition());
            }
            WM_ICONS => {
                with_panel::<H, _>(|panel| {
                    if panel.shown && panel.output.is_none() {
                        panel.draw();
                    }
                });
            }
            _ => {}
        }
    }
    handle.thread.store(0, Ordering::Relaxed);
    PANEL.with(|cell| drop(cell.borrow_mut().take()));
}
