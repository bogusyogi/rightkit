//! An in-memory cloud zone for the engine's sync tests. It stands in for the outside world (the
//! iCloud zone), not for the engine's own code: records are kept in a map, a change token is the
//! zone's version, and a conditional save compares the record's change tag with the stored one as
//! `rightkit_sync::Backend` documents.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use rightkit_sync::{
    Backend, ChangePage, RawRecord, RecordOutcome, SavePolicy, SyncError, SyncResult,
};

#[derive(Default)]
struct State {
    /// Record name -> (version it was written at, the record as stored with its change tag).
    records: BTreeMap<String, (u64, RawRecord)>,
    version: u64,
}

/// A cheap handle: clones share one zone.
#[derive(Clone, Default)]
pub struct TestZone(Arc<Mutex<State>>);

impl TestZone {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The record as the zone holds it now, with its change tag.
    pub fn record(&self, record_name: &str) -> Option<RawRecord> {
        self.state()
            .records
            .get(record_name)
            .map(|(_, record)| record.clone())
    }

    pub fn record_count(&self) -> usize {
        self.state().records.len()
    }

    /// Put a record into the zone as if another device had written it.
    pub fn seed(&self, record: RawRecord) {
        let mut state = self.state();
        state.version += 1;
        let version = state.version;
        let mut stored = record;
        stored.change_tag = Some(version.to_string());
        state
            .records
            .insert(stored.record_name.clone(), (version, stored));
    }
}

impl Backend for TestZone {
    fn prepare(&self) -> SyncResult<()> {
        Ok(())
    }

    fn fetch_changes(&self, since: Option<&[u8]>) -> SyncResult<ChangePage> {
        let state = self.state();
        let after = match since {
            None => 0,
            Some(token) => {
                let bytes: [u8; 8] = token.try_into().map_err(|_| SyncError::TokenExpired)?;
                u64::from_be_bytes(bytes)
            }
        };
        let records = state
            .records
            .values()
            .filter(|(version, _)| *version > after)
            .map(|(_, record)| record.clone())
            .collect();
        Ok(ChangePage {
            records,
            deleted_record_names: Vec::new(),
            new_token: Some(state.version.to_be_bytes().to_vec()),
            more_coming: false,
        })
    }

    fn fetch_record(&self, record_name: &str) -> SyncResult<Option<RawRecord>> {
        Ok(self.record(record_name))
    }

    fn save_records(
        &self,
        records: &[RawRecord],
        policy: SavePolicy,
    ) -> SyncResult<Vec<RecordOutcome>> {
        let mut state = self.state();
        let mut outcomes = Vec::with_capacity(records.len());
        for record in records {
            let name = record.record_name.clone();
            let current = state.records.get(&name).map(|(_, stored)| stored.clone());
            let stale = match policy {
                SavePolicy::Overwrite => false,
                // No tag means "must not exist"; otherwise the tag must still be the zone's.
                SavePolicy::IfServerUnchanged => match (&record.change_tag, &current) {
                    (None, None) => false,
                    (Some(tag), Some(stored)) => stored.change_tag.as_deref() != Some(tag),
                    _ => true,
                },
            };
            if stale {
                outcomes.push(RecordOutcome {
                    record_name: name,
                    result: Err(SyncError::Conflict),
                    server_record: current,
                });
                continue;
            }
            state.version += 1;
            let version = state.version;
            let mut stored = record.clone();
            stored.change_tag = Some(version.to_string());
            state.records.insert(name.clone(), (version, stored));
            outcomes.push(RecordOutcome {
                record_name: name,
                result: Ok(()),
                server_record: None,
            });
        }
        Ok(outcomes)
    }
}
