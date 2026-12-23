//! Schedules as a sync family.
use rightkit_db::rusqlite::Connection;
use rightkit_sync::adapter::{Row, Rows};
use rightkit_sync::families::item_id;

use crate::rows::{delete_row, list_rows, ScheduleRow};
use crate::service::apply_synced_row;

/// `open` opens the host's schedule database.
pub struct ScheduleRows {
    pub open: fn() -> Result<Connection, String>,
}

fn row_id(id: &str) -> String {
    item_id(&["schedule", id])
}

impl ScheduleRows {
    fn rows(&self) -> Result<Vec<ScheduleRow>, String> {
        let conn = (self.open)()?;
        list_rows(&conn).map_err(|e| e.to_string())
    }
}

impl Rows for ScheduleRows {
    fn schema(&self) -> u32 {
        1
    }

    fn all(&self) -> Result<Vec<Row>, String> {
        Ok(self
            .rows()?
            .iter()
            .filter_map(|row| {
                Some(Row {
                    id: row_id(&row.id),
                    created_ms: row.created_ms,
                    updated_ms: row.updated_ms,
                    body: serde_json::to_vec(row).ok()?,
                })
            })
            .collect())
    }

    fn put(&self, rows: &[Row]) -> Result<(), String> {
        for row in rows {
            if let Ok(schedule) = serde_json::from_slice::<ScheduleRow>(&row.body) {
                let conn = (self.open)()?;
                apply_synced_row(&conn, &schedule)?;
            }
        }
        Ok(())
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        let found = self.rows()?.into_iter().find(|row| row_id(&row.id) == id);
        match found {
            Some(row) => {
                let conn = (self.open)()?;
                delete_row(&conn, &row.id)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
            None => Ok(()),
        }
    }
}
