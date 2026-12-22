//! Search over the non-secret view of items (`ItemSummary`). Pure functions over a slice of
//! summaries, so the CLI and the browser client rank the same items the same way. Nothing here
//! reads a secret.

use std::cmp::Ordering;

use serde::Deserialize;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

use crate::origin::Origin;
use crate::vault::{ItemKind, ItemSummary};

/// The most hits `search` returns when a query leaves `limit` at its default.
pub const DEFAULT_LIMIT: usize = 200;
/// The most hits `search` returns, whatever `limit` asks for.
pub const MAX_LIMIT: usize = 10_000;

// Score bands, best first. Every band of a field sits above every band of the fields after it.
const TITLE_PREFIX: u32 = 1000;
const TITLE_START: u32 = 900;
const TITLE_WITHIN: u32 = 800;
const USERNAME_START: u32 = 700;
const USERNAME_WITHIN: u32 = 650;
const HOST_START: u32 = 600;
const HOST_WITHIN: u32 = 550;
const TAG_START: u32 = 500;
const TAG_WITHIN: u32 = 450;
const FOLDER_START: u32 = 400;
const FOLDER_WITHIN: u32 = 350;
const VALUE_START: u32 = 300;
const VALUE_WITHIN: u32 = 250;
/// A word no field holds exactly, but one edit away from a word of a field.
const FUZZY: u32 = 100;
/// The shortest word that may match with one edit.
const FUZZY_MIN_CHARS: usize = 4;

/// What to find and how to order it. Every field has a default, so `{}` lists the whole vault.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Query {
    /// Words that must all be found. Empty lists every item that passes the filters.
    pub text: String,
    /// Keep only items of these kinds. Empty keeps every kind.
    pub kinds: Vec<ItemKind>,
    /// Keep only items in this collection id.
    pub collection: Option<String>,
    /// Keep items filed in this folder or below it: `Work` keeps `Work/Projects`.
    pub folder: Option<String>,
    /// Every tag must be on the item. Compared folded.
    pub tags: Vec<String>,
    /// Keep only favorites.
    pub favorites_only: bool,
    /// Keep items whose template is one of these. Empty keeps every template.
    pub templates: Vec<String>,
    /// The order of the hits.
    pub sort: Sort,
    /// Most hits to return, capped at `MAX_LIMIT`.
    pub limit: usize,
}

impl Default for Query {
    fn default() -> Self {
        Query {
            text: String::new(),
            kinds: Vec::new(),
            collection: None,
            folder: None,
            tags: Vec::new(),
            favorites_only: false,
            templates: Vec::new(),
            sort: Sort::default(),
            limit: DEFAULT_LIMIT,
        }
    }
}

/// The order of the hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    /// Best match first. Equal scores, and an empty text, fall back to title order.
    #[default]
    Relevance,
    /// Folded title, digit runs in natural order, then item id.
    Title,
    /// Most recently updated first, then title order.
    Updated,
    /// Most revised first, then title order.
    Revision,
}

/// One matching item: its position in the slice searched, and its score (0 when the text is empty).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub index: usize,
    pub score: u32,
}

/// Folds text for comparison: NFKD, combining marks dropped, lowercase. The letters NFKD leaves
/// alone (sharp s, o-slash, the ae ligature, l-stroke, dotless i) become plain letters.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.nfkd() {
        if is_combining_mark(c) {
            continue;
        }
        for lower in c.to_lowercase() {
            match lower {
                'ß' => out.push_str("ss"),
                'æ' => out.push_str("ae"),
                'ø' => out.push('o'),
                'ł' => out.push('l'),
                'ı' => out.push('i'),
                other => out.push(other),
            }
        }
    }
    out
}

