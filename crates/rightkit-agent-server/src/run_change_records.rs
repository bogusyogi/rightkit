//! The review records in memory. Every run keeps its facts (paths, counts, states); only the runs
//! used last also keep their diffs and undo bodies, up to 100 KiB and 512 KiB a file. The others
//! are read back from the store's own files when one is opened.

use super::{bincode_deserialize, persist, RunChangeRecord};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::{Deref, DerefMut};
use std::path::Path;

/// Runs that keep their bodies in memory.
const LOADED_RUNS: usize = 8;

#[derive(Default)]
pub(super) struct Records {
    runs: BTreeMap<String, RunChangeRecord>,
    /// Runs known by the name of their file only.
    named: BTreeSet<String>,
    /// Runs whose bodies are on disk only.
    unloaded: BTreeSet<String>,
    /// Runs whose last write failed: memory holds the only copy.
    unsaved: BTreeSet<String>,
    /// Loaded runs, the one used last at the back.
    recent: VecDeque<String>,
}

impl Deref for Records {
    type Target = BTreeMap<String, RunChangeRecord>;

    fn deref(&self) -> &Self::Target {
        &self.runs
    }
}

impl DerefMut for Records {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.runs
    }
}

impl Records {
    /// Note a stored run without reading it.
    pub(super) fn name(&mut self, run_key: String) {
        self.named.insert(run_key);
    }

    /// Read the stored runs `wanted` picks that were not read yet, without their bodies. A file
    /// that cannot be read counts as missing: the next capture writes the record again.
    pub(super) fn read_named(&mut self, root: &Path, wanted: impl Fn(&str) -> bool) {
        let picked: Vec<String> = self
            .named
            .iter()
            .filter(|run_key| wanted(run_key))
            .cloned()
            .collect();
        for run_key in picked {
            self.named.remove(&run_key);
            if self.runs.contains_key(&run_key) {
                continue;
            }
            if let Ok(record) = read(root, &run_key) {
                self.insert_unloaded(run_key, record);
            }
        }
    }

    /// Take in a record read from its file, without its bodies.
    fn insert_unloaded(&mut self, run_key: String, mut record: RunChangeRecord) {
        if drop_bodies(&mut record) {
            self.unloaded.insert(run_key.clone());
        }
        self.runs.insert(run_key, record);
    }

    /// Have the bodies of `run_keys` in memory, and let go of those used longest ago.
    pub(super) fn load(&mut self, root: &Path, run_keys: &[String]) {
        for run_key in run_keys {
            if self.unloaded.contains(run_key) {
                match read(root, run_key) {
                    Ok(record) => {
                        self.runs.insert(run_key.clone(), record);
                        self.unloaded.remove(run_key);
                    }
                    Err(error) => {
                        tracing::warn!(run_id = %run_key, %error, "the changes of a run could not be read back");
                        continue;
                    }
                }
            }
            self.recent.retain(|recent| recent != run_key);
            self.recent.push_back(run_key.clone());
        }
        let mut spare = self
            .recent
            .len()
            .saturating_sub(LOADED_RUNS.max(run_keys.len()));
        let mut kept = VecDeque::with_capacity(self.recent.len());
        for run_key in std::mem::take(&mut self.recent) {
            if spare == 0 || self.unsaved.contains(&run_key) {
                kept.push_back(run_key);
                continue;
            }
            spare -= 1;
            if self.runs.get_mut(&run_key).is_some_and(drop_bodies) {
                self.unloaded.insert(run_key);
            }
        }
        self.recent = kept;
    }

    /// Write one run to its file. A run without its bodies is never written over the file that
    /// still has them.
    pub(super) fn save(&mut self, root: &Path, run_key: &str) -> std::io::Result<()> {
        if self.unloaded.contains(run_key) {
            return Err(std::io::Error::other(
                "the stored changes of this run could not be read",
            ));
        }
        let Some(record) = self.runs.get(run_key) else {
            return Ok(());
        };
        let saved = persist(root, run_key, record);
        if !self.recent.iter().any(|recent| recent == run_key) {
            self.recent.push_back(run_key.to_string());
        }
        if saved.is_ok() {
            self.unsaved.remove(run_key);
        } else {
            self.unsaved.insert(run_key.to_string());
        }
        saved
    }

