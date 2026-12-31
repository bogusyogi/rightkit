//! The secrets held in memory: a login captured on submit, and a secret held for one document until the owner confirms.
//! Memory only, one per tab, bound to tab and origin (and document), dropped at the TTL, on navigation, on tab close and
//! on a lockdown. The caller passes a monotonic time in milliseconds.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::frames::valid_capture_fields;

/// A per-tab map that keeps insertion order, so that the tabs it names come in the order they were first held.
pub struct ByTab<T> {
    entries: Vec<(i64, T)>,
}

impl<T> Default for ByTab<T> {
    fn default() -> Self {
        ByTab {
            entries: Vec::new(),
        }
    }
}

impl<T> ByTab<T> {
    pub fn set(&mut self, tab: i64, value: T) {
        match self.entries.iter_mut().find(|(t, _)| *t == tab) {
            Some(entry) => entry.1 = value,
            None => self.entries.push((tab, value)),
        }
    }
    pub fn get(&self, tab: i64) -> Option<&T> {
        self.entries.iter().find(|(t, _)| *t == tab).map(|e| &e.1)
    }
    pub fn get_mut(&mut self, tab: i64) -> Option<&mut T> {
        self.entries
            .iter_mut()
            .find(|(t, _)| *t == tab)
            .map(|e| &mut e.1)
    }
    pub fn remove(&mut self, tab: i64) -> Option<T> {
        let at = self.entries.iter().position(|(t, _)| *t == tab)?;
        Some(self.entries.remove(at).1)
    }
    pub fn clear(&mut self) -> Vec<i64> {
        self.entries.drain(..).map(|(tab, _)| tab).collect()
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn tabs_where(&self, test: impl Fn(&T) -> bool) -> Vec<i64> {
        self.entries
            .iter()
            .filter(|(_, v)| test(v))
            .map(|(t, _)| *t)
            .collect()
    }
}

pub const PENDING_TTL_MS: f64 = 120_000.0;
pub const HOLD_TTL_MS: f64 = 120_000.0;

fn live(at: f64, ttl: f64, now: f64) -> bool {
    now >= at && now - at < ttl
}

/// The most logins of an offer that are held and shown.
const MAX_CANDIDATES: usize = 10;

/// What the app said keeping a capture would do, where the app decides that.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub kind: String,
    pub title: String,
    /// The app's number for the candidates, sent back with the one picked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer: Option<u64>,
    /// The logins the person may pick, where the app could not tell which is meant.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<Candidate>,
    /// The login a plain update showed, sent back so that no other is changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// One login of an offer: nothing secret, and any other member of the app's answer is dropped.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub username: String,
}

