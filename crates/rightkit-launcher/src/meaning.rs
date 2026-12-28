//! Search by meaning: the rules of the launcher's second lane. Name search stays the first lane
//! and is not touched here; this module says when the second lane may run, which texts may be
//! embedded, which stored vectors are still good and where related results go.
//!
//! No model is loaded here. The host passes the vectors of the computer's one shared embedding
//! service through a closure; while every switch in [`Sources`] is off, or the service answers
//! `None`, nothing is embedded or kept and the name results stand alone.

use std::collections::{BTreeMap, BTreeSet};

use rightkit_fs::digest::sha256_bytes;

/// How long typing must have stopped before the second lane runs.
pub const PAUSE: std::time::Duration = std::time::Duration::from_millis(100);
/// From this many words the second lane runs even when a name matched strongly.
pub const LONG_QUERY_WORDS: usize = 3;

/// Lowest cosine a related result may have. Not measured yet.
pub const FLOOR: f32 = 0.35;
/// Most related results listed.
pub const RELATED: usize = 3;
/// Most texts sent in one request, and the longest of them in bytes.
const BATCH: usize = 16;
const BODY_BYTES: usize = 8 * 1024;
/// How long one question may spend embedding changed texts.
const SYNC_BUDGET: std::time::Duration = std::time::Duration::from_secs(1);

/// What a text is, and so which switch covers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Note,
    Snippet,
    Clipboard,
}

/// One switch per source. All off by default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sources {
    pub notes: bool,
    pub snippets: bool,
    pub clipboard: bool,
}

impl Sources {
    pub fn any(self) -> bool {
        self.notes || self.snippets || self.clipboard
    }

    pub fn allows(self, kind: Kind) -> bool {
        match kind {
            Kind::Note => self.notes,
            Kind::Snippet => self.snippets,
            Kind::Clipboard => self.clipboard,
        }
    }
}

/// How the service should read a text: models embed queries and documents differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Query,
    Document,
}

/// One answer of the embedding service.
#[derive(Debug, Clone)]
pub struct Embedded {
    /// Names the model and its settings; vectors of different pipelines never compare.
    pub pipeline: String,
    /// One vector per text, in order.
    pub vectors: Vec<Vec<f32>>,
}

/// A text that may be found by meaning.
#[derive(Debug, Clone, Copy)]
pub struct Text<'a> {
    /// The result's key, the same one the name lane uses for this item.
    pub key: &'a str,
    pub kind: Kind,
    pub body: &'a str,
    /// Concealed, private or excluded: never sent to the service, never kept.
    pub private: bool,
}

/// Whether the second lane should run for `query`, given the names the first lane matched.
pub fn eligible<'a>(
    sources: Sources,
    query: &str,
    name_hits: impl IntoIterator<Item = &'a str>,
) -> bool {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if !sources.any() || words.is_empty() {
        return false;
    }
    if words.len() >= LONG_QUERY_WORDS {
        return true;
    }
    let wanted = words.join(" ");
    !name_hits
        .into_iter()
        .any(|name| name.to_lowercase().contains(&wanted))
}

struct Row {
    kind: Kind,
    digest: String,
    vector: Vec<f32>,
}

/// The vectors of the texts that may be found, all from one pipeline.
#[derive(Default)]
pub struct Index {
    pipeline: String,
    rows: BTreeMap<String, Row>,
}

