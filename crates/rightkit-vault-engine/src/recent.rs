//! The items last used from the browser, newest first, so the pop-up can offer them again. It keeps ids only.
use rightkit_password_vault::engine::JobResult;
use serde_json::{json, Value};

use crate::popup::PopupVault;
use crate::refuse;

/// The most ids kept.
const MAX_RECENT: usize = 8;

impl PopupVault {
    fn recent_ids(&self) -> JobResult<Vec<String>> {
        match self.recent.load().map_err(|e| refuse("key_store", e))? {
            // A list that cannot be read is an empty one: it is a convenience, and the next use writes a new one.
            Some(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_default()),
            None => Ok(Vec::new()),
        }
    }

    /// Notes that `id` was filled, shown or copied. A failure here must not fail what was asked.
    pub(crate) fn used(&self, id: &str) {
        let Ok(mut ids) = self.recent_ids() else {
            return;
        };
        ids.retain(|one| one != id);
        ids.insert(0, id.to_string());
        ids.truncate(MAX_RECENT);
        if let Ok(bytes) = serde_json::to_vec(&ids) {
            if let Err(error) = self.recent.save(&bytes) {
                eprintln!("the recently used list could not be written: {error}");
            }
        }
    }

    /// `popup.recent {}` -> `{items}`: the summaries of those still in the vault.
    pub(crate) fn recent_items(&self) -> JobResult<Value> {
        let items: Vec<Value> = self
            .recent_ids()?
            .iter()
            .filter_map(|id| self.window("vault.get", json!({ "id": id })).ok())
            .collect();
        Ok(json!({ "items": items }))
    }
}