impl Offer {
    /// The app's answer to a captured sign-in. `None` where there is nothing to offer.
    pub fn read(verdict: &Value) -> Option<Offer> {
        let text = |name: &str| {
            verdict
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let kind = text("kind");
        if kind != "new" && kind != "update" {
            return None;
        }
        let candidates = verdict
            .get("candidates")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|one| Candidate::deserialize(one).ok())
                    .take(MAX_CANDIDATES)
                    .collect()
            })
            .unwrap_or_default();
        Some(Offer {
            title: text("title"),
            offer: verdict.get("offer").and_then(Value::as_u64),
            candidates,
            id: verdict
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string),
            kind,
        })
    }

    pub fn names(&self, id: &str) -> bool {
        self.candidates.iter().any(|one| one.id == id)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Captured {
    pub origin: String,
    pub username: String,
    pub password: String,
    pub at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer: Option<Offer>,
    /// This capture's own number, which every answer to it names. Never used twice while the browser runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
}

/// The number for the next capture. It starts from the wall clock, so a restarted worker repeats none an open pop-up
/// still holds.
pub fn next_capture(last: u64, wall_ms: f64) -> u64 {
    last.saturating_add(1).max(wall_ms as u64)
}

/// A refused answer after which the person can try again: the held password stays, within its time.
pub fn keeps_after(code: &str) -> bool {
    matches!(
        code,
        "not_offered"
            | "conflict"
            | "offer_replaced"
            | "timeout"
            | "host_unavailable"
            | "engine_unavailable"
            // What the app could not do for its own reason: a key store that did not answer, no collection yet.
            | "internal"
    )
}

/// The same for a sign-in sent to the app's queue, where a second send queues a second copy: it is kept only where
/// the first certainly queued nothing.
pub fn keeps_after_queue(code: &str) -> bool {
    matches!(code, "offer_replaced" | "internal")
}

/// Whether the person had a part in a submit the page agent reported: their click or key just before it, or their own
/// typing in the form. A page script that says neither cannot tell, and counts as the person's.
pub fn by_the_person(message: &Value) -> bool {
    message.get("activated").and_then(Value::as_bool) != Some(false)
        || message.get("typed").and_then(Value::as_bool) == Some(true)
}

#[derive(Default)]
pub struct PendingStore {
    by_tab: ByTab<Captured>,
}

impl PendingStore {
    pub fn set(&mut self, tab: i64, captured: Captured) {
        self.by_tab.set(tab, captured);
    }

    /// An expired capture, or one for another origin, is dropped on the way.
    pub fn get(&mut self, tab: i64, now: f64, origin: &str) -> Option<&Captured> {
        let found = self.by_tab.get(tab)?;
        if !live(found.at, PENDING_TTL_MS, now) || found.origin != origin {
            self.by_tab.remove(tab);
            return None;
        }
        self.by_tab.get(tab)
    }

    pub fn drop_tab(&mut self, tab: i64) -> bool {
        self.by_tab.remove(tab).is_some()
    }

    /// The timer of capture `id` fired. It ends that capture alone, once its time is up; `true` where the tab then
    /// holds nothing.
    pub fn expire(&mut self, tab: i64, id: Option<u64>, now: f64) -> bool {
        match self.by_tab.get(tab) {
            None => true,
            Some(held) if held.id == id && !live(held.at, PENDING_TTL_MS, now) => {
                self.by_tab.remove(tab).is_some()
            }
            Some(_) => false,
        }
    }

    /// Whether an answer naming `id` is about the capture the tab holds. No id names none, and a tab that holds
    /// nothing has nothing to replace.
    pub fn answers(&self, tab: i64, id: Option<u64>) -> Result<(), &'static str> {
        match self.by_tab.get(tab) {
            Some(held) if id.is_none() || held.id != id => Err("offer_replaced"),
            _ => Ok(()),
        }
    }

    /// The tab has a capture still in its time.
    pub fn waiting(&self, tab: i64, now: f64) -> bool {
        self.by_tab
            .get(tab)
            .is_some_and(|held| live(held.at, PENDING_TTL_MS, now))
    }

    /// A top-frame navigation committed. A capture never follows the person to another origin.
    pub fn navigated(&mut self, tab: i64, origin: Option<&str>) -> bool {
        match self.by_tab.get(tab) {
            Some(found) if origin != Some(found.origin.as_str()) => {
                self.by_tab.remove(tab).is_some()
            }
            _ => false,
        }
    }

    pub fn clear(&mut self) -> Vec<i64> {
        self.by_tab.clear()
    }

    pub fn size(&self) -> usize {
        self.by_tab.len()
    }

    pub fn expired(&self, now: f64) -> Vec<i64> {
        self.by_tab.tabs_where(|c| !live(c.at, PENDING_TTL_MS, now))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentKey {
    pub tab_id: i64,
    pub document_id: String,
    pub origin: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    pub source: String,
    pub username: String,
    pub secret: String,
    pub key: DocumentKey,
    pub held_at: f64,
}

#[derive(Default)]
pub struct DocumentSecretStore {
    by_tab: ByTab<Held>,
}

impl DocumentSecretStore {
    /// Refused when the fields are not a valid capture. A later hold for the same tab replaces the earlier one.
    pub fn hold(
        &mut self,
        key: DocumentKey,
        source: &str,
        username: &str,
        password: &str,
        now: f64,
    ) -> bool {
        if !valid_capture_fields(username, password) {
            return false;
        }
        self.by_tab.set(
            key.tab_id,
            Held {
                source: source.into(),
                username: username.into(),
                secret: password.into(),
                key,
                held_at: now,
            },
        );
        true
    }

    /// The owner confirmed: returned once and removed.
    pub fn take(&mut self, key: &DocumentKey, now: f64) -> Option<Held> {
        let held = self.by_tab.get(key.tab_id)?;
        let ok = live(held.held_at, HOLD_TTL_MS, now) && held.key == *key;
        let held = self.by_tab.remove(key.tab_id);
        held.filter(|_| ok)
    }

    /// A save that failed gives the secret back: same document, inside its window, and nothing newer held.
    pub fn restore(&mut self, key: &DocumentKey, held: Held, now: f64) -> bool {
        if held.key != *key
            || !live(held.held_at, HOLD_TTL_MS, now)
            || self.by_tab.get(key.tab_id).is_some()
        {
            return false;
        }
        self.by_tab.set(key.tab_id, held);
        true
    }

    pub fn navigated(&mut self, tab: i64, document: Option<&str>, origin: Option<&str>) -> bool {
        let Some(held) = self.by_tab.get(tab) else {
            return false;
        };
        if document == Some(held.key.document_id.as_str())
            && origin == Some(held.key.origin.as_str())
        {
            return false;
        }
        self.by_tab.remove(tab).is_some()
    }

    pub fn drop_tab(&mut self, tab: i64) -> bool {
        self.by_tab.remove(tab).is_some()
    }

    pub fn clear(&mut self) -> Vec<i64> {
        self.by_tab.clear()
    }

    pub fn expired(&self, now: f64) -> Vec<i64> {
        self.by_tab
            .tabs_where(|h| !live(h.held_at, HOLD_TTL_MS, now))
    }

    pub fn size(&self) -> usize {
        self.by_tab.len()
    }
}
