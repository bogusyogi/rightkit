//! The command output view, the answer view and the note editor.

use super::draw::draw_text;
use super::window::{Do, Panel};
use super::work::{clipboard_text, now_secs};
use super::{ListHost, Theme};
use crate::apps;
use rightkit_launcher::{editor::Editor, input, notes as launcher_notes};
use rightkit_overlay_win::response_layout;
use rightkit_win_ui::canvas::Canvas;
use std::path::{Path, PathBuf};

const EDITOR_MAX: usize = 256 * 1024;
pub(super) const VK_BACK: u32 = 0x08;
pub(super) const VK_RETURN: u32 = 0x0D;
pub(super) const VK_ESCAPE: u32 = 0x1B;
pub(super) const VK_END: u32 = 0x23;
pub(super) const VK_HOME: u32 = 0x24;
pub(super) const VK_LEFT: u32 = 0x25;
pub(super) const VK_UP: u32 = 0x26;
pub(super) const VK_RIGHT: u32 = 0x27;
pub(super) const VK_DOWN: u32 = 0x28;
pub(super) const VK_DELETE: u32 = 0x2E;
pub(super) const VK_V: u32 = 0x56;

pub(super) struct Output {
    pub(super) title: String,
    pub(super) lines: Vec<String>,
    pub(super) top: usize,
    pub(super) run: u32,
    pub(super) ask: Option<AskView>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AskState {
    Pending,
    Answer,
    Error,
}

pub(super) struct AskView {
    pub(super) state: AskState,
    pub(super) provider: Option<String>,
    doc: response_layout::ResponseDocument,
    pub(super) rows: Vec<response_layout::VisualLine>,
    laid_for: i32,
    last_page: usize,
    pub(super) shown_end: usize,
}

impl AskView {
    pub(super) fn new(state: AskState, text: &str) -> Self {
        let doc = if state == AskState::Answer {
            response_layout::ResponseDocument::from_text(text, &response_layout::Limits::DEFAULT)
        } else {
            response_layout::ResponseDocument::plain(text)
        };
        AskView {
            state,
            provider: None,
            doc,
            rows: Vec::new(),
            laid_for: -1,
            last_page: 0,
            shown_end: 0,
        }
    }

    /// `retry` is the line under the reason that says how to ask again.
    pub(super) fn error(reason: &str, retry: &str) -> Self {
        Self::new(AskState::Error, &format!("{reason}\n{retry}"))
    }
}

fn ask_face(theme: &Theme, role: response_layout::Role) -> (f32, bool) {
    match role {
        response_layout::Role::Title => (theme.ask_title_block, true),
        response_layout::Role::Heading => (theme.ask_head, true),
        response_layout::Role::Body => (theme.ask_text, false),
        response_layout::Role::Metadata => (theme.ask_meta, false),
        response_layout::Role::Code => (theme.ask_code, false),
    }
}

fn is_heading(role: response_layout::Role) -> bool {
    matches!(
        role,
        response_layout::Role::Title | response_layout::Role::Heading
    )
}

fn ask_row_height(
    theme: &Theme,
    rows: &[response_layout::VisualLine],
    at: usize,
    scale: f32,
) -> f32 {
    let row = &rows[at];
    let next = rows.get(at + 1);
    if row.text.is_empty() {
        let gap = if next.is_some_and(|next| is_heading(next.role)) {
            theme.ask_section_gap
        } else {
            theme.ask_paragraph_gap
        };
        return gap * scale;
    }
    let closes_heading = is_heading(row.role)
        && next.is_some_and(|next| !next.text.is_empty() && next.block != row.block);
    let extra = if closes_heading {
        theme.ask_heading_gap
    } else {
        0.0
    };
    (theme.ask_line + extra) * scale
}

pub(super) struct Note {
    path: PathBuf,
    pub(super) editor: Editor,
}

impl Note {
    fn save(&self) -> bool {
        rightkit_fs::atomic_write(&self.path, self.editor.contents().as_bytes()).is_ok()
    }
}

impl<H: ListHost> Panel<H> {
    pub(super) fn open_editor(&mut self, path: &Path) -> bool {
        let Ok(bytes) = std::fs::read(path) else {
            return false;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            return false;
        };
        let text: Vec<char> = text.chars().filter(|c| *c != '\r').collect();
        if text.len() > EDITOR_MAX {
            return false;
        }
        self.runs = self.runs.wrapping_add(1);
        self.output = None;
        self.editor = Some(Note {
            path: path.to_path_buf(),
            editor: Editor::new(text, EDITOR_MAX, self.spec.theme.editor_wrap),
        });
        self.draw();
        true
    }

