//! The streams listed this run, by the opaque id the app holds.

use std::collections::HashMap;

use serde_json::Value;
use url::Url;

use crate::Candidate;

/// A listed stream: what it plays, the add-on's own stream record and the add-on that listed it.
pub(crate) struct Listed {
    pub(crate) candidate: Candidate,
    pub(crate) raw: Value,
    pub(crate) addon_url: Url,
}

#[derive(Default)]
pub(crate) struct Candidates(HashMap<String, Listed>);

impl Candidates {
    /// Called before a list goes in: the older lists are dropped once `limit` candidates are held, so every id of the
    /// new list can be played.
    pub(crate) fn make_room(&mut self, limit: usize) {
        if self.0.len() >= limit {
            self.0.clear();
        }
    }

    pub(crate) fn insert(&mut self, id: String, listed: Listed) {
        self.0.insert(id, listed);
    }

    pub(crate) fn get(&self, id: &str) -> Option<&Listed> {
        self.0.get(id)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    // rk-test: pure
    #[test]
    fn making_room_never_drops_the_list_being_added() {
        let listed = || {
            let raw = json!({ "url": "https://cdn.example/a.mkv" });
            Listed {
                candidate: crate::classify_stream(&raw),
                raw,
                addon_url: Url::parse("https://a.example/manifest.json").expect("url"),
            }
        };
        let mut table = Candidates::default();
        for list in ["a", "b"] {
            table.make_room(2);
            for n in 0..3 {
                table.insert(format!("{list}{n}"), listed());
            }
        }
        assert!(table.get("a0").is_none());
        assert!((0..3).all(|n| table.get(&format!("b{n}")).is_some()));
    }
}