    pub(super) fn forget(&mut self, run_key: &str) {
        self.named.remove(run_key);
        self.runs.remove(run_key);
        self.unloaded.remove(run_key);
        self.unsaved.remove(run_key);
        self.recent.retain(|recent| recent != run_key);
    }
}

/// Drop the bodies of a record; whether it had any.
fn drop_bodies(record: &mut RunChangeRecord) -> bool {
    let mut dropped = false;
    for entry in record.entries.values_mut() {
        dropped |= !std::mem::take(&mut entry.diff).is_empty();
        if let Some(undo) = entry.undo.as_mut() {
            dropped |= !std::mem::take(&mut undo.body).is_empty();
        }
    }
    dropped
}

fn read(root: &Path, run_key: &str) -> std::io::Result<RunChangeRecord> {
    let bytes = std::fs::read(root.join(format!("{run_key}.bin")))?;
    bincode_deserialize(&bytes).map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(diff: &str) -> RunChangeRecord {
        let entry = serde_json::json!({
            "mutation_id": "m", "workspace_root": "/w", "path": "a.rs", "original_path": null,
            "classification": "tracked", "stage": "unstaged", "additions": 1, "deletions": 0,
            "diff": diff, "truncated": false, "anchor_status": "live", "anchor_offset": 0,
            "captured_at": "t", "fingerprint": "f", "size_bytes": 1, "modified_at": null,
            "undo": {"fingerprint": "f", "body": "before", "note": ""}, "last_error": null
        });
        let mut record = RunChangeRecord::default();
        record.entries.insert(
            "m".into(),
            serde_json::from_value(entry).expect("a stored entry"),
        );
        record
    }

    fn diff(records: &Records, run_key: &str) -> String {
        records[run_key].entries["m"].diff.clone()
    }

    #[test]
    fn old_runs_leave_memory_and_come_back_whole() {
        let folder = tempfile::tempdir().expect("folder");
        let mut records = Records::default();
        for n in 0..20 {
            let key = format!("s--{n}");
            records.load(folder.path(), std::slice::from_ref(&key));
            records.insert(key.clone(), record(&format!("+{n}")));
            records.save(folder.path(), &key).expect("saved");
        }
        assert_eq!(diff(&records, "s--0"), "");
        assert_eq!(diff(&records, "s--19"), "+19");
        assert_eq!(records["s--0"].entries["m"].path, "a.rs");

        records.load(folder.path(), &["s--0".to_string()]);
        assert_eq!(diff(&records, "s--0"), "+0");
        let undo = records["s--0"].entries["m"].undo.as_ref().expect("undo");
        assert_eq!(undo.body, "before");
    }

    #[test]
    fn a_run_that_could_not_be_written_stays_whole_and_one_without_bodies_is_not_written() {
        let folder = tempfile::tempdir().expect("folder");
        let missing = folder.path().join("missing");
        std::fs::write(&missing, b"a file, not a folder").expect("written");
        let mut records = Records::default();
        records.load(folder.path(), &["s--0".to_string()]);
        records.insert("s--0".into(), record("+only copy"));
        records.save(&missing, "s--0").expect_err("not a folder");
        let others: Vec<String> = (1..20).map(|n| format!("s--{n}")).collect();
        for key in &others {
            records.load(folder.path(), std::slice::from_ref(key));
        }
        assert_eq!(diff(&records, "s--0"), "+only copy");

        records.insert_unloaded("old--1".into(), record("+gone"));
        records
            .save(folder.path(), "old--1")
            .expect_err("nothing whole to write");
        assert!(!folder.path().join("old--1.bin").exists());
    }
}
