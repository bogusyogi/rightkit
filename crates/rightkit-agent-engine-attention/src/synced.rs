//! The Inbox as a sync family. Deliveries stay on the computer that made them.
use rightkit_sync::adapter::{Row, Rows};
use rightkit_sync::families::item_id;

use crate::inbox::{merge_synced_items, synced_version, InboxItem, InboxStore};

pub struct InboxRows<S>(pub S);

impl<S: InboxStore + Send + Sync> Rows for InboxRows<S> {
    fn schema(&self) -> u32 {
        1
    }

    fn all(&self) -> Result<Vec<Row>, String> {
        let items = self.0.update(|items| items.clone())?;
        Ok(items
            .iter()
            .filter_map(|item| {
                let mut shared = item.clone();
                shared.deliveries.clear();
                Some(Row {
                    id: item_id(&["inbox", &item.id]),
                    created_ms: item.created_at.saturating_mul(1000),
                    updated_ms: synced_version(item),
                    body: serde_json::to_vec(&shared).ok()?,
                })
            })
            .collect())
    }

    fn put(&self, rows: &[Row]) -> Result<(), String> {
        let incoming: Vec<InboxItem> = rows
            .iter()
            .filter_map(|row| serde_json::from_slice::<InboxItem>(&row.body).ok())
            .collect();
        self.0.update(|items| merge_synced_items(items, incoming))
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        let target = id.to_owned();
        self.0
            .update(|items| items.retain(|item| item_id(&["inbox", &item.id]) != target))
    }
}
