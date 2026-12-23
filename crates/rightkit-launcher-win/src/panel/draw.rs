//! Painting the field and the result list, and the panel's accessibility tree.

use super::ListHost;
use super::output::AskState;
use super::window::Panel;
use super::work::{cached_icon, warm_icons_later};
use rightkit_a11y_win::{Element, Kind, Tree, shifted};
use rightkit_notch_ui::text::visible_prefix;
use rightkit_overlay_win::response_layout;
use rightkit_win_ui::canvas::{Canvas, Mask};
use rightkit_win_ui::{glyphs, surface};

const MAX_RUN_PX: f32 = 4096.0;

pub(super) fn draw_text(
    ink: u32,
    canvas: &mut Canvas,
    mask: &Mask,
    x: f32,
    mid_y: f32,
    room: f32,
    alpha: f32,
) {
    let width = mask.width.min(room.max(0.0) as usize);
    if width == 0 || mask.height == 0 {
        return;
    }
    let y = (mid_y - mask.height as f32 / 2.0).round() as i32;
    if width == mask.width {
        canvas.draw_mask(mask, x.round() as i32, y, ink, alpha);
        return;
    }
    let mut cut = Mask {
        width,
        height: mask.height,
        coverage: Vec::with_capacity(width * mask.height),
    };
    for row in 0..mask.height {
        let start = row * mask.width;
        cut.coverage
            .extend_from_slice(&mask.coverage[start..start + width]);
    }
    canvas.draw_mask(&cut, x.round() as i32, y, ink, alpha);
}

impl<H: ListHost> Panel<H> {
    pub(super) fn mask(&mut self, text: &str, size: f32, bold: bool) -> Option<Mask> {
        let px = (size * self.scale).round() as i32;
        self.painter
            .render(visible_prefix(text, px, MAX_RUN_PX), px, bold)
    }

    fn draw_list(&mut self, width: usize) -> Canvas {
        let s = self.scale;
        let theme = self.spec.theme;
        let words = self.host.words();
        let mut tops = Vec::with_capacity(self.items.len());
        let mut headers = Vec::new();
        let mut y = 0.0f32;
        for (position, item) in self.items.iter().enumerate() {
            if position == 0 || self.items[position - 1].section != item.section {
                let gap = if position == 0 {
                    theme.header_top_first
                } else {
                    theme.header_top
                };
                y += gap * s;
                headers.push((y, item.section));
                y += (theme.header_line + theme.header_bottom) * s;
            }
            tops.push(y);
            y += theme.row_height * s;
        }
        let height = (y + theme.list_bottom * s).ceil().max(1.0) as usize;
        let mut canvas = Canvas::new(width, height);
        canvas.fill_round_rect(
            0.0,
            0.0,
            width as f32,
            height as f32,
            [0.0; 4],
            theme.fill,
            1.0,
        );
        for (top, section) in headers {
            if let Some(mask) = self.mask(self.host.section_title(section), theme.header_text, true)
            {
                let mid = top + theme.header_mid * s;
                draw_text(
                    theme.ink,
                    &mut canvas,
                    &mask,
                    theme.field_pad * s,
                    mid,
                    width as f32,
                    theme.header_alpha,
                );
            }
        }
        let items = self.items.clone();
        let mut missing: Vec<String> = Vec::new();
        for (position, item) in items.iter().enumerate() {
            let top = tops[position];
            let mid = top + theme.row_height * s / 2.0;
            if position == self.selected {
                canvas.fill_continuous_rect(
                    (
                        theme.row_inset * s,
                        top,
                        width as f32 - 2.0 * theme.row_inset * s,
                        theme.row_height * s,
                    ),
                    theme.row_radius * s,
                    theme.ink,
                    theme.selected_alpha,
                );
            }
            let icon_x = (theme.row_inset + theme.row_pad) * s;
            let icon = item.icon.as_deref().and_then(|path| {
                let held = cached_icon(path);
                if held.is_none() {
                    missing.push(path.to_string());
                }
                held
            });
            match icon {
                Some(icon) => canvas.draw_image(
                    &icon.pixels,
                    (icon.width, icon.height),
                    icon_x,
                    mid - theme.icon * s / 2.0,
                    theme.icon * s,
                    theme.icon * s,
                ),
                None => {
                    let size = theme.icon * s * 0.66;
                    let centre = (icon_x + theme.icon * s / 2.0, mid);
                    self.host
                        .draw_mark(&mut canvas, item, centre, size, theme.mark_alpha);
                }
            }
            let hint = if position < 9 {
                self.mask(
                    &format!("{}{}", words.alt, position + 1),
                    theme.subtitle_text,
                    false,
                )
            } else {
                None
            };
            let right = width as f32 - (theme.row_inset + theme.row_pad) * s;
            let hint_width = hint.as_ref().map_or(0.0, |mask| mask.width as f32);
            if let Some(mask) = &hint {
                draw_text(
                    theme.ink,
                    &mut canvas,
                    mask,
                    right - hint_width,
                    mid - theme.hint_lift * s,
                    hint_width,
                    theme.hint_alpha,
                );
            }
            let text_x = icon_x + (theme.icon + theme.icon_gap) * s;
            let room = right - hint_width - 8.0 * s - text_x;
            let title_px = (theme.title_text * self.scale).round() as i32;
            let title = self
                .painter
                .render_semibold(visible_prefix(&item.title, title_px, MAX_RUN_PX), title_px);
            let subtitle = item
                .subtitle
                .as_deref()
                .and_then(|text| self.mask(text, theme.subtitle_text, false));
            match (title, subtitle) {
                (Some(title), Some(subtitle)) => {
                    draw_text(
                        theme.ink,
                        &mut canvas,
                        &title,
                        text_x,
                        mid - theme.title_rise * s,
                        room,
                        1.0,
                    );
                    draw_text(
                        theme.ink,
                        &mut canvas,
                        &subtitle,
                        text_x,
                        mid + theme.subtitle_mid * s,
                        room,
                        theme.subtitle_alpha,
                    );
                }
                (Some(title), None) => {
                    draw_text(theme.ink, &mut canvas, &title, text_x, mid, room, 1.0);
                }
                _ => {}
            }
        }
        self.tops = tops;
        warm_icons_later(self.handle, missing);
        canvas
    }

