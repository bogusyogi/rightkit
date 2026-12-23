//! Keys, the pointer and the query field.

use super::output::{
    VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP,
    VK_V,
};
use super::window::{Do, Panel, QUERY_TIMER, REFRESH_TIMER, quiet};
use super::work::{clipboard_text, now_secs};
use super::{Activation, Kept, ListHost};
use crate::chat;
use rightkit_launcher::{input, notes as launcher_notes};
use rightkit_win_ui::raii::hwnd_from_key;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SetTimer, WM_CLOSE};

const VK_1: u32 = 0x31;
const VK_9: u32 = 0x39;
const VK_D: u32 = 0x44;
const VK_P: u32 = 0x50;
const VK_Q: u32 = 0x51;
pub(super) const QUERY_MAX: usize = 200;
const QUERY_MS: u32 = 60;
const REFRESH_MS: u32 = 600;

impl<H: ListHost> Panel<H> {
    pub(super) fn tab(&mut self, back: bool) -> bool {
        let actions: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.section == self.spec.action_section)
            .map(|(position, _)| position)
            .collect();
        if actions.is_empty()
            || self.output.is_some()
            || self.editor.is_some()
            || self.prompt.is_some()
        {
            return false;
        }
        let at = actions.iter().position(|row| *row == self.selected);
        self.selected = match (at, back) {
            (None, false) => {
                self.before_tab = self.selected;
                actions[0]
            }
            (None, true) => return false,
            (Some(at), false) => actions[(at + 1) % actions.len()],
            (Some(0), true) => self.before_tab.min(self.items.len().saturating_sub(1)),
            (Some(at), true) => actions[at - 1],
        };
        true
    }

    fn queue_search(&mut self) {
        self.mail.next_generation();
        // SAFETY: a timer on this thread's own window; setting it again restarts it.
        let _ = unsafe { SetTimer(Some(self.window.hwnd()), QUERY_TIMER, QUERY_MS, None) };
    }

    pub(super) fn insert(&mut self, text: &str) {
        for c in text.chars() {
            if self.query.len() >= QUERY_MAX {
                break;
            }
            if c >= ' ' && c != '\u{7f}' {
                self.query.insert(self.caret, c);
                self.caret += 1;
            }
        }
        self.edited();
    }

    pub(super) fn typed(&mut self, unit: u16) -> Do {
        if self.editor.is_some() {
            return self.editor_typed(unit);
        }
        if self.output.is_some() || self.prompt.is_some() {
            return Do::Nothing;
        }
        match input::utf16_typed(&mut self.high, unit) {
            Some(c) if c >= ' ' && c != '\u{7f}' => {
                self.insert(&c.to_string());
                Do::Redraw
            }
            _ => Do::Nothing,
        }
    }

    fn edited(&mut self) -> Do {
        self.selected = 0;
        self.scroll = 0.0;
        self.edits += 1;
        self.recompute();
        self.queue_search();
        Do::Redraw
    }

    pub(super) fn move_by(&mut self, delta: isize) -> Do {
        if let Some(editor) = self.editor.as_mut() {
            editor.editor.vertical(delta * 3);
            return Do::Redraw;
        }
        let count = self.items.len() as isize;
        if count == 0 {
            return Do::Nothing;
        }
        self.selected = (self.selected as isize + delta).rem_euclid(count) as usize;
        Do::Redraw
    }

    /// What the application does instead of choosing the row on Return.
    pub(super) fn enter(
        &mut self,
        vk: u32,
        ctrl: bool,
        shift: bool,
    ) -> Option<Activation<H::Action>> {
        if vk != VK_RETURN || self.output.is_some() || self.editor.is_some() {
            return None;
        }
        let row = self.items.get(self.selected)?.clone();
        self.host.enter(&row, ctrl, shift, self.previous)
    }

    pub(super) fn key(&mut self, vk: u32, ctrl: bool) -> Do {
        if self.editor.is_some() {
            return self.editor_key(vk, ctrl);
        }
        if self.output.is_some() {
            return self.output_key(vk);
        }
        if self.prompt.is_some() && !matches!(vk, VK_UP | VK_DOWN | VK_RETURN | VK_ESCAPE) {
            return Do::Nothing;
        }
        match vk {
            VK_UP => self.move_by(-1),
            VK_DOWN => self.move_by(1),
            VK_RETURN => Do::Run(self.selected),
            VK_ESCAPE => Do::Hide,
            VK_LEFT => {
                self.caret = self.caret.saturating_sub(1);
                Do::Redraw
            }
            VK_RIGHT => {
                self.caret = (self.caret + 1).min(self.query.len());
                Do::Redraw
            }
            VK_HOME => {
                self.caret = 0;
                Do::Redraw
            }
            VK_END => {
                self.caret = self.query.len();
                Do::Redraw
            }
            VK_BACK if self.caret > 0 => {
                input::backspace(&mut self.query, &mut self.caret, ctrl);
                self.edited()
            }
            VK_DELETE if self.caret < self.query.len() => {
                self.query.remove(self.caret);
                self.edited()
            }
            VK_V if ctrl => match clipboard_text() {
                Some(text) => {
                    let line = text.lines().next().unwrap_or("").to_string();
                    self.insert(&line);
                    Do::Redraw
                }
                None => Do::Nothing,
            },
            _ => Do::Nothing,
        }
    }

    fn selected_kept(&self) -> Option<Kept> {
        self.items.get(self.selected)?.kept.clone()
    }

    fn pin_selected(&mut self) -> Option<Do> {
        match self.selected_kept() {
            Some(Kept::Note(path)) => {
                let base = self.dir()?;
                let pinned = launcher_notes::list(&base, false, "")
                    .iter()
                    .any(|note| note.path == path && note.pinned);
                launcher_notes::set_pinned(&base, &path, !pinned);
                self.recompute();
                return Some(Do::Redraw);
            }
            Some(Kept::Chat(id)) => {
                let entry = self.chats.iter_mut().find(|entry| entry.id == id)?;
                entry.pinned = !entry.pinned;
                if let Some(dir) = self.dir() {
                    chat::save(&dir, &self.chats);
                }
                self.recompute();
                return Some(Do::Redraw);
            }
            None => {}
        }
        let path = self.items.get(self.selected)?.pin.clone()?;
        match self.pins.iter().position(|pin| *pin == path) {
            Some(position) => {
                self.pins.remove(position);
            }
            None => self.pins.push(path),
        }
        self.save_pins();
        self.recompute();
        Some(Do::Redraw)
    }

    pub(super) fn alt_key(&mut self, vk: u32) -> Option<Do> {
        if self.editor.is_some() {
            return Some(if matches!(vk, VK_D | VK_BACK) {
                self.delete_open_note()
            } else {
                Do::Nothing
            });
        }
        if self.output.is_some() {
            return None;
        }
        match vk {
            VK_1..=VK_9 => Some(Do::Run((vk - VK_1) as usize)),
            VK_D => {
                let Some(Kept::Note(path)) = self.selected_kept() else {
                    return None;
                };
                let base = self.dir()?;
                launcher_notes::delete(&base, &path, now_secs());
                self.recompute();
                Some(Do::Redraw)
            }
            VK_P => self.pin_selected(),
            VK_Q => {
                let window = self.items.get(self.selected)?.window;
                if window != 0 {
                    // SAFETY: posting to a window handle that may have gone is harmless.
                    quiet(unsafe {
                        PostMessageW(Some(hwnd_from_key(window)), WM_CLOSE, WPARAM(0), LPARAM(0))
                    });
                    // SAFETY: a timer on this thread's own window; it re-reads the app list once
                    // the app has gone.
                    let _ = unsafe {
                        SetTimer(Some(self.window.hwnd()), REFRESH_TIMER, REFRESH_MS, None)
                    };
                }
                Some(Do::Nothing)
            }
            _ => None,
        }
    }

    pub(super) fn click(&mut self, x: i32, y: i32) -> Do {
        if self.output.is_some() || self.editor.is_some() {
            return Do::Nothing;
        }
        let theme = self.spec.theme;
        let s = self.scale;
        let list_top = (theme.field_height + 1.0) * s;
        let (x, y) = (x as f32, y as f32);
        if y < list_top || x < theme.row_inset * s || x > (theme.width - theme.row_inset) * s {
            return Do::Nothing;
        }
        let at = y - list_top + self.scroll;
        let hit = self
            .tops
            .iter()
            .position(|top| at >= *top && at < *top + theme.row_height * s);
        match hit {
            Some(position) => Do::Run(position),
            None => Do::Nothing,
        }
    }
}