    pub(super) fn new_note(&mut self, text: &str) {
        let made = self
            .dir()
            .and_then(|base| launcher_notes::create(&base, text, now_secs()));
        match made {
            Some(path) if self.open_editor(&path) => {}
            Some(path) => {
                self.hide(false);
                apps::open(&path.to_string_lossy());
            }
            None => self.host.log("launcher", &[("note", "not_made")]),
        }
    }

    pub(super) fn restore_note(&mut self, path: &str) {
        let Some(base) = self.dir() else {
            return;
        };
        if launcher_notes::restore(&base, Path::new(path))
            && let Some(note) = launcher_notes::list(&base, false, "").into_iter().next()
            && !self.open_editor(&note.path)
        {
            self.hide(false);
            apps::open(&note.path.to_string_lossy());
        }
    }

    pub(super) fn finish_editor(&mut self) {
        let Some(editor) = self.editor.take() else {
            return;
        };
        if editor.editor.blank() {
            if let Some(base) = self.dir() {
                launcher_notes::delete(&base, &editor.path, now_secs());
            }
        } else if !editor.save() {
            self.host.log("launcher", &[("note", "not_saved")]);
        }
    }

    fn close_editor(&mut self) -> Do {
        self.finish_editor();
        self.recompute();
        Do::Redraw
    }

    pub(super) fn delete_open_note(&mut self) -> Do {
        if let Some(editor) = self.editor.take()
            && let Some(base) = self.dir()
        {
            launcher_notes::delete(&base, &editor.path, now_secs());
        }
        self.recompute();
        Do::Redraw
    }

    fn editor_changed(&mut self) -> Do {
        if let Some(editor) = self.editor.as_ref()
            && !editor.save()
        {
            self.host.log("launcher", &[("note", "not_saved")]);
        }
        Do::Redraw
    }

    pub(super) fn editor_typed(&mut self, unit: u16) -> Do {
        let Some(c) = input::utf16_typed(&mut self.high, unit) else {
            return Do::Nothing;
        };
        let c = if c == '\r' { '\n' } else { c };
        if c != '\n' && (c < ' ' || c == '\u{7f}') {
            return Do::Nothing;
        }
        let added = self
            .editor
            .as_mut()
            .is_some_and(|note| note.editor.insert(&c.to_string()));
        if added {
            self.editor_changed()
        } else {
            Do::Nothing
        }
    }

    pub(super) fn editor_key(&mut self, vk: u32, ctrl: bool) -> Do {
        if vk == VK_ESCAPE {
            return self.close_editor();
        }
        let Some(editor) = self.editor.as_mut().map(|note| &mut note.editor) else {
            return Do::Nothing;
        };
        match vk {
            VK_UP => editor.vertical(-1),
            VK_DOWN => editor.vertical(1),
            VK_LEFT => editor.left(),
            VK_RIGHT => editor.right(),
            VK_HOME => editor.home(ctrl),
            VK_END => editor.end(ctrl),
            VK_BACK => {
                return if editor.backspace(ctrl) {
                    self.editor_changed()
                } else {
                    Do::Nothing
                };
            }
            VK_DELETE => {
                return if editor.delete() {
                    self.editor_changed()
                } else {
                    Do::Nothing
                };
            }
            VK_V if ctrl => {
                let Some(text) = clipboard_text() else {
                    return Do::Nothing;
                };
                let text = text.replace("\r\n", "\n").replace('\r', "\n");
                return if editor.insert(&text) {
                    self.editor_changed()
                } else {
                    Do::Nothing
                };
            }
            _ => return Do::Nothing,
        }
        Do::Redraw
    }