    pub(super) fn render(&mut self) -> Canvas {
        let s = self.scale;
        let theme = self.spec.theme;
        let mut canvas = self.render_content();
        let (w, h) = (canvas.width as f32, canvas.height as f32);
        canvas.stroke_continuous_rect(
            (0.0, 0.0, w, h),
            theme.radius * s,
            theme.edge_width * s,
            theme.ink,
            theme.edge_alpha,
        );
        canvas
    }

    fn render_content(&mut self) -> Canvas {
        let s = self.scale;
        let theme = self.spec.theme;
        let words = self.host.words();
        let width = (theme.width * s).round() as usize;
        let height = (theme.height * s).round() as usize;
        let (w, h) = (width as f32, height as f32);
        let mut canvas = Canvas::new(width, height);
        canvas.fill_continuous_rect((0.0, 0.0, w, h), theme.radius * s, theme.fill, 1.0);
        if self.editor.is_some() {
            self.render_editor(&mut canvas, (w, h));
            self.tops.clear();
            return canvas;
        }
        if self.output.is_some() {
            self.render_output(&mut canvas, (w, h));
            self.tops.clear();
            return canvas;
        }

        let field_mid = theme.field_height * s / 2.0;
        let text_x = (theme.field_pad + theme.field_indent) * s;
        let room = w - text_x - theme.field_pad * s;
        glyphs::row_glyph(
            &mut canvas,
            glyphs::RowGlyph::Magnifier,
            (
                theme.field_pad * s + theme.field_magnifier * s / 2.0,
                field_mid,
            ),
            theme.field_magnifier * s,
            theme.ink,
            theme.magnifier_alpha,
        );
        let typed: String = self.query.iter().collect();
        let text_mid = field_mid - theme.field_lift * s;
        let mut caret_x = text_x;
        if let Some(holder) = self.prompt.clone() {
            let ask = self.host.conflict_title(&holder);
            if let Some(mask) = self.mask(&ask, theme.field_text, false) {
                draw_text(theme.ink, &mut canvas, &mask, text_x, text_mid, room, 1.0);
            }
        } else if typed.is_empty() {
            if let Some(mask) = self.mask(words.placeholder, theme.field_text, false) {
                draw_text(
                    theme.ink,
                    &mut canvas,
                    &mask,
                    text_x,
                    text_mid,
                    room,
                    theme.placeholder_alpha,
                );
            }
        } else {
            if let Some(mask) = self.mask(&typed, theme.field_text, false) {
                draw_text(theme.ink, &mut canvas, &mask, text_x, text_mid, room, 1.0);
            }
            let before: String = self.query[..self.caret].iter().collect();
            let marked = self.mask(&format!("{before}|"), theme.field_text, false);
            let mark = self.mask("|", theme.field_text, false);
            if let (Some(marked), Some(mark)) = (marked, mark) {
                caret_x += marked.width.saturating_sub(mark.width) as f32;
            }
        }
        if self.prompt.is_none() {
            let caret_height = theme.field_text * 1.2 * s;
            canvas.fill_round_rect(
                caret_x.min(w - theme.field_pad * s),
                text_mid - caret_height / 2.0,
                (1.5 * s).max(1.0),
                caret_height,
                [0.0; 4],
                theme.ink,
                theme.caret_alpha,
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

        let list_top = ((theme.field_height + 1.0) * s).ceil() as usize;
        let view = height.saturating_sub(list_top + 1);
        if self.items.is_empty() {
            let note = if self.text().is_empty() {
                words.type_to_search
            } else {
                words.no_matches
            };
            if let Some(mask) = self.mask(note, theme.note_text, false) {
                let x = (w - mask.width as f32) / 2.0;
                let mid = list_top as f32 + view as f32 / 2.0 - theme.note_lift * s;
                draw_text(theme.ink, &mut canvas, &mask, x, mid, w, theme.note_alpha);
            }
            self.tops.clear();
            return canvas;
        }

        let list = self.draw_list(width);
        if let Some(top) = self.tops.get(self.selected).copied() {
            let row = theme.row_height * s;
            let lead = (theme.header_line + theme.header_bottom + theme.header_top) * s;
            if top - lead < self.scroll {
                self.scroll = (top - lead).max(0.0);
            }
            if top + row + theme.list_bottom * s > self.scroll + view as f32 {
                self.scroll = top + row + theme.list_bottom * s - view as f32;
            }
        }
        let limit = list.height.saturating_sub(view) as f32;
        self.scroll = self.scroll.clamp(0.0, limit);
        let offset = self.scroll.round() as usize;

        let mut shape = Canvas::new(width, height);
        shape.fill_continuous_rect((0.0, 0.0, w, h), theme.radius * s, theme.ink, 1.0);
        for row in 0..view.min(list.height.saturating_sub(offset)) {
            let source = (offset + row) * list.width;
            let target = (list_top + row) * width;
            for column in 0..list.width {
                if shape.pixels[target + column] >> 24 == 0xFF {
                    canvas.pixels[target + column] = list.pixels[source + column];
                }
            }
        }
        canvas
    }

    fn a11y_tree(&self) -> Tree {
        let theme = self.spec.theme;
        let words = self.host.words();
        let id = self.spec.a11y_id;
        let s = self.scale;
        let (w, h) = ((theme.width * s).round(), (theme.height * s).round());
        let mode = if self.editor.is_some() {
            "note"
        } else if self.output.is_some() {
            "output"
        } else {
            "search"
        };
        let mut tree = Tree::new();
        let root = tree.add(
            None,
            Element::new(
                id.to_string(),
                Kind::Pane,
                shifted((0.0, 0.0, w, h), self.origin),
            )
            .named(words.panel_name)
            .attr("visible", true)
            .attr("mode", mode)
            .attr("rows", self.items.len()),
        );
        if let Some(view) = self.output.as_ref().and_then(|output| output.ask.as_ref()) {
            let headed = view.rows.iter().any(|line| {
                matches!(
                    line.role,
                    response_layout::Role::Title | response_layout::Role::Heading
                )
            });
            let state = match view.state {
                AskState::Pending => "pending",
                AskState::Answer => "answer",
                AskState::Error => "error",
            };
            tree.add(
                Some(root),
                Element::new(
                    format!("{id}.answer"),
                    Kind::Pane,
                    shifted(
                        (0.0, theme.field_height * s, w, h - theme.field_height * s),
                        self.origin,
                    ),
                )
                .named(words.answer_name)
                .attr("state", state)
                .attr("formatted", if headed { "yes" } else { "no" })
                .attr(
                    "end",
                    if view.shown_end == view.rows.len() {
                        "yes"
                    } else {
                        "no"
                    },
                ),
            );
        }
        if mode != "search" {
            return tree;
        }
        let typed: String = self.query.iter().collect();
        tree.add(
            Some(root),
            Element::new(
                format!("{id}.input"),
                Kind::Edit,
                shifted((0.0, 0.0, w, theme.field_height * s), self.origin),
            )
            .named(words.input_name)
            .valued(typed)
            .attr("focused", true),
        );
        let list_top = ((theme.field_height + 1.0) * s).ceil();
        let offset = self.scroll.round();
        if self.tops.len() != self.items.len() {
            return tree;
        }
        for (position, (item, top)) in self.items.iter().zip(&self.tops).enumerate() {
            let y = list_top + top - offset;
            if y + theme.row_height * s <= list_top || y >= h {
                continue;
            }
            let bounds = shifted(
                (
                    theme.row_inset * s,
                    y,
                    w - 2.0 * theme.row_inset * s,
                    theme.row_height * s,
                ),
                self.origin,
            );
            let detail = item.subtitle.clone().or_else(|| item.usage.clone());
            let text = match &detail {
                Some(detail) => format!("{} {detail}", item.title),
                None => item.title.clone(),
            };
            let mut row = Element::new(format!("{id}.row"), Kind::ListItem, bounds)
                .named(&item.title)
                .attr("kind", item.section)
                .attr(
                    "running",
                    item.section == self.spec.running_section || item.window != 0,
                )
                .attr("selected", position == self.selected)
                .attr("focused", position == self.selected)
                .attr("index", position)
                .attr("text", text);
            if let Some(detail) = detail {
                row = row.valued(detail);
            }
            tree.add(Some(root), row);
        }
        tree
    }

    pub(super) fn draw(&mut self) {
        let canvas = self.render();
        if let Err(error) = surface::present(self.window.hwnd(), &canvas, Some(self.origin)) {
            self.host
                .win32_error("UpdateLayeredWindow", &error, "launcher");
        }
        if self.shown {
            rightkit_a11y_win::publish(self.spec.a11y_area, self.a11y_tree());
        }
    }
}
