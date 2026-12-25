//! `phrase.search`: case-insensitive phrase search across every transcript in a project.

use std::path::Path;

use rightkit_video_project::engine::{bad, read_transcript, transcript_path};
use rightkit_video_project::{Access, Project, ProjectError};
use serde::Deserialize;
use serde_json::{json, Value};

/// A word as the search compares it: no surrounding punctuation, lower case.
fn norm(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

/// `phrase.search {dir, query, context_words?}`. Words match ignoring case and surrounding
/// punctuation; each match carries its time range and `context_words` (default 12) either side.
/// A source without a readable transcript is skipped.
pub fn m_phrase_search(dir: &Path, params: &Value) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        query: String,
        context_words: Option<usize>,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let needle: Vec<String> = q.query.split_whitespace().map(norm).collect();
    if needle.is_empty() {
        return Err(bad("empty query"));
    }
    let context = q.context_words.unwrap_or(12);
    let p = Project::open(dir, Access::Read)?;
    let mut matches = Vec::new();
    for record in &p.meta.sources {
        let path = transcript_path(&p.dir, record.id.as_str());
        if !path.is_file() {
            continue;
        }
        let Ok(t) = read_transcript(&path) else {
            continue;
        };
        let words: Vec<String> = t.words.iter().map(|w| norm(&w.text)).collect();
        for i in 0..words.len() {
            if i + needle.len() > words.len() {
                break;
            }
            if words[i..i + needle.len()] == needle[..] {
                let lo = i.saturating_sub(context);
                let hi = (i + needle.len() + context).min(t.words.len());
                matches.push(json!({
                    "source": record.id.as_str(),
                    "name": record.name,
                    "word_index": i,
                    "start_ms": t.words[i].start_ms,
                    "end_ms": t.words[i + needle.len() - 1].end_ms,
                    "context": {
                        "start_ms": t.words[lo].start_ms,
                        "end_ms": t.words[hi - 1].end_ms,
                        "text": t.words[lo..hi].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "),
                    },
                }));
            }
        }
    }
    Ok(json!({"query": q.query, "matches": matches}))
}

#[cfg(test)]
mod tests {
    use super::norm;

    #[test]
    fn a_capitalised_word_matches_its_lower_case_query() {
        assert_eq!(norm("Paris,"), norm("paris"));
        assert_eq!(norm("\u{c9}COLE."), "\u{e9}cole");
    }
}
