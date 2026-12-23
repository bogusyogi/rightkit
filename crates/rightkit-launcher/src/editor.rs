//! A plain multiline text editor over characters: soft wrapping, caret movement and editing.
//! The host draws the rows and decides where the text is kept.

/// One drawn row: (first character, end character, whether the row ends its line).
pub type Row = (usize, usize, bool);

pub struct Editor {
    pub text: Vec<char>,
    pub caret: usize,
    /// The first row in view; the host moves it while drawing.
    pub top: usize,
    max: usize,
    wrap: usize,
}

impl Editor {
    /// `text` with the caret at its end, holding at most `max` characters, `wrap` to a row.
    pub fn new(text: Vec<char>, max: usize, wrap: usize) -> Self {
        Self {
            caret: text.len(),
            text,
            top: 0,
            max,
            wrap: wrap.max(1),
        }
    }

    pub fn rows(&self) -> Vec<Row> {
        let text = &self.text;
        let mut rows = Vec::new();
        let mut start = 0;
        loop {
            let newline = text[start..]
                .iter()
                .position(|c| *c == '\n')
                .map(|at| start + at);
            let line_end = newline.unwrap_or(text.len());
            let mut from = start;
            loop {
                if line_end - from <= self.wrap {
                    rows.push((from, line_end, true));
                    break;
                }
                let window = from + self.wrap;
                let cut = text[from..window]
                    .iter()
                    .rposition(|c| *c == ' ')
                    .map(|at| from + at + 1)
                    .filter(|cut| *cut > from + self.wrap / 2)
                    .unwrap_or(window);
                rows.push((from, cut, false));
                from = cut;
            }
            match newline {
                Some(at) => start = at + 1,
                None => break,
            }
        }
        rows
    }

    pub fn caret_row(&self, rows: &[Row]) -> usize {
        rows.iter()
            .rposition(|row| row.0 <= self.caret)
            .unwrap_or(0)
    }

    fn row_limit(row: &Row) -> usize {
        if row.2 {
            row.1
        } else {
            row.1.saturating_sub(1).max(row.0)
        }
    }

    pub fn vertical(&mut self, delta: isize) {
        let rows = self.rows();
        let current = self.caret_row(&rows);
        let target = current as isize + delta;
        if target < 0 {
            self.caret = 0;
        } else if target as usize >= rows.len() {
            self.caret = self.text.len();
        } else {
            let column = self.caret - rows[current].0;
            let row = rows[target as usize];
            self.caret = (row.0 + column).min(Self::row_limit(&row));
        }
    }

    pub fn left(&mut self) {
        self.caret = self.caret.saturating_sub(1);
    }

    pub fn right(&mut self) {
        self.caret = (self.caret + 1).min(self.text.len());
    }

    /// To the row's start, or the text's when `whole`.
    pub fn home(&mut self, whole: bool) {
        let rows = self.rows();
        self.caret = if whole {
            0
        } else {
            rows[self.caret_row(&rows)].0
        };
    }

    /// To the row's end, or the text's when `whole`.
    pub fn end(&mut self, whole: bool) {
        let rows = self.rows();
        self.caret = if whole {
            self.text.len()
        } else {
            Self::row_limit(&rows[self.caret_row(&rows)])
        };
    }

    /// Inserts at the caret, dropping control characters other than newline. True when anything
    /// was added.
    pub fn insert(&mut self, text: &str) -> bool {
        let mut added = false;
        for c in text.chars() {
            if self.text.len() >= self.max {
                break;
            }
            if c == '\n' || (c >= ' ' && c != '\u{7f}') {
                self.text.insert(self.caret, c);
                self.caret += 1;
                added = true;
            }
        }
        added
    }

    pub fn backspace(&mut self, word: bool) -> bool {
        if self.caret == 0 {
            return false;
        }
        let mut start = self.caret - 1;
        if word {
            while start > 0 && self.text[start].is_whitespace() {
                start -= 1;
            }
            while start > 0 && !self.text[start - 1].is_whitespace() {
                start -= 1;
            }
        }
        self.text.drain(start..self.caret);
        self.caret = start;
        true
    }

    pub fn delete(&mut self) -> bool {
        if self.caret >= self.text.len() {
            return false;
        }
        self.text.remove(self.caret);
        true
    }

    pub fn blank(&self) -> bool {
        self.text.iter().all(|c| c.is_whitespace())
    }

    pub fn contents(&self) -> String {
        self.text.iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(text: &str, wrap: usize) -> Editor {
        Editor::new(text.chars().collect(), 64, wrap)
    }

    #[test]
    fn wraps_at_a_space_and_at_newlines() {
        assert_eq!(
            editor("abc def\ng", 5).rows(),
            vec![(0, 4, false), (4, 7, true), (8, 9, true)]
        );
    }

    #[test]
    fn a_word_goes_back_with_its_trailing_space() {
        let mut held = editor("one two ", 80);
        assert!(held.backspace(true));
        assert_eq!(held.contents(), "one ");
    }

    #[test]
    fn insert_stops_at_the_limit_and_drops_controls() {
        let mut held = Editor::new(Vec::new(), 3, 80);
        assert!(held.insert("a\u{7}bcd"));
        assert_eq!(held.contents(), "abc");
    }
}