    pub(super) fn render_editor(&mut self, canvas: &mut Canvas, (w, h): (f32, f32)) {
        let s = self.scale;
        let theme = self.spec.theme;
        let words = self.host.words();
        let Some(editor) = self.editor.as_mut().map(|note| &mut note.editor) else {
            return;
        };
        let line_height = theme.output_line * s;
        let first = (theme.field_height + theme.output_pad) * s;
        let room = ((h - first - theme.output_pad * s) / line_height)
            .floor()
            .max(1.0) as usize;
        let rows = editor.rows();
        let at = editor.caret_row(&rows);
        if at < editor.top {
            editor.top = at;
        } else if at >= editor.top + room {
            editor.top = at + 1 - room;
        }
        let top = editor.top;
        let column = editor.caret - rows[at].0;
        let shown: Vec<String> = rows
            .iter()
            .skip(top)
            .take(room)
            .map(|(from, to, _)| {
                editor.text[*from..*to]
                    .iter()
                    .collect::<String>()
                    .trim_end_matches('\n')
                    .to_string()
            })
            .collect();
        let before: String = editor.text[rows[at].0..rows[at].0 + column]
            .iter()
            .collect();
        let width = w - 2.0 * theme.field_pad * s;
        if let Some(mask) = self.mask(words.note, theme.field_text, false) {
            draw_text(
                theme.ink,
                canvas,
                &mask,
                theme.field_pad * s,
                theme.field_height * s / 2.0,
                width,
                1.0,
            );
        }
        let hint = words.note_hint;
        if let Some(mask) = self.mask(hint, theme.subtitle_text, false) {
            let x = w - theme.field_pad * s - mask.width as f32;
            draw_text(
                theme.ink,
                canvas,
                &mask,
                x,
                theme.field_height * s / 2.0,
                width,
                theme.hint_alpha,
            );
        }
        canvas.fill_round_rect(
            0.0,
            theme.field_height * s,
            w,
            s.max(1.0),
            [0.0; 4],
            theme.ink,
            theme.divider_alpha,
        );
        for (row, line) in shown.iter().enumerate() {
            if let Some(mask) = self.mask(line, theme.editor_text, false) {
                let mid = first + (row as f32 + 0.5) * line_height;
                draw_text(
                    theme.ink,
                    canvas,
                    &mask,
                    theme.field_pad * s,
                    mid,
                    width,
                    theme.editor_alpha,
                );
            }
        }
        let marked = self.mask(&format!("{before}|"), theme.editor_text, false);
        let mark = self.mask("|", theme.editor_text, false);
        let mut caret_x = theme.field_pad * s;
        if let (Some(marked), Some(mark)) = (marked, mark) {
            caret_x += marked.width.saturating_sub(mark.width) as f32;
        }
        let mid = first + ((at - top) as f32 + 0.5) * line_height;
        let height = theme.editor_text * 1.2 * s;
        canvas.fill_round_rect(
            caret_x.min(w - theme.field_pad * s),
            mid - height / 2.0,
            (1.5 * s).max(1.0),
            height,
            [0.0; 4],
            theme.ink,
            theme.caret_alpha,
        );
    }

    pub(super) fn output_key(&mut self, vk: u32) -> Do {
        if vk == VK_ESCAPE {
            self.output = None;
            return Do::Redraw;
        }
        let Some(output) = self.output.as_mut() else {
            return Do::Nothing;
        };
        match vk {
            VK_UP => output.top = output.top.saturating_sub(1),
            VK_DOWN => {
                let len = output
                    .ask
                    .as_ref()
                    .map_or(output.lines.len(), |view| view.rows.len());
                output.top = (output.top + 1).min(len.saturating_sub(1));
            }
            VK_HOME => output.top = 0,
            VK_END => match output.ask.as_ref() {
                Some(view) => output.top = view.last_page,
                None => return Do::Nothing,
            },
            _ => return Do::Nothing,
        }
        Do::Redraw
    }

    pub(super) fn render_output(&mut self, canvas: &mut Canvas, (w, h): (f32, f32)) {
        if self
            .output
            .as_ref()
            .is_some_and(|output| output.ask.is_some())
        {
            self.render_ask(canvas, (w, h));
            return;
        }
        let s = self.scale;
        let theme = self.spec.theme;
        let words = self.host.words();
        let Some(output) = self.output.as_ref() else {
            return;
        };
        let (title, top) = (output.title.clone(), output.top);
        let line_height = theme.output_line * s;
        let first = (theme.field_height + theme.output_pad) * s;
        let room = ((h - first - theme.output_pad * s) / line_height)
            .floor()
            .max(1.0) as usize;
        let lines: Vec<String> = output.lines.iter().skip(top).take(room).cloned().collect();
        let width = w - 2.0 * theme.field_pad * s;
        if let Some(mask) = self.mask(&title, theme.field_text, false) {
            draw_text(
                theme.ink,
                canvas,
                &mask,
                theme.field_pad * s,
                theme.field_height * s / 2.0,
                width,
                1.0,
            );
        }
        if let Some(mask) = self.mask(words.back, theme.subtitle_text, false) {
            let x = w - theme.field_pad * s - mask.width as f32;
            draw_text(
                theme.ink,
                canvas,
                &mask,
                x,
                theme.field_height * s / 2.0,
                width,
                theme.hint_alpha,
            );
        }
        canvas.fill_round_rect(
            0.0,
            theme.field_height * s,
            w,
            s.max(1.0),
            [0.0; 4],
            theme.ink,
            theme.divider_alpha,
        );
        for (row, line) in lines.iter().enumerate() {
            if let Some(mask) = self.mask(line, theme.output_text, false) {
                let mid = first + (row as f32 + 0.5) * line_height;
                draw_text(
                    theme.ink,
                    canvas,
                    &mask,
                    theme.field_pad * s,
                    mid,
                    width,
                    theme.output_alpha,
                );
            }
        }
    }

