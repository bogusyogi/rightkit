//! Search of a saved storage scan by name: the matching over the scan's name rows (`scan::NameIndex`)
//! or, when a scan kept no name rows, over the rows of its folder view (`folder_index::Index`).
//! Moved out of Pulse's `scanner.rs` (bogusyogi/pulse#643). Which source answers first (a whole-disk
//! index, Windows Search), the row type a host serialises and its wording stay the host's.

use std::path::PathBuf;

use serde::Deserialize;

use crate::folder_index::{Index, contains_ci, extension_is};
use crate::scan::NameIndex;

/// Results when the caller names no limit.
pub const DEFAULT_LIMIT: usize = 100;
/// Most results a search returns.
pub const MAX_LIMIT: usize = 1000;
/// With a size bound, a ranked source is asked for this many times `limit` ...
const FETCH_FACTOR: usize = 8;
/// ... and never for more than this many.
const FETCH_CAP: usize = 8000;

/// A range of modified times in Unix seconds: `since` is the earliest kept (inclusive),
/// `before` the first left out. An item with no known time is never kept.
#[derive(Deserialize, Clone, Copy, Default, Debug)]
pub struct Changed {
    #[serde(default)]
    pub since: Option<u64>,
    #[serde(default)]
    pub before: Option<u64>,
}

impl Changed {
    /// A caller's raw `changed` argument: absent and `null` both mean no bound.
    pub fn from_value(value: Option<serde_json::Value>) -> Result<Option<Changed>, String> {
        value
            .filter(|value| !value.is_null())
            .map(serde_json::from_value)
            .transpose()
            .map_err(|e| format!("bad argument `changed`: {e}"))
    }

    pub fn contains(self, modified: u64) -> bool {
        self.since.is_none_or(|since| modified >= since)
            && self.before.is_none_or(|before| modified < before)
    }
}

/// One match: a file or folder of the saved scan.
#[derive(Clone, Debug)]
pub struct Hit {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub bytes: u64,
    /// Modified time in Unix seconds (a folder's: the newest below it); 0 when unknown.
    pub modified: u64,
}

/// What a search found in a saved scan: the hits, and how many matches the `changed`
/// bound left out for having no date.
#[derive(Debug, Default)]
pub struct Found {
    pub hits: Vec<Hit>,
    pub undated: usize,
}

/// A normalised search: the lower-cased query, the extensions without dot or case, the
/// clamped limit and the bounds.
#[derive(Clone, Debug)]
pub struct Search {
    pub needle: String,
    pub exts: Vec<String>,
    pub limit: usize,
    pub min_bytes: Option<u64>,
    pub changed: Option<Changed>,
}

