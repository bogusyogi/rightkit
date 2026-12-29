//! Display file completions while preserving the full path used for insertion.
//! Narrow rows retain the filename; fuzzy highlights refer to the displayed text.

use std::path::PathBuf;

use crate::composer::file_match::FileMatch;
use crate::composer::fuzzy_match::fuzzy_match;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::WidgetRef;

use super::popup_rows::GenericDisplayRow;
use super::popup_rows::MAX_POPUP_ROWS;
use super::popup_rows::render_rows_single_line;
use super::scroll_state::ScrollState;
use crate::composer::line_truncation::truncate_line_with_ellipsis_if_overflow;
use crate::composer::text_formatting::center_truncate_path;
use crate::composer::width::display_width;

/// Visual state for the file-search popup.
pub struct FileSearchPopup {
    /// Query corresponding to the `matches` currently shown.
    display_query: String,
    /// Latest query typed by the user. May differ from `display_query` when
    /// a search is still in-flight.
    pending_query: String,
    /// When `true` we are still waiting for results for `pending_query`.
    waiting: bool,
    /// Cached matches; paths relative to the search dir.
    matches: Vec<FileMatch>,
    /// Shared selection/scroll state.
    state: ScrollState,
}

impl Default for FileSearchPopup {
    fn default() -> Self {
        Self::new()
    }
}

impl FileSearchPopup {
    pub fn new() -> Self {
        Self {
            display_query: String::new(),
            pending_query: String::new(),
            waiting: true,
            matches: Vec::new(),
            state: ScrollState::new(),
        }
    }

    /// Update the query and reset state to *waiting*.
    pub fn set_query(&mut self, query: &str) {
        if query == self.pending_query {
            return;
        }

        self.pending_query.clear();
        self.pending_query.push_str(query);

        self.waiting = true; // waiting for new results
    }

    /// Put the popup into an "idle" state used for an empty query (just "@").
    /// Shows a hint instead of matches until the user types more characters.
    pub fn set_empty_prompt(&mut self) {
        self.display_query.clear();
        self.pending_query.clear();
        self.waiting = false;
        self.matches.clear();
        // Reset selection/scroll state when showing the empty prompt.
        self.state.reset();
    }

    /// Replace matches when a `FileSearchResult` arrives.
    /// Replace matches. Only applied when `query` matches `pending_query`.
    pub fn set_matches(&mut self, query: &str, matches: Vec<FileMatch>) {
        if query != self.pending_query {
            return; // stale
        }

        self.display_query = query.to_string();
        self.matches = matches.into_iter().take(MAX_POPUP_ROWS).collect();
        self.waiting = false;
        let len = self.matches.len();
        self.state.clamp_selection(len);
        self.state.ensure_visible(len, len.min(MAX_POPUP_ROWS));
    }

    /// Move selection cursor up.
    pub fn move_up(&mut self) {
        let len = self.matches.len();
        self.state.move_up_wrap(len);
        self.state.ensure_visible(len, len.min(MAX_POPUP_ROWS));
    }

    /// Move selection cursor down.
    pub fn move_down(&mut self) {
        let len = self.matches.len();
        self.state.move_down_wrap(len);
        self.state.ensure_visible(len, len.min(MAX_POPUP_ROWS));
    }

    pub fn selected_match(&self) -> Option<&PathBuf> {
        self.state
            .selected_idx
            .and_then(|idx| self.matches.get(idx))
            .map(|file_match| &file_match.path)
    }

    pub fn calculate_required_height(&self) -> u16 {
        // Row count depends on whether we already have matches. If no matches
        // yet (e.g. initial search or query with no results) reserve a single
        // row so the popup is still visible. When matches are present we show
        // up to MAX_RESULTS regardless of the waiting flag so the list
        // remains stable while a newer search is in-flight.

        self.matches.len().clamp(/*min*/ 1, MAX_POPUP_ROWS) as u16 + 2
    }
}

impl WidgetRef for &FileSearchPopup {
    fn render_ref(&self, area: Rect, buf: &mut Buffer) {
        // Convert matches to GenericDisplayRow, translating indices to usize at the UI boundary.
        let rows_all: Vec<GenericDisplayRow> = if self.matches.is_empty() {
            Vec::new()
        } else {
            self.matches
                .iter()
                .enumerate()
                .map(|(idx, m)| {
                    let path = m.path.to_string_lossy();
                    let width = usize::from(area.width.saturating_sub(/*rhs*/ 2));
                    let name = if display_width(&path) <= width {
                        path.to_string()
                    } else {
                        let filename = m
                            .path
                            .file_name()
                            .unwrap_or(m.path.as_os_str())
                            .to_string_lossy();
                        let filename_width = display_width(&filename);
                        if let Some(parent) = m.path.parent()
                            && filename_width + 2 <= width
                        {
                            let parent = truncate_line_with_ellipsis_if_overflow(
                                Line::from(parent.to_string_lossy().into_owned()),
                                width - filename_width - 1,
                            );
                            format!("{parent}{}{filename}", std::path::MAIN_SEPARATOR)
                        } else {
                            center_truncate_path(&filename, width)
                        }
                    };
                    let match_indices = if name == path {
                        m.indices
                            .as_ref()
                            .map(|indices| indices.iter().map(|&index| index as usize).collect())
                    } else {
                        fuzzy_match(&name, &self.display_query).map(|(indices, _)| indices)
                    };
                    GenericDisplayRow {
                        category_tag: None,
                        selection_style: Some(super::popup_rows::selection_style()),
                        name,
                        name_prefix_spans: vec![
                            if self.state.selected_idx == Some(idx) {
                                "› "
                            } else {
                                "  "
                            }
                            .into(),
                        ],
                        match_indices,
                        display_shortcut: None,
                        description: None,
                        is_disabled: false,
                        disabled_reason: None,
                    }
                })
                .collect()
        };

        let empty_message = if self.waiting {
            "  loading..."
        } else {
            "  no matches"
        };

        render_rows_single_line(
            area,
            buf,
            &rows_all,
            &self.state,
            MAX_POPUP_ROWS,
            empty_message,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::file_match::MatchType;

    fn file_match(index: usize) -> FileMatch {
        FileMatch {
            score: index as u32,
            path: PathBuf::from(format!("src/file_{index:02}.rs")),
            match_type: MatchType::File,
            root: PathBuf::from("/tmp/repo"),
            indices: None,
        }
    }

    #[test]
    fn set_matches_keeps_only_the_first_page_of_results() {
        let mut popup = FileSearchPopup::new();
        popup.set_query("file");
        popup.set_matches("file", (0..(MAX_POPUP_ROWS + 2)).map(file_match).collect());

        assert_eq!(
            popup.matches,
            (0..MAX_POPUP_ROWS).map(file_match).collect::<Vec<_>>()
        );
        assert_eq!(popup.calculate_required_height(), MAX_POPUP_ROWS as u16 + 2);
    }
}
