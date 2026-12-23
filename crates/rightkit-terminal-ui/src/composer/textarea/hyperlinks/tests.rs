//! Every visible fragment of a web address in the draft carries its whole destination.

use super::super::{TextArea, TextAreaState};
use crate::component::{Component, RenderFrame, Theme};
use crate::composer::tests::new_test_composer;
use crate::terminal::{Background, ColorDepth};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::StatefulWidgetRef;

type LinkedCell = (u16, u16, String, String);

fn strip_osc8(symbol: &str) -> String {
    match symbol.strip_prefix("\x1b]8;;") {
        Some(rest) => {
            let (_, visible) = rest.split_once('\x07').expect("destination terminator");
            visible.trim_end_matches("\x1b]8;;\x07").to_string()
        }
        None => symbol.to_string(),
    }
}

fn linked_cells(buf: &Buffer) -> Vec<LinkedCell> {
    buf.area
        .positions()
        .filter_map(|position| {
            let symbol = buf[position].symbol();
            let (destination, _) = symbol.strip_prefix("\x1b]8;;")?.split_once('\x07')?;
            Some((
                position.x,
                position.y,
                strip_osc8(symbol),
                destination.to_string(),
            ))
        })
        .collect()
}

fn render(text: &str, width: u16, height: u16) -> (TextArea, TextAreaState, Buffer) {
    let mut textarea = TextArea::new();
    textarea.insert_str(text);
    let area = Rect::new(0, 0, width, height);
    let mut buf = Buffer::empty(area);
    let mut state = TextAreaState::default();
    StatefulWidgetRef::render_ref(&(&textarea), area, &mut buf, &mut state);
    (textarea, state, buf)
}

fn linked_text(cells: &[LinkedCell]) -> String {
    cells.iter().map(|(_, _, text, _)| text.as_str()).collect()
}

fn assert_destination(buf: &Buffer, destination: &str) -> Vec<LinkedCell> {
    let linked = linked_cells(buf);
    assert!(!linked.is_empty());
    assert!(linked.iter().all(|(_, _, _, target)| target == destination));
    linked
}

struct BufFrame {
    buf: Buffer,
}

impl RenderFrame for BufFrame {
    fn area(&self) -> Rect {
        self.buf.area
    }

    fn buffer_mut(&mut self) -> &mut Buffer {
        &mut self.buf
    }

    fn set_cursor(&mut self, _position: ratatui::layout::Position) {}
}

#[test]
fn wrapped_url_fragments_keep_the_complete_destination() {
    let url = "https://example.test/owner/project/pull/20252";
    let (_, _, buf) = render(&format!("Fix CI on {url}"), 26, 5);
    let linked = assert_destination(&buf, url);
    assert_eq!(linked_text(&linked), url);
    assert!(linked.windows(2).any(|pair| pair[0].1 != pair[1].1));
    assert!(!buf[(0, 0)].symbol().contains("\x1b]8;;"));
}

#[test]
fn composer_wrapped_url_fragments_keep_the_complete_destination() {
    let url = "https://example.test/owner/project/pull/20252";
    let (mut composer, _rx) = new_test_composer();
    composer.set_text(&format!("Fix CI on {url}"));
    let area = Rect::new(0, 0, 34, 8);
    let mut frame = BufFrame {
        buf: Buffer::empty(area),
    };
    let theme = Theme::new(Background::Dark, ColorDepth::TrueColor);

    composer.render(&mut frame, area, &theme);

    let linked = assert_destination(&frame.buf, url);
    assert_eq!(linked_text(&linked), url);
    assert!(linked.windows(2).any(|pair| pair[0].1 != pair[1].1));
}

#[test]
fn scrolled_url_fragments_keep_the_offscreen_destination() {
    let url = "https://example.test/alpha/beta/gamma/delta/epsilon";
    let (_, state, buf) = render(url, 16, 2);
    let visible_url = linked_text(&assert_destination(&buf, url));
    assert!(state.scroll > 0);
    assert_ne!(visible_url, url);
    assert!(url.ends_with(&visible_url));
}

#[test]
fn long_drafts_reuse_hyperlink_detection_across_cursor_redraws() {
    let text = "x".repeat(100_000);
    let (mut textarea, mut state, mut buf) = render(&text, 80, 2);
    let area = buf.area;

    let first_cache = {
        let cache = textarea.wrap_cache.borrow();
        let hyperlinks = cache.as_ref().unwrap().hyperlinks.get().unwrap();
        assert!(hyperlinks.hyperlinks.is_empty());
        hyperlinks as *const super::HyperlinkCache
    };

    textarea.set_cursor(text.len() - 1);
    StatefulWidgetRef::render_ref(&(&textarea), area, &mut buf, &mut state);

    let cache = textarea.wrap_cache.borrow();
    let second_cache = cache.as_ref().unwrap().hyperlinks.get().unwrap();
    assert!(std::ptr::eq(first_cache, second_cache));
}