impl Index {
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Brings the index in line with `texts`, the whole current set: drops what was deleted,
    /// became private or lost its switch, then embeds at most `batch` new or changed texts.
    /// Returns how many are still waiting, or `None` when the service gave no usable answer.
    pub fn sync(
        &mut self,
        sources: Sources,
        texts: &[Text<'_>],
        batch: usize,
        embed: &mut dyn FnMut(&[&str], Role) -> Option<Embedded>,
    ) -> Option<usize> {
        let wanted: Vec<&Text<'_>> = texts
            .iter()
            .filter(|text| sources.allows(text.kind) && !text.private)
            .filter(|text| !text.body.trim().is_empty())
            .collect();
        let keys: BTreeSet<&str> = wanted.iter().map(|text| text.key).collect();
        self.rows.retain(|key, _| keys.contains(key.as_str()));
        let stale: Vec<(&Text<'_>, String)> = wanted
            .into_iter()
            .map(|text| (text, sha256_bytes(text.body.as_bytes())))
            .filter(|(text, digest)| {
                self.rows
                    .get(text.key)
                    .is_none_or(|row| row.digest != *digest)
            })
            .collect();
        for (text, _) in &stale {
            self.rows.remove(text.key);
        }
        let now = &stale[..stale.len().min(batch)];
        if now.is_empty() {
            return Some(stale.len());
        }
        let bodies: Vec<&str> = now.iter().map(|(text, _)| text.body).collect();
        let answer = embed(&bodies, Role::Document)?;
        if answer.vectors.len() != now.len() {
            return None;
        }
        let changed = answer.pipeline != self.pipeline && !self.pipeline.is_empty();
        if changed {
            self.rows.clear();
        }
        self.pipeline = answer.pipeline;
        for ((text, digest), vector) in now.iter().zip(answer.vectors) {
            self.rows.insert(
                text.key.to_string(),
                Row {
                    kind: text.kind,
                    digest: digest.clone(),
                    vector,
                },
            );
        }
        if changed {
            return Some(keys.len() - self.rows.len());
        }
        Some(stale.len() - now.len())
    }

    /// Keys of the texts closest in meaning to the query vector, best first: cosine at least
    /// `floor`, at most `limit`. A query from another pipeline discards every stored vector, so
    /// the next [`Index::sync`] rebuilds them.
    pub fn related(
        &mut self,
        sources: Sources,
        query: &Embedded,
        floor: f32,
        limit: usize,
    ) -> Vec<String> {
        let Some(wanted) = query.vectors.first() else {
            return Vec::new();
        };
        if query.pipeline != self.pipeline {
            self.rows.clear();
            return Vec::new();
        }
        let mut found: Vec<(f32, &String)> = self
            .rows
            .iter()
            .filter(|(_, row)| sources.allows(row.kind))
            .filter_map(|(key, row)| Some((cosine(wanted, &row.vector)?, key)))
            .filter(|(score, _)| *score >= floor)
            .collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        found
            .into_iter()
            .take(limit)
            .map(|(_, key)| key.clone())
            .collect()
    }
}

fn cosine(a: &[f32], b: &[f32]) -> Option<f32> {
    if a.len() != b.len() {
        return None;
    }
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let norms = a.iter().map(|x| x * x).sum::<f32>() * b.iter().map(|y| y * y).sum::<f32>();
    (norms > 0.0).then(|| dot / norms.sqrt())
}

/// The related keys to list under the name results: those not already shown by name. The name
/// results are not reordered, so a name hit always stays above a meaning hit.
pub fn below<'a>(names: impl IntoIterator<Item = &'a str>, related: Vec<String>) -> Vec<String> {
    let shown: BTreeSet<&str> = names.into_iter().collect();
    related
        .into_iter()
        .filter(|key| !shown.contains(key.as_str()))
        .collect()
}

/// Which keystroke a pending second-lane run belongs to. The host takes a ticket after each
/// keystroke and drops any answer whose ticket is no longer current.
#[derive(Debug, Default)]
pub struct Keystrokes(std::sync::atomic::AtomicU64);

impl Keystrokes {
    pub fn next(&self) -> u64 {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
    }

    pub fn current(&self, ticket: u64) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst) == ticket
    }
}

#[derive(serde::Deserialize, Default)]
struct Sent {
    #[serde(default)]
    off: bool,
    #[serde(default)]
    query: String,
    #[serde(default)]
    names: Vec<String>,
    #[serde(default)]
    texts: Vec<SentText>,
}

#[derive(serde::Deserialize)]
struct SentText {
    key: String,
    kind: Kind,
    body: String,
    #[serde(default)]
    private: bool,
}

