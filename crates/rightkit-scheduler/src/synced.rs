//! Schedules as a sync family.
use rightkit_db::rusqlite::Connection;
use rightkit_sync::adapter::{Row, Rows};
use rightkit_sync::families::item_id;
use rightkit_sync::ApplyOutcome;

use crate::rows::{delete_row, list_rows, ScheduleRow};
use crate::service::{apply_synced_row, SyncedRow, MAX_SCHEDULES};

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

    fn put(&self, rows: &[Row]) -> Result<Vec<ApplyOutcome>, String> {
        let conn = (self.open)()?;
        rows.iter()
            .map(|row| {
                let Ok(schedule) = serde_json::from_slice::<ScheduleRow>(&row.body) else {
                    return Ok(ApplyOutcome::Skipped("not a schedule".to_string()));
                };
                Ok(match apply_synced_row(&conn, &schedule)? {
                    SyncedRow::Held => ApplyOutcome::Applied,
                    SyncedRow::Full => ApplyOutcome::Deferred(format!(
                        "{MAX_SCHEDULES} schedules are held already"
                    )),
                    SyncedRow::Refused(why) => ApplyOutcome::Skipped(why),
                })
            })
            .collect()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ScheduleSpec;
    use crate::profile::MisfirePolicy;
    use crate::rows::{init_rows_table, upsert_row};
    use rightkit_sync::adapter::Adapter;
    use rightkit_sync::families::{sync_config, Family, FamilyMapper};
    use rightkit_sync::{
        Backend, ChangePage, Clock, FileStorage, PassOutcome, PassReport, RawRecord, RecordOutcome,
        SavePolicy, SyncConfig, SyncEngine, SyncEngineBuilder, SyncResult,
    };
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::{Arc, Mutex};

    /// The records in the order they were saved. The token is a position in that order.
    #[derive(Default)]
    struct Zone(Mutex<Vec<RawRecord>>);

    impl Backend for Zone {
        fn prepare(&self) -> SyncResult<()> {
            Ok(())
        }
        fn fetch_changes(&self, since: Option<&[u8]>) -> SyncResult<ChangePage> {
            let saved = self.0.lock().unwrap();
            let from = since.map_or(0, |token| {
                String::from_utf8_lossy(token).parse().expect("own token")
            });
            Ok(ChangePage {
                records: saved[from..].to_vec(),
                new_token: Some(saved.len().to_string().into_bytes()),
                ..ChangePage::default()
            })
        }
        fn fetch_record(&self, name: &str) -> SyncResult<Option<RawRecord>> {
            let saved = self.0.lock().unwrap();
            Ok(saved.iter().rfind(|r| r.record_name == name).cloned())
        }
        fn save_records(
            &self,
            records: &[RawRecord],
            _policy: SavePolicy,
        ) -> SyncResult<Vec<RecordOutcome>> {
            self.0.lock().unwrap().extend_from_slice(records);
            Ok(records
                .iter()
                .map(|record| RecordOutcome {
                    record_name: record.record_name.clone(),
                    result: Ok(()),
                    server_record: None,
                })
                .collect())
        }
    }

    /// An hour later at each look, so that no pass waits for the one before.
    struct Hours(AtomicI64);

    impl Clock for Hours {
        fn now_ms(&self) -> i64 {
            self.0.fetch_add(3_600_000, Ordering::SeqCst)
        }
    }

    fn folder() -> PathBuf {
        std::env::temp_dir().join(format!("rightkit-schedules-{}", std::process::id()))
    }

    fn open(name: &str) -> Result<Connection, String> {
        let conn = Connection::open(folder().join(name)).map_err(|e| e.to_string())?;
        init_rows_table(&conn).map_err(|e| e.to_string())?;
        Ok(conn)
    }

    fn first() -> Result<Connection, String> {
        open("first.db")
    }

    fn second() -> Result<Connection, String> {
        open("second.db")
    }

    fn computer(
        zone: &Arc<Zone>,
        name: &str,
        open: fn() -> Result<Connection, String>,
    ) -> SyncEngine<FamilyMapper> {
        SyncEngineBuilder::new(
            Arc::new(FamilyMapper::new(Family::Schedules)),
            zone.clone(),
            Arc::new(Adapter::new(ScheduleRows { open }, name)),
            Box::new(FileStorage::new(folder().join(format!("{name}.json")))),
        )
        .clock(Arc::new(Hours(AtomicI64::new(1))))
        .config(SyncConfig {
            infer_local_deletions: true,
            ..sync_config()
        })
        .build()
        .expect("engine")
    }

    fn schedule(number: i64, every_seconds: u64) -> ScheduleRow {
        ScheduleRow {
            id: format!("s{number:02}"),
            label: "test".to_string(),
            spec: ScheduleSpec::Interval {
                every_seconds,
                start_unix_ms: Some(0),
            },
            misfire: MisfirePolicy::Skip,
            shown: Vec::new(),
            digest: "d".to_string(),
            created_ms: number,
            confirmed_ms: None,
            updated_ms: number,
        }
    }

    fn held(open: fn() -> Result<Connection, String>) -> Vec<String> {
        let rows = list_rows(&open().expect("open")).expect("rows");
        rows.into_iter().map(|row| row.id).collect()
    }

    #[test]
    fn a_schedule_that_finds_no_room_is_deleted_on_no_computer() {
        std::fs::create_dir_all(folder()).expect("folder");
        let zone = Arc::new(Zone::default());
        let mut one = computer(&zone, "first", first);
        let mut two = computer(&zone, "second", second);
        let conn = first().expect("open");
        for number in 1..=MAX_SCHEDULES + 1 {
            upsert_row(&conn, &schedule(number, 3600)).expect("insert");
        }
        let synced = |report: PassReport| {
            assert_eq!(report.outcome, PassOutcome::Synced, "{report:?}");
            assert_eq!(report.tombstones_written, 0, "{report:?}");
        };
        synced(one.run_pass());
        for _ in 0..3 {
            let report = two.run_pass();
            assert!(
                matches!(report.outcome, PassOutcome::Pending(_)),
                "{report:?}"
            );
            assert_eq!(report.tombstones_written, 0);
            synced(one.run_pass());
        }
        assert_eq!(held(first).len() as i64, MAX_SCHEDULES + 1);
        assert_eq!(held(second).len() as i64, MAX_SCHEDULES);

        // One that the owner deletes makes room for the one that waited.
        delete_row(&conn, "s01").expect("delete");
        assert_eq!(one.run_pass().tombstones_written, 1);
        two.run_pass();
        assert_eq!(held(second), held(first));

        drop((conn, one, two));
        let _ = std::fs::remove_dir_all(folder());
    }

    #[test]
    fn put_answers_for_each_row() {
        fn memory() -> Result<Connection, String> {
            let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
            init_rows_table(&conn).map_err(|e| e.to_string())?;
            Ok(conn)
        }
        let row = |body: Vec<u8>| Row {
            id: "row".to_string(),
            created_ms: 1,
            updated_ms: 1,
            body,
        };
        let sent = |schedule: &ScheduleRow| row(serde_json::to_vec(schedule).expect("json"));
        let outcomes = ScheduleRows { open: memory }
            .put(&[
                sent(&schedule(1, 3600)),
                sent(&schedule(2, 0)),
                row(b"not json".to_vec()),
            ])
            .expect("put");
        assert_eq!(outcomes[0], ApplyOutcome::Applied);
        assert!(
            matches!(outcomes[1], ApplyOutcome::Skipped(_)),
            "{outcomes:?}"
        );
        assert!(
            matches!(outcomes[2], ApplyOutcome::Skipped(_)),
            "{outcomes:?}"
        );
    }
}