#[test]
fn maximum_length_urls_render_without_osc8_annotations() {
    let prefix = "https://example.test/";
    let text = format!("{prefix}{}", "a".repeat(100_000));
    let (textarea, _, buf) = render(&text, 80, 2);

    assert_eq!(textarea.text(), text);
    assert_eq!(linked_cells(&buf), Vec::new());
    assert!(buf.content.iter().all(|cell| cell.symbol().len() == 1));
}

#[test]
fn many_urls_render_with_the_complete_destination() {
    let destination = "https://x.io";
    let text = format!("{destination} ").repeat(50_000);
    let (textarea, state, buf) = render(&text, 80, 2);

    assert!(state.scroll > 0);
    assert_destination(&buf, destination);
    assert_eq!(
        textarea
            .wrap_cache
            .borrow()
            .as_ref()
            .unwrap()
            .hyperlinks
            .get()
            .unwrap()
            .hyperlinks
            .len(),
        50_000
    );
}

#[test]
fn joined_emoji_preserve_complete_url_cell_ranges() {
    for url in ["https://example.test/path", "https://example.test/👩‍💻/path"] {
        for width in [64, 24, 16] {
            let (_, _, buf) = render(&format!("👩‍💻 {url} tail"), width, 6);
            let linked = assert_destination(&buf, url);
            assert_eq!(linked_text(&linked), url);
        }
    }
}

#[test]
fn unicode_whitespace_separates_url_destinations() {
    let first = "https://one.test/a";
    let second = "https://two.test/b";
    for separator in ['\u{2003}', '\u{a0}', '\u{2007}', '\u{202f}', '\u{2028}'] {
        for width in [48, 20] {
            let (_, _, buf) = render(&format!("{first}{separator}{second}"), width, 4);
            let linked = linked_cells(&buf);
            for destination in [first, second] {
                let cells = linked
                    .iter()
                    .filter(|(_, _, _, target)| target == destination)
                    .cloned()
                    .collect::<Vec<_>>();
                assert_eq!(linked_text(&cells), destination);
            }
            assert_eq!(linked.len(), first.len() + second.len());
        }
    }
}

#[test]
fn hyperlink_cache_is_invalidated_when_text_changes() {
    let first = "https://one.test/before";
    let second = "https://two.test/after";
    let (mut textarea, mut state, mut buf) = render(first, 40, 1);
    let area = buf.area;
    textarea.set_text_clearing_elements(second);
    assert!(textarea.wrap_cache.borrow().is_none());

    buf = Buffer::empty(area);
    StatefulWidgetRef::render_ref(&(&textarea), area, &mut buf, &mut state);
    assert_eq!(linked_text(&assert_destination(&buf, second)), second);
}

#[test]
fn distinct_urls_respect_punctuation_wide_prefixes_and_tabs() {
    let first = "https://one.test/a";
    let second = "https://two.test/b";
    let (_, _, buf) = render(&format!("界\t({first}),\n{second}!"), 48, 2);
    let linked = linked_cells(&buf);
    for (row, column, destination) in [(0, 4, first), (1, 0, second)] {
        let cells = linked
            .iter()
            .filter(|(_, cell_row, _, _)| *cell_row == row)
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(cells.first().map(|cell| cell.0), Some(column));
        assert!(cells.iter().all(|cell| cell.3 == destination));
        assert_eq!(linked_text(&cells), destination);
    }
}

#[test]
fn url_hyperlinks_preserve_existing_highlight_styles() {
    let url = "https://example.test/highlight";
    let mut textarea = TextArea::new();
    textarea.insert_str(url);
    let area = Rect::new(0, 0, 40, 1);
    let mut buf = Buffer::empty(area);
    let mut state = TextAreaState::default();
    let highlight = Style::default().fg(Color::Magenta);

    textarea.render_ref_styled_with_highlights(
        area,
        &mut buf,
        &mut state,
        Style::default(),
        &[(0..url.len(), highlight)],
    );

    let linked = assert_destination(&buf, url);
    assert_eq!(linked.len(), url.len());
    assert!(
        linked
            .iter()
            .all(|(column, row, _, _)| { buf[(*column, *row)].fg == Color::Magenta })
    );
}