fn clipped(text: &str) -> &str {
    let mut end = text.len().min(BODY_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// The host's one route: `{query, names, texts: [{key, kind, body, private}]}` answers
/// `{keys: [..]}`, best first, or `{absent: true}` when the service gave no usable answer.
/// `{off: true}` drops every vector. `held` is the host's only state between calls.
pub fn answer(
    params: &serde_json::Value,
    held: &mut Option<Index>,
    embed: &mut dyn FnMut(&[&str], Role) -> Option<Embedded>,
) -> serde_json::Value {
    let sent: Sent = serde_json::from_value(params.clone()).unwrap_or_default();
    if sent.off {
        *held = None;
        return serde_json::json!({ "keys": [] });
    }
    let sources = Sources {
        notes: true,
        snippets: true,
        clipboard: true,
    };
    if !eligible(sources, &sent.query, sent.names.iter().map(String::as_str)) {
        return serde_json::json!({ "keys": [] });
    }
    let absent = serde_json::json!({ "absent": true });
    let Some(query) = embed(&[clipped(sent.query.trim())], Role::Query) else {
        return absent;
    };
    let index = held.get_or_insert_with(Index::default);
    let texts: Vec<Text<'_>> = sent
        .texts
        .iter()
        .map(|text| Text {
            key: &text.key,
            kind: text.kind,
            body: clipped(&text.body),
            private: text.private,
        })
        .collect();
    if index.pipeline != query.pipeline {
        index.rows.clear();
        index.pipeline.clone_from(&query.pipeline);
    }
    let started = std::time::Instant::now();
    while index
        .sync(sources, &texts, BATCH, embed)
        .is_some_and(|waiting| waiting > 0)
        && started.elapsed() < SYNC_BUDGET
    {}
    serde_json::json!({ "keys": index.related(sources, &query, FLOOR, RELATED) })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Sources = Sources {
        notes: true,
        snippets: true,
        clipboard: true,
    };

    fn note<'a>(key: &'a str, body: &'a str) -> Text<'a> {
        Text {
            key,
            kind: Kind::Note,
            body,
            private: false,
        }
    }

    fn answer(pipeline: &str, texts: &[&str]) -> Option<Embedded> {
        Some(Embedded {
            pipeline: pipeline.into(),
            vectors: texts.iter().map(|_| vec![1.0, 0.0]).collect(),
        })
    }

    #[test]
    fn it_runs_only_when_switched_on_and_names_are_weak_or_the_query_is_long() {
        assert!(!eligible(Sources::default(), "tax letter", []));
        assert!(eligible(ALL, "tax letter", ["Letterboxd"]));
        assert!(!eligible(ALL, "tax", ["Tax return"]));
        assert!(eligible(ALL, "tax return letter", ["Tax return letter"]));
        assert!(!eligible(ALL, "  ", []));
    }

    #[test]
    fn private_and_switched_off_texts_are_never_sent() {
        let mut secret = note("c", "hidden");
        secret.private = true;
        let mut clip = note("d", "copied");
        clip.kind = Kind::Clipboard;
        let sources = Sources {
            clipboard: false,
            ..ALL
        };
        let mut sent = Vec::new();
        let mut index = Index::default();
        index.sync(
            sources,
            &[note("a", "shown"), secret, clip],
            8,
            &mut |t, _| {
                sent.extend(t.iter().map(ToString::to_string));
                answer("p", t)
            },
        );
        assert_eq!(sent, ["shown"]);
    }

    #[test]
    fn a_changed_deleted_or_other_pipeline_vector_is_not_served() {
        let mut index = Index::default();
        let first = [note("a", "one"), note("b", "two")];
        index.sync(ALL, &first, 8, &mut |t, _| answer("old", t));
        let query = |pipeline| answer(pipeline, &["q"]).unwrap();
        assert_eq!(index.related(ALL, &query("old"), 0.5, 5), ["a", "b"]);
        assert!(index.related(ALL, &query("new"), 0.5, 5).is_empty());
        assert!(index.is_empty());
        index.sync(ALL, &first, 8, &mut |t, _| answer("old", t));

        assert_eq!(
            index.sync(ALL, &[note("a", "edited")], 8, &mut |_, _| None),
            None
        );
        assert!(index.is_empty());

        index.sync(ALL, &first, 8, &mut |t, _| answer("old", t));
        let grown = [note("a", "one"), note("b", "two"), note("c", "three")];
        assert_eq!(
            index.sync(ALL, &grown, 8, &mut |t, _| answer("new", t)),
            Some(2)
        );
        assert_eq!(index.related(ALL, &query("new"), 0.5, 5), ["c"]);
    }

    #[test]
    fn related_never_repeats_or_displaces_a_name_hit_and_a_keystroke_cancels() {
        let related = vec!["note:a".to_string(), "note:b".to_string()];
        assert_eq!(below(["app:x", "note:a"], related), ["note:b"]);
        let keys = Keystrokes::default();
        let ticket = keys.next();
        assert!(keys.current(ticket));
        keys.next();
        assert!(!keys.current(ticket));
    }

    #[test]
    fn the_route_answers_keys_or_absent_and_off_drops_the_vectors() {
        let params = serde_json::json!({"query": "tax letter", "texts": [
            {"key": "note:a", "kind": "note", "body": "one"},
            {"key": "clip:b", "kind": "clipboard", "body": "secret", "private": true},
        ]});
        let mut held = None;
        let found = super::answer(&params, &mut held, &mut |t, _| answer("p", t));
        assert_eq!(found, serde_json::json!({"keys": ["note:a"]}));
        let busy = super::answer(&params, &mut held, &mut |_, _| None);
        assert_eq!(busy, serde_json::json!({"absent": true}));
        super::answer(&serde_json::json!({"off": true}), &mut held, &mut |_, _| {
            None
        });
        assert!(held.is_none());
    }
}
