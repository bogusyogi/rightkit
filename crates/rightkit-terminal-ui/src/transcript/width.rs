//! Terminal display-width helpers and guards for fixed prefix columns.
//!
//! Several rendering paths reserve a fixed number of columns for bullets,
//! gutters, or labels before laying out content.  When the terminal is very
//! narrow, those reserved columns can consume the entire width, leaving zero
//! or negative space for content.
//!
//! The display-width helpers match Ratatui's terminal-cell semantics while retaining `usize`
//! precision for long lines. The guards centralise subtraction and enforce a strict-positive
//! contract: they return `Some(n)` where `n > 0`, or `None` when no usable
//! content width remains.  Callers treat `None` as "render prefix-only
//! fallback" rather than attempting wrapped rendering at zero width, which
//! would produce empty or unstable output.

use unicode_width::UnicodeWidthChar;
use unicode_width::UnicodeWidthStr;

/// Returns the display width Ratatui uses for terminal text without its `u16` limit.
pub(crate) fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
        + text
            .chars()
            .filter(|ch| matches!(ch, '\u{FF9E}' | '\u{FF9F}'))
            .count()
}

/// Returns a scalar's terminal width: like Ratatui, one cell more than `unicode-width` for a
/// halfwidth sound mark.
pub(crate) fn char_width(ch: char) -> usize {
    UnicodeWidthChar::width(ch).unwrap_or(0) + usize::from(matches!(ch, '\u{FF9E}' | '\u{FF9F}'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::line_truncation::line_width;
    use ratatui::text::Line;

    /// The cells ratatui draws decide: width sums and the cursor must agree with them.
    #[test]
    fn display_width_is_the_cells_ratatui_draws() {
        for text in ["ｶﾞﾊﾟ", "ｶﾞﾞ", "界ﾞ", "abc"] {
            let mut buffer =
                ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 40, 1));
            let style = ratatui::style::Style::default();
            let (end, _) = buffer.set_stringn(0, 0, text, 40, style);
            assert_eq!(usize::from(end), display_width(text), "{text}");
        }
    }
    #[test]
    fn display_width_matches_ratatui_halfwidth_sound_marks_without_overflow() {
        assert_eq!(display_width("ｶﾞﾊﾟ"), 6);
        assert_eq!(display_width("ｶﾞﾞ"), 5);
        assert_eq!(display_width("界ﾞ"), 4);
        assert_eq!(char_width('\u{FF9E}'), 2);
        assert_eq!(char_width('\u{FF9F}'), 2);

        let text = "a".repeat(65_536);
        assert_eq!(display_width(&text), 65_536);
        assert_eq!(line_width(&Line::from(text)), 65_536);
    }
}