    fn render_ask(&mut self, canvas: &mut Canvas, (w, h): (f32, f32)) {
        let s = self.scale;
        let theme = self.spec.theme;
        let words = self.host.words();
        let Some(output) = self.output.as_mut() else {
            return;
        };
        let title = output.title.clone();
        let mut top = output.top;
        let Some(mut view) = output.ask.take() else {
            return;
        };
        let width = w - 2.0 * theme.field_pad * s;
        let key = width.round() as i32;
        if view.laid_for != key {
            let anchor = response_layout::block_at_row(&view.rows, top);
            let had_rows = !view.rows.is_empty();
            let rows = response_layout::layout(
                &view.doc,
                width,
                theme.ask_indent * s,
                &mut |text, role| {
                    let (size, bold) = ask_face(theme, role);
                    let px = (size * self.scale).round() as i32;
                    self.painter.measure(text, px, bold) as f32
                },
            );
            view.rows = rows;
            view.laid_for = key;
            if had_rows {
                top = response_layout::row_of_block(&view.rows, anchor);
            }
        }
        top = top.min(view.rows.len().saturating_sub(1));
        let line_height = theme.ask_line * s;
        let mut first = (theme.field_height + theme.output_pad) * s;
        let hint = self.mask(words.back, theme.subtitle_text, false);
        let hint_room = hint
            .as_ref()
            .map_or(0.0, |mask| mask.width as f32 + 12.0 * s);
        if let Some(mask) = self.mask(&title, theme.ask_title, true) {
            draw_text(
                theme.ink,
                canvas,
                &mask,
                theme.field_pad * s,
                theme.field_height * s / 2.0,
                width - hint_room,
                1.0,
            );
        }
        if let Some(mask) = hint {
            let x = w - theme.field_pad * s - mask.width as f32;
            draw_text(
                theme.ink,
                canvas,
                &mask,
                x,
                theme.field_height * s / 2.0,
                width,
                theme.hint_alpha,
            );
        }
        canvas.fill_round_rect(
            0.0,
            theme.field_height * s,
            w,
            s.max(1.0),
            [0.0; 4],
            theme.ink,
            theme.divider_alpha,
        );
        if let Some(provider) = view.provider.as_deref()
            && let Some(mask) = self.mask(provider, theme.ask_meta, false)
        {
            draw_text(
                theme.ink,
                canvas,
                &mask,
                theme.field_pad * s,
                first + line_height / 2.0,
                width,
                theme.ask_meta_alpha,
            );
            first += line_height;
        }
        let bottom = h - theme.output_pad * s;
        let mut room = bottom - first;
        let mut last_page = view.rows.len();
        while last_page > 0 {
            let height = ask_row_height(theme, &view.rows, last_page - 1, s);
            if height > room {
                break;
            }
            room -= height;
            last_page -= 1;
        }
        view.last_page = last_page.min(view.rows.len().saturating_sub(1));
        view.shown_end = top;
        let mut y = first;
        for (at, line) in view.rows.iter().enumerate().skip(top) {
            let height = ask_row_height(theme, &view.rows, at, s);
            if at > top && y + height > bottom {
                break;
            }
            view.shown_end = at + 1;
            let row_top = y;
            y += height;
            if line.text.is_empty() {
                continue;
            }
            let (size, bold) = ask_face(theme, line.role);
            let calm = if view.state == AskState::Pending {
                theme.ask_pending_alpha
            } else {
                1.0
            };
            let alpha = calm
                * match line.role {
                    response_layout::Role::Title | response_layout::Role::Heading => {
                        theme.ask_heading_alpha
                    }
                    response_layout::Role::Body => theme.ask_body_alpha,
                    response_layout::Role::Metadata => theme.ask_meta_alpha,
                    response_layout::Role::Code => theme.ask_code_alpha,
                };
            if let Some(mask) = self.mask(&line.text, size, bold) {
                let mid = row_top + line_height / 2.0;
                draw_text(
                    theme.ink,
                    canvas,
                    &mask,
                    theme.field_pad * s + line.indent,
                    mid,
                    width - line.indent,
                    alpha,
                );
            }
        }
        if let Some(output) = self.output.as_mut() {
            output.top = top;
            output.ask = Some(view);
        }
    }
}