/// The hits for `query` over `items`, ordered by `query.sort`. An item must pass every filter
/// and contain every word of the text. The slice is only read. `limit` is capped at `MAX_LIMIT`.
pub fn search(items: &[ItemSummary], query: &Query) -> Vec<Hit> {
    let words: Vec<String> = tokens(&fold(&query.text)).map(str::to_string).collect();
    let filter = Filter::new(query);
    let mut ranked: Vec<Ranked<'_>> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if !filter.admits(query, item) {
            continue;
        }
        let hay = Haystack::of(item);
        let Some(score) = score_of(&hay, &words) else {
            continue;
        };
        ranked.push(Ranked {
            index,
            score,
            title: (natural_key(&hay.title), hay.title),
            id: item.id.as_str(),
            updated_at: item.updated_at,
            revision: item.revision,
        });
    }
    ranked.sort_by(|a, b| order(query.sort, a, b));
    ranked.truncate(query.limit.min(MAX_LIMIT));
    ranked
        .into_iter()
        .map(|r| Hit {
            index: r.index,
            score: r.score,
        })
        .collect()
}

/// A folded value with its surrounding spaces removed.
fn key(text: &str) -> String {
    fold(text).trim().to_string()
}

/// A folded folder path without surrounding spaces or slashes.
fn folder_key(text: &str) -> String {
    fold(text)
        .trim_matches(|c: char| c == '/' || c.is_whitespace())
        .to_string()
}

/// The words of a folded text: runs of letters and digits.
fn tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
}

/// The folded, searchable parts of one item. An `ItemSummary` holds no secret values, so no
/// secret is here.
struct Haystack {
    title: String,
    username: String,
    hosts: Vec<String>,
    tags: Vec<String>,
    folder: String,
    values: Vec<String>,
}

impl Haystack {
    fn of(item: &ItemSummary) -> Haystack {
        Haystack {
            title: fold(&item.title),
            username: item.username.as_deref().map(fold).unwrap_or_default(),
            hosts: item
                .origins
                .iter()
                .filter_map(|o| Origin::parse(o).ok())
                .map(|o| fold(o.host()))
                .collect(),
            tags: item.meta.tags.iter().map(|t| fold(t.as_str())).collect(),
            folder: item
                .meta
                .folder
                .as_deref()
                .map(folder_key)
                .unwrap_or_default(),
            values: item.fields.values().map(|v| fold(v.as_str())).collect(),
        }
    }

    /// True when some word of a field is one edit away from `word`.
    fn near(&self, word: &str) -> bool {
        let word: Vec<char> = word.chars().collect();
        [self.title.as_str(), self.username.as_str(), self.folder.as_str()]
            .into_iter()
            .chain(
                self.hosts
                    .iter()
                    .chain(&self.tags)
                    .chain(&self.values)
                    .map(String::as_str),
            )
            .flat_map(|text| tokens(text))
            .any(|token| {
                let token: Vec<char> = token.chars().collect();
                one_edit(&word, &token)
            })
    }
}

/// The band a word earns in one field: `start` when the word begins a word of the field,
/// `inside` when it occurs elsewhere in it, 0 when it does not occur.
fn within(field: &str, word: &str, start: u32, inside: u32) -> u32 {
    if tokens(field).any(|t| t.starts_with(word)) {
        start
    } else if field.contains(word) {
        inside
    } else {
        0
    }
}

/// The best band a word earns in any field of the item, or the fuzzy band when only a
/// one-edit match exists.
fn word_score(word: &str, hay: &Haystack) -> u32 {
    let mut best = if hay.title.starts_with(word) {
        TITLE_PREFIX
    } else {
        within(&hay.title, word, TITLE_START, TITLE_WITHIN)
    };
    best = best.max(within(&hay.username, word, USERNAME_START, USERNAME_WITHIN));
    for host in &hay.hosts {
        best = best.max(within(host, word, HOST_START, HOST_WITHIN));
    }
    for tag in &hay.tags {
        best = best.max(within(tag, word, TAG_START, TAG_WITHIN));
    }
    best = best.max(within(&hay.folder, word, FOLDER_START, FOLDER_WITHIN));
    for value in &hay.values {
        best = best.max(within(value, word, VALUE_START, VALUE_WITHIN));
    }
    if best == 0 && is_fuzzy_word(word) && hay.near(word) {
        FUZZY
    } else {
        best
    }
}

/// A word of at least `FUZZY_MIN_CHARS` letters, the only kind that may match with one edit.
fn is_fuzzy_word(word: &str) -> bool {
    word.chars().count() >= FUZZY_MIN_CHARS && word.chars().all(char::is_alphabetic)
}

