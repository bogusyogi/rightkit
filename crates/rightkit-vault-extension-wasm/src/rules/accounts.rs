//! Account choice and the multi-page sign-in flow. The caller passes the time and the tab, document and origin.

use serde::{Deserialize, Serialize};

use super::frames::{valid_capture_fields, Summary};
use super::holds::{ByTab, DocumentKey};

/// Above this many offered accounts the choice is refused, not truncated.
pub const MAX_OFFERED_ACCOUNTS: usize = 200;

#[derive(Debug, Serialize)]
pub struct Choice {
    pub candidates: Vec<Summary>,
    pub only: Option<Summary>,
    pub refused: Option<&'static str>,
}

/// An empty user name lists all; otherwise only exact matches. Never a pick among several.
pub fn choose_accounts(username: &str, offered: &[Summary]) -> Choice {
    if offered.len() > MAX_OFFERED_ACCOUNTS {
        return Choice {
            candidates: Vec::new(),
            only: None,
            refused: Some("too_many"),
        };
    }
    let mut candidates: Vec<Summary> = offered
        .iter()
        .filter(|item| username.is_empty() || item.username == username)
        .cloned()
        .collect();
    // By UTF-16 code unit, as the order was defined.
    let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    candidates.sort_by_key(|c| (units(&c.title), units(&c.username), units(&c.id)));
    let only = (candidates.len() == 1)
        .then(|| candidates.first().cloned())
        .flatten();
    Choice {
        candidates,
        only,
        refused: None,
    }
}

/// How long a multi-page sign-in may take from its first page. A flow never extends itself.
pub const FLOW_TTL_MS: f64 = 180_000.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FlowState {
    pub stage: String,
    pub username: String,
}

struct Flow {
    key: DocumentKey,
    /// `None` on the username page; the name once it was submitted.
    username: Option<String>,
    started_at: f64,
}

#[derive(Default)]
pub struct SignInFlows {
    by_tab: ByTab<Flow>,
}

impl SignInFlows {
    pub fn begin(&mut self, key: DocumentKey, now: f64) {
        self.by_tab.set(
            key.tab_id,
            Flow {
                key,
                username: None,
                started_at: now,
            },
        );
    }

    pub fn advance(&mut self, key: &DocumentKey, username: &str, now: f64) -> bool {
        if username.is_empty() || !valid_capture_fields(username, "x") {
            return false;
        }
        match self.live(key, now) {
            Some(flow) if flow.username.is_none() => {
                flow.username = Some(username.to_string());
                true
            }
            _ => false,
        }
    }

    pub fn current(&mut self, key: &DocumentKey, now: f64) -> Option<FlowState> {
        self.live(key, now).map(|flow| FlowState {
            stage: if flow.username.is_some() {
                "password"
            } else {
                "username"
            }
            .into(),
            username: flow.username.clone().unwrap_or_default(),
        })
    }

    pub fn finish(&mut self, key: &DocumentKey) -> bool {
        if self.by_tab.get(key.tab_id).is_some_and(|f| f.key == *key) {
            self.by_tab.remove(key.tab_id).is_some()
        } else {
            false
        }
    }

    pub fn navigated(&mut self, tab: i64, document: Option<&str>, origin: Option<&str>) -> bool {
        let Some(flow) = self.by_tab.get(tab) else {
            return false;
        };
        if document == Some(flow.key.document_id.as_str())
            && origin == Some(flow.key.origin.as_str())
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

    pub fn size(&self) -> usize {
        self.by_tab.len()
    }

    fn live(&mut self, key: &DocumentKey, now: f64) -> Option<&mut Flow> {
        let flow = self.by_tab.get(key.tab_id)?;
        let fresh = now >= flow.started_at && now - flow.started_at < FLOW_TTL_MS;
        if !fresh || flow.key != *key {
            self.by_tab.remove(key.tab_id);
            return None;
        }
        self.by_tab.get_mut(key.tab_id)
    }
}
