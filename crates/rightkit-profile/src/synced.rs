//! The profile as a sync family.
use rightkit_sync::adapter::{Row, Rows};
use rightkit_sync::families::item_id;

use crate::sync_row::SyncRow;

/// Removes the item whose id, as the given function makes it from a kind and a key, is the one asked.
pub type RemoveRow = fn(&dyn Fn(&str, &str) -> String, &str) -> Result<(), String>;

/// The host's three calls on its profile store.
pub struct ProfileRows {
    pub schema: u32,
    pub rows: fn() -> Result<Vec<SyncRow>, String>,
    pub apply: fn(&[Vec<u8>]) -> Result<(), String>,
    pub remove: RemoveRow,
}

fn profile_id(kind: &str, key: &str) -> String {
    item_id(&["profile", kind, key])
}

impl Rows for ProfileRows {
    fn schema(&self) -> u32 {
        self.schema
    }

    fn all(&self) -> Result<Vec<Row>, String> {
        Ok((self.rows)()?
            .into_iter()
            .map(|row| Row {
                id: profile_id(row.kind, &row.key),
                created_ms: row.created_ms,
                updated_ms: row.updated_ms,
                body: row.body,
            })
            .collect())
    }

    fn put(&self, rows: &[Row]) -> Result<(), String> {
        let bodies: Vec<Vec<u8>> = rows.iter().map(|row| row.body.clone()).collect();
        (self.apply)(&bodies)
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        (self.remove)(&profile_id, id)
    }
}