/// The sum of each word's band, or `None` when any word is found nowhere in the item.
fn score_of(hay: &Haystack, words: &[String]) -> Option<u32> {
    words.iter().try_fold(0u32, |total, word| {
        let band = word_score(word, hay);
        (band > 0).then(|| total.saturating_add(band))
    })
}

/// True when `a` and `b` differ by one insertion, deletion or substitution.
fn one_edit(a: &[char], b: &[char]) -> bool {
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let shared = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    match a.len().cmp(&b.len()) {
        Ordering::Equal => a.get(shared + 1..) == b.get(shared + 1..),
        Ordering::Greater => a.get(shared + 1..) == b.get(shared..),
        Ordering::Less => a.get(shared..) == b.get(shared + 1..),
    }
}

/// The filters of a query, with its folder, tags and templates folded once.
struct Filter {
    folder: Option<String>,
    tags: Vec<String>,
    templates: Vec<String>,
}

impl Filter {
    fn new(query: &Query) -> Filter {
        Filter {
            folder: query
                .folder
                .as_deref()
                .map(folder_key)
                .filter(|f| !f.is_empty()),
            tags: folded_nonempty(&query.tags),
            templates: folded_nonempty(&query.templates),
        }
    }

    fn admits(&self, query: &Query, item: &ItemSummary) -> bool {
        if !query.kinds.is_empty() && !query.kinds.contains(&item.kind) {
            return false;
        }
        if query
            .collection
            .as_deref()
            .is_some_and(|c| c != item.collection.as_str())
        {
            return false;
        }
        if query.favorites_only && !item.meta.favorite {
            return false;
        }
        if let Some(folder) = &self.folder {
            let held = folder_key(item.meta.folder.as_deref().unwrap_or(""));
            let below = held
                .strip_prefix(folder.as_str())
                .is_some_and(|rest| rest.starts_with('/'));
            if held != *folder && !below {
                return false;
            }
        }
        if !self.tags.is_empty() {
            let held: Vec<String> = item.meta.tags.iter().map(|t| key(t)).collect();
            if !self.tags.iter().all(|t| held.contains(t)) {
                return false;
            }
        }
        if !self.templates.is_empty() {
            let template = item.meta.template.as_deref().map(key);
            if !template.is_some_and(|t| self.templates.contains(&t)) {
                return false;
            }
        }
        true
    }
}

fn folded_nonempty(values: &[String]) -> Vec<String> {
    values
        .iter()
        .map(|v| key(v))
        .filter(|v| !v.is_empty())
        .collect()
}

/// One run of a title in its natural sort key: a digit run (leading zeros dropped, so the
/// shorter run is the smaller number) or one other character.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Number(usize, String),
    Char(char),
}

/// The natural sort key of a folded title: digit runs compare by value, the rest by character.
fn natural_key(folded: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut run = String::new();
    for c in folded.chars() {
        if c.is_ascii_digit() {
            run.push(c);
            continue;
        }
        if !run.is_empty() {
            parts.push(number(&run));
            run.clear();
        }
        parts.push(Part::Char(c));
    }
    if !run.is_empty() {
        parts.push(number(&run));
    }
    parts
}

fn number(run: &str) -> Part {
    let digits = run.trim_start_matches('0');
    Part::Number(digits.len(), digits.to_string())
}

/// A candidate hit with what the sorts need.
struct Ranked<'a> {
    index: usize,
    score: u32,
    /// The natural key of the folded title, then the folded title itself so equal keys never tie.
    title: (Vec<Part>, String),
    id: &'a str,
    updated_at: u64,
    revision: u64,
}