impl Search {
    /// `limit` defaults to 100 and is clamped to 1..=1000. The query is trimmed and lower-cased;
    /// extensions (for example `["pdf", ".MOV"]`) are trimmed, lose their leading dots, are
    /// lower-cased, and empty ones are dropped.
    pub fn new(
        query: &str,
        limit: Option<usize>,
        extensions: Option<Vec<String>>,
        min_bytes: Option<u64>,
        changed: Option<Changed>,
    ) -> Search {
        Search {
            needle: query.trim().to_lowercase(),
            exts: extensions
                .unwrap_or_default()
                .iter()
                .map(|ext| ext.trim().trim_start_matches('.').to_lowercase())
                .filter(|ext| !ext.is_empty())
                .collect(),
            limit: limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT),
            min_bytes,
            changed,
        }
    }

    /// No query and no extensions: nothing is asked for.
    pub fn is_empty(&self) -> bool {
        self.needle.is_empty() && self.exts.is_empty()
    }

    /// How many hits a source that ranks before the size bound is applied should be asked for:
    /// `limit`, or with a size bound eight times that (at most 8000), so the result fills to
    /// `limit` whenever enough matches are in that window.
    pub fn fetch(&self) -> usize {
        if self.min_bytes.is_some() {
            self.limit.saturating_mul(FETCH_FACTOR).min(FETCH_CAP)
        } else {
            self.limit
        }
    }

    /// Matches over every name the scan kept, largest first. `min_bytes` keeps only items larger
    /// than it. `changed` keeps only items modified in that range; the matches it leaves out for
    /// having no date are counted in `Found::undated`.
    pub fn in_names(&self, names: &NameIndex) -> Found {
        let (needle, exts, limit) = (&self.needle, &self.exts, self.limit);
        let mut undated = 0usize;
        let mut hits: Vec<(u64, usize)> = Vec::new();
        // Row 0 is the scanned folder itself, not a match.
        for row in 1..names.rows() {
            if !names.is_live(row) || names.is_other(row) {
                continue;
            }
            if self.min_bytes.is_some_and(|min| names.size(row) <= min) {
                continue;
            }
            let name = names.name(row);
            if !exts.is_empty()
                && (names.is_dir(row) || !exts.iter().any(|ext| extension_is(name, ext)))
            {
                continue;
            }
            if !needle.is_empty() && !contains_ci(name, needle) {
                continue;
            }
            // Checked last, so the undated count is of real matches only.
            if let Some(bound) = self.changed {
                let modified = names.modified(row);
                if modified == 0 {
                    undated += 1;
                    continue;
                }
                if !bound.contains(modified) {
                    continue;
                }
            }
            hits.push((names.size(row), row));
        }
        let by_size = |a: &(u64, usize), b: &(u64, usize)| b.0.cmp(&a.0).then(a.1.cmp(&b.1));
        if hits.len() > limit {
            hits.select_nth_unstable_by(limit - 1, by_size);
            hits.truncate(limit);
        }
        hits.sort_unstable_by(by_size);
        let hits = hits
            .into_iter()
            .filter_map(|(bytes, row)| {
                Some(Hit {
                    path: names.path_of(row)?,
                    name: names.name(row).to_string(),
                    is_dir: names.is_dir(row),
                    bytes,
                    modified: names.modified(row),
                })
            })
            .collect();
        Found { hits, undated }
    }

    /// Matches among the rows of the folder view only (used when no name rows exist). Needs a
    /// query: with none, nothing. Extensions, `changed` and the undated count work as in
    /// `in_names`.
    pub fn in_folders(&self, index: &Index) -> Found {
        if self.needle.is_empty() {
            return Found::default();
        }
        let mut undated = 0usize;
        let mut found: Vec<Hit> = Vec::new();
        for (parent, node) in &index.nodes {
            for item in node
                .items
                .iter()
                .filter(|i| !i.summary && self.min_bytes.is_none_or(|min| i.bytes > min))
            {
                if !self.exts.is_empty()
                    && (item.is_dir || !self.exts.iter().any(|ext| extension_is(&item.name, ext)))
                {
                    continue;
                }
                if item.name.to_lowercase().contains(&self.needle) {
                    if let Some(bound) = self.changed {
                        if item.modified == 0 {
                            undated += 1;
                            continue;
                        }
                        if !bound.contains(item.modified) {
                            continue;
                        }
                    }
                    found.push(Hit {
                        path: parent.join(&*item.name),
                        name: item.name.to_string(),
                        is_dir: item.is_dir,
                        bytes: item.bytes,
                        modified: item.modified,
                    });
                }
            }
        }
        found.sort_by_key(|a| std::cmp::Reverse(a.bytes));
        found.truncate(self.limit);
        Found {
            hits: found,
            undated,
        }
    }
}

#[cfg(test)]
mod changed_argument_tests {
    use super::Changed;
    use serde_json::{Value, json};

    #[test]
    fn a_raw_changed_argument_is_absent_bounded_or_refused() {
        assert!(Changed::from_value(None).unwrap().is_none());
        assert!(Changed::from_value(Some(Value::Null)).unwrap().is_none());
        let bound = Changed::from_value(Some(json!({ "since": 5 })))
            .unwrap()
            .unwrap();
        assert!(bound.contains(5) && !bound.contains(4));
        let refused = Changed::from_value(Some(json!(1))).unwrap_err();
        assert!(refused.starts_with("bad argument `changed`: "), "{refused}");
    }
}

#[cfg(test)]
mod folder_view_tests {
    use super::Search;
    use crate::folder_index::{Index, Item, Node};

    #[test]
    fn the_folder_view_keeps_the_extensions_asked() {
        let item = |name: &str| Item {
            name: name.into(),
            is_dir: false,
            bytes: 1,
            summary: false,
            modified: 0,
        };
        let node = Node {
            total: 2,
            dirs: 0,
            kept: 2,
            children: 2,
            items: vec![item("report.pdf"), item("report.txt")],
            newest: 0,
        };
        let index = Index {
            root: "/r".into(),
            root_label: String::new(),
            scanned_at: 0,
            from_snapshot: false,
            incomplete: false,
            needs_access: false,
            unread: 0,
            limited: false,
            has_dates: false,
            nodes: [("/r".into(), node)].into(),
        };
        let found =
            Search::new("report", None, Some(vec!["pdf".into()]), None, None).in_folders(&index);
        let names: Vec<_> = found.hits.iter().map(|hit| hit.name.as_str()).collect();
        assert_eq!(names, ["report.pdf"]);
    }
}