fn order(sort: Sort, a: &Ranked<'_>, b: &Ranked<'_>) -> Ordering {
    let by_title = || a.title.cmp(&b.title).then_with(|| a.id.cmp(b.id));
    match sort {
        Sort::Relevance => b.score.cmp(&a.score).then_with(by_title),
        Sort::Title => by_title(),
        Sort::Updated => b.updated_at.cmp(&a.updated_at).then_with(by_title),
        Sort::Revision => b.revision.cmp(&a.revision).then_with(by_title),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{Error, Result};
    use crate::vault::ItemMeta;
    use std::collections::BTreeMap;
    use std::time::Instant;

    fn item(id: &str, title: &str) -> ItemSummary {
        ItemSummary {
            id: id.to_string(),
            collection: "col_home".to_string(),
            kind: ItemKind::Login,
            title: title.to_string(),
            username: None,
            origins: Vec::new(),
            fields: BTreeMap::new(),
            secret_fields: Vec::new(),
            meta: ItemMeta::default(),
            revision: 1,
            updated_at: 100,
        }
    }

    fn text(words: &str) -> Query {
        Query {
            text: words.to_string(),
            ..Query::default()
        }
    }

    fn ids(items: &[ItemSummary], hits: &[Hit]) -> Result<Vec<String>> {
        hits.iter()
            .map(|h| {
                items
                    .get(h.index)
                    .map(|i| i.id.clone())
                    .ok_or(Error::Unknown("hit"))
            })
            .collect()
    }

    fn search_text(items: &[ItemSummary], words: &str) -> Result<Vec<String>> {
        ids(items, &search(items, &text(words)))
    }

    #[test]
    fn fold_spells_the_letters_nfkd_leaves_alone() -> Result<()> {
        assert_eq!(fold("Crème Brûlée"), "creme brulee");
        assert_eq!(fold("Straße ẞ"), "strasse ss");
        assert_eq!(fold("ØRESUND Ærø Łódź ı"), "oresund aero lodz i");
        assert_eq!(fold("İstanbul"), "istanbul");
        assert_eq!(fold("ＡＢＣ ﬁ"), "abc fi");
        Ok(())
    }

    #[test]
    fn accents_match_plain_and_accented_words() -> Result<()> {
        let items = vec![item("a", "Café Crème")];
        assert_eq!(search_text(&items, "cafe")?, vec!["a"]);
        assert_eq!(search_text(&items, "CRÈME")?, vec!["a"]);
        assert_eq!(search_text(&items, "café")?, vec!["a"]);
        assert!(search_text(&items, "cafeteria")?.is_empty());
        Ok(())
    }

    #[test]
    fn title_prefix_outranks_word_start_outranks_substring() -> Result<()> {
        let items = vec![
            item("a", "Digital Wallet"),
            item("b", "My GitHub"),
            item("c", "GitLab"),
        ];
        let hits = search(&items, &text("git"));
        assert_eq!(ids(&items, &hits)?, vec!["c", "b", "a"]);
        assert_eq!(hits.first().map(|h| h.score), Some(TITLE_PREFIX));
        assert_eq!(hits.get(1).map(|h| h.score), Some(TITLE_START));
        assert_eq!(hits.get(2).map(|h| h.score), Some(TITLE_WITHIN));
        Ok(())
    }

    #[test]
    fn every_word_must_be_found() -> Result<()> {
        let mut login = item("a", "GitHub");
        login.username = Some("ada".to_string());
        let items = vec![login];
        assert_eq!(search_text(&items, "github ada")?, vec!["a"]);
        assert!(search_text(&items, "github bob")?.is_empty());
        Ok(())
    }

    #[test]
    fn username_outranks_a_field_value() -> Result<()> {
        let mut note = item("a", "Notes");
        note.fields
            .insert("contact".to_string(), "ada lovelace".to_string());
        let mut account = item("b", "Mail");
        account.username = Some("ada".to_string());
        let items = vec![note, account];
        assert_eq!(search_text(&items, "ada")?, vec!["b", "a"]);
        Ok(())
    }

    #[test]
    fn host_tag_and_folder_words_are_searched() -> Result<()> {
        let mut site = item("a", "Login");
        site.origins = vec!["https://github.com".to_string()];
        let mut tagged = item("b", "Trip");
        tagged.meta.tags = vec!["Travel".to_string()];
        let mut filed = item("c", "Plan");
        filed.meta.folder = Some("Work/Projects".to_string());
        let items = vec![site, tagged, filed];
        let hits = search(&items, &text("github"));
        assert_eq!(hits.first().map(|h| h.score), Some(HOST_START));
        let tag_hits = search(&items, &text("travel"));
        assert_eq!(tag_hits.first().map(|h| h.score), Some(TAG_START));
        assert_eq!(search_text(&items, "travel")?, vec!["b"]);
        assert_eq!(search_text(&items, "projects")?, vec!["c"]);
        Ok(())
    }

    #[test]
    fn one_edit_matches_only_words_of_four_letters_or_more() -> Result<()> {
        let items = vec![item("a", "GitHub"), item("b", "Cats"), item("c", "Cat")];
        assert_eq!(search_text(&items, "githb")?, vec!["a"]);
        assert_eq!(search_text(&items, "cets")?, vec!["b"]);
        assert!(search_text(&items, "bat")?.is_empty());
        assert!(search_text(&items, "gatexyz")?.is_empty());
        let numbered = vec![item("d", "Room 4241")];
        assert!(search_text(&numbered, "4242")?.is_empty());
        Ok(())
    }

    #[test]
    fn a_folder_filter_keeps_the_folder_and_what_is_below_it() -> Result<()> {
        let mut projects = item("a", "Roadmap");
        projects.meta.folder = Some("Work/Projects".to_string());
        let mut working = item("b", "Shifts");
        working.meta.folder = Some("Working".to_string());
        let loose = item("c", "Loose");
        let items = vec![projects, working, loose];
        let in_folder = |folder: &str| -> Result<Vec<String>> {
            let query = Query {
                folder: Some(folder.to_string()),
                ..Query::default()
            };
            ids(&items, &search(&items, &query))
        };
        assert_eq!(in_folder("Work")?, vec!["a"]);
        assert_eq!(in_folder("work/projects/")?, vec!["a"]);
        assert_eq!(in_folder("Working")?, vec!["b"]);
        assert!(in_folder("Wor")?.is_empty());
        Ok(())
    }

    #[test]
    fn every_tag_must_be_on_the_item() -> Result<()> {
        let mut both = item("a", "One");
        both.meta.tags = vec!["Travel".to_string(), "Bank".to_string()];
        let mut one = item("b", "Two");
        one.meta.tags = vec!["travel".to_string()];
        let items = vec![both, one];
        let with_tags = |tags: &[&str]| -> Result<Vec<String>> {
            let query = Query {
                tags: tags.iter().map(|t| t.to_string()).collect(),
                ..Query::default()
            };
            ids(&items, &search(&items, &query))
        };
        assert_eq!(with_tags(&["travel", "bank"])?, vec!["a"]);
        assert_eq!(with_tags(&["TRAVEL"])?, vec!["a", "b"]);
        assert!(with_tags(&["bank", "gym"])?.is_empty());
        Ok(())
    }

    #[test]
    fn kind_collection_favorite_and_template_filters_combine() -> Result<()> {
        let mut a = item("a", "Home login");
        a.meta.favorite = true;
        let mut b = item("b", "Bank");
        b.kind = ItemKind::Card;
        b.collection = "col_work".to_string();
        b.meta.template = Some("bank_account".to_string());
        let mut c = item("c", "Work login");
        c.collection = "col_work".to_string();
        let items = vec![a, b, c];
        let run = |query: Query| -> Result<Vec<String>> { ids(&items, &search(&items, &query)) };
        assert_eq!(
            run(Query {
                kinds: vec![ItemKind::Card],
                ..Query::default()
            })?,
            vec!["b"]
        );
        assert_eq!(
            run(Query {
                collection: Some("col_work".to_string()),
                ..Query::default()
            })?,
            vec!["b", "c"]
        );
        assert_eq!(
            run(Query {
                favorites_only: true,
                ..Query::default()
            })?,
            vec!["a"]
        );
        assert_eq!(
            run(Query {
                templates: vec!["bank_account".to_string()],
                ..Query::default()
            })?,
            vec!["b"]
        );
        assert_eq!(
            run(Query {
                collection: Some("col_work".to_string()),
                kinds: vec![ItemKind::Login],
                ..Query::default()
            })?,
            vec!["c"]
        );
        Ok(())
    }

    #[test]
    fn title_sort_is_folded_natural_then_id() -> Result<()> {
        let items = vec![
            item("z1", "Item 10"),
            item("y2", "item 2"),
            item("x3", "Item 1"),
            item("w4", "Item 2"),
        ];
        let query = Query {
            sort: Sort::Title,
            ..Query::default()
        };
        assert_eq!(
            ids(&items, &search(&items, &query))?,
            vec!["x3", "w4", "y2", "z1"]
        );
        Ok(())
    }

    #[test]
    fn updated_and_revision_sorts_put_the_newest_first() -> Result<()> {
        let mut a = item("a", "A");
        a.updated_at = 5;
        a.revision = 2;
        let mut b = item("b", "B");
        b.updated_at = 9;
        b.revision = 1;
        let mut c = item("c", "C");
        c.updated_at = 9;
        c.revision = 3;
        let items = vec![a, b, c];
        let sorted = |sort: Sort| -> Result<Vec<String>> {
            let query = Query {
                sort,
                ..Query::default()
            };
            ids(&items, &search(&items, &query))
        };
        assert_eq!(sorted(Sort::Updated)?, vec!["b", "c", "a"]);
        assert_eq!(sorted(Sort::Revision)?, vec!["c", "a", "b"]);
        Ok(())
    }

    #[test]
    fn empty_text_lists_everything_in_title_order() -> Result<()> {
        let items = vec![item("a", "bravo"), item("b", "Alpha"), item("c", "charlie")];
        for words in ["", "   ", "--"] {
            let hits = search(&items, &text(words));
            assert_eq!(ids(&items, &hits)?, vec!["b", "a", "c"]);
            assert!(hits.iter().all(|h| h.score == 0));
        }
        Ok(())
    }

    #[test]
    fn the_limit_defaults_to_200_and_zero_returns_nothing() -> Result<()> {
        let items: Vec<ItemSummary> = (0..250)
            .map(|i| item(&format!("i{i:03}"), &format!("Entry {i:03}")))
            .collect();
        assert_eq!(search(&items, &Query::default()).len(), DEFAULT_LIMIT);
        let none = Query {
            limit: 0,
            ..Query::default()
        };
        assert!(search(&items, &none).is_empty());
        Ok(())
    }

    #[test]
    fn the_limit_is_capped_at_ten_thousand() -> Result<()> {
        let items: Vec<ItemSummary> = (0..=MAX_LIMIT)
            .map(|i| item(&format!("i{i}"), "Entry"))
            .collect();
        let query = Query {
            limit: usize::MAX,
            ..Query::default()
        };
        assert_eq!(search(&items, &query).len(), MAX_LIMIT);
        Ok(())
    }

    #[test]
    fn a_query_reads_with_defaults_and_refuses_unknown_fields() -> Result<()> {
        let parsed = |json: &str| {
            serde_json::from_str::<Query>(json).map_err(|_| Error::Format("query"))
        };
        assert_eq!(parsed("{}")?, Query::default());
        let query = parsed(r#"{"text":"git","kinds":["login"],"sort":"updated","limit":5}"#)?;
        assert_eq!(query.sort, Sort::Updated);
        assert_eq!(query.kinds, vec![ItemKind::Login]);
        assert_eq!(query.limit, 5);
        assert!(parsed(r#"{"sort":"bogus"}"#).is_err());
        assert!(parsed(r#"{"txt":"git"}"#).is_err());
        Ok(())
    }

    #[test]
    fn ten_thousand_items_search_in_under_two_seconds() -> Result<()> {
        let items: Vec<ItemSummary> = (0..10_000)
            .map(|i| {
                let mut entry = item(&format!("item_{i:05}"), &format!("Service {i} account"));
                entry.username = Some(format!("user{}@example.test", i % 97));
                entry.origins = vec![format!("https://site{}.example.test", i % 500)];
                entry.meta.tags = vec![format!("group {}", i % 40)];
                entry.meta.folder = Some(format!("Folder {}/Sub", i % 25));
                entry
                    .fields
                    .insert("notes".to_string(), format!("note number {i}"));
                entry
            })
            .collect();
        let started = Instant::now();
        let exact = search(&items, &text("service 4242 account"));
        let all = search(
            &items,
            &Query {
                sort: Sort::Title,
                ..Query::default()
            },
        );
        let elapsed = started.elapsed();
        assert!(
            elapsed.as_secs_f64() < 2.0,
            "two searches over 10,000 items took {elapsed:?}"
        );
        assert_eq!(ids(&items, &exact)?, vec!["item_04242"]);
        assert_eq!(all.len(), DEFAULT_LIMIT);
        assert_eq!(
            ids(&items, &all)?.first().map(String::as_str),
            Some("item_00000")
        );
        Ok(())
    }
}
