//! Private, resumable progress of a staged refresh, and the per-attempt record of it (work order
//! 02.3).
//!
//! A large delta stages every batch in one open transaction and publishes with one commit, so a
//! deadline rolls all of it back. What survives is kept here, beside the graph and never in it:
//! `refresh-progress/` holds a header naming the generation the stage started from and one file per
//! completed batch, with the paths and content hashes it was computed from and the deltas it wrote.
//! The next attempt over the same generation and plan applies that prefix inside its own single
//! transaction instead of extracting it again. The directory is written only under the
//! construction lease, capped in bytes, and deleted once the publishing commit lands. The graph
//! database is never copied, and named snapshots and findings baselines are never touched.
//!
//! `refresh-attempts.jsonl` keeps one line per attempt, the newest 100.

use std::cell::Cell;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::BlueprintError;
use crate::delta_store::FileDelta;
use crate::store_delta::DependentRepairsUpdate;

/// Layout version of the header and batch files; any other version is discarded whole.
pub(crate) const FORMAT_VERSION: u32 = 1;

/// Most bytes `refresh-progress/` may hold: a quarter of the partial-refresh budget.
pub(crate) const BYTE_BUDGET: u64 = crate::memory::PARTIAL_REFRESH_BYTE_BUDGET / 4;

/// Attempt lines `refresh-attempts.jsonl` keeps.
const ATTEMPTS_KEPT: usize = 100;

const HEADER_FILE: &str = "header.json";

pub(crate) fn progress_dir(root: &Path) -> PathBuf {
    crate::graph_dir::graph_dir(root).join("refresh-progress")
}

fn attempts_path(root: &Path) -> PathBuf {
    crate::graph_dir::graph_dir(root).join("refresh-attempts.jsonl")
}

fn batch_path(dir: &Path, index: usize) -> PathBuf {
    dir.join(format!("batch-{index:06}.json"))
}

/// The published generation a stage began from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BaseGeneration {
    pub generation_id: String,
    pub source_hash: String,
    pub sealed_at_unix_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Header {
    pub format_version: u32,
    pub base_generation: BaseGeneration,
    pub source_observation: Value,
    pub plan_digest: String,
}

impl Header {
    /// Whether progress written under `self` may be applied under `current`: same format, same
    /// base generation, same plan inputs and the same HEAD. The worktree's dirty state may differ,
    /// since every batch is checked against the content hashes of its own files.
    fn accepts(&self, current: &Header) -> bool {
        self.format_version == current.format_version
            && self.base_generation == current.base_generation
            && self.plan_digest == current.plan_digest
            && self.source_observation.get("head") == current.source_observation.get("head")
    }
}

/// One file of a batch and the content hash it was computed from (empty for a deleted file).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PathHash {
    pub path: String,
    pub content_hash: String,
}

/// What one batch wrote into the stage, enough to write it again without extracting.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BatchOutput {
    pub deltas: Vec<FileDelta>,
    pub dependent_repairs: Option<DependentRepairsUpdate>,
    pub source_aggregate: Option<Value>,
    pub deferred: usize,
    pub invalidated: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BatchRecord {
    pub index: usize,
    pub paths: Vec<PathHash>,
    /// Digest of this batch's identity chained to every batch before it, so a file written over a
    /// different prefix can never be taken for this one.
    pub chain: String,
    pub output: BatchOutput,
}

/// Digest of the inputs every batch of a plan shares.
pub(crate) struct PlanDigest(xxhash_rust::xxh3::Xxh3);

impl PlanDigest {
    pub(crate) fn new() -> Self {
        Self(xxhash_rust::xxh3::Xxh3::new())
    }

    pub(crate) fn field(&mut self, value: &str) {
        self.0.update(&(value.len() as u64).to_le_bytes());
        self.0.update(value.as_bytes());
    }

    pub(crate) fn finish(&self) -> String {
        format!("xxh128:{:032x}", self.0.digest128())
    }
}

fn next_chain(previous: &str, paths: &[PathHash]) -> String {
    let mut digest = PlanDigest::new();
    digest.field(previous);
    for entry in paths {
        digest.field(&entry.path);
        digest.field(&entry.content_hash);
    }
    digest.finish()
}

/// Fails a write that would pass its byte allowance, so an oversized batch is never left on disk.
struct Limited<'a, W> {
    inner: W,
    written: u64,
    allowance: u64,
    exceeded: &'a Cell<bool>,
}

impl<W: Write> Write for Limited<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let next = self.written.saturating_add(buf.len() as u64);
        if next > self.allowance {
            self.exceeded.set(true);
            return Err(io::Error::other("refresh progress budget reached"));
        }
        let count = self.inner.write(buf)?;
        self.written = self.written.saturating_add(count as u64);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// The saved prefix of one repository's staged refresh. Used only while the construction lease is
/// held.
pub(crate) struct Progress {
    dir: PathBuf,
    saved: usize,
    bytes: u64,
    chain: String,
    /// The chain before the batch `load` last returned, so rejecting that batch restores it.
    loaded: Option<(usize, String)>,
    saving: bool,
    reusing: bool,
}

impl Progress {
    /// Open the directory for a stage that starts under `header`: progress written under a header
    /// that does not accept it is deleted, and the header is written.
    pub(crate) fn open(root: &Path, header: Header) -> Result<Self, String> {
        let dir = progress_dir(root);
        let header_path = dir.join(HEADER_FILE);
        let seed = serde_json::to_string(&header.base_generation)
            .map_err(|error| error.to_string())?
            + &header.plan_digest;
        let existing = fs::read(&header_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Header>(&bytes).ok());
        let kept = existing.as_ref().is_some_and(|old| old.accepts(&header));
        if !kept {
            clear(root)?;
        }
        fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        if existing.as_ref() != Some(&header) {
            let bytes = serde_json::to_vec(&header).map_err(|error| error.to_string())?;
            rightkit_fs::atomic_write_private(&header_path, &bytes)
                .map_err(|error| error.to_string())?;
        }
        let mut progress = Self {
            dir,
            saved: 0,
            bytes: 0,
            chain: next_chain(&seed, &[]),
            loaded: None,
            saving: true,
            reusing: true,
        };
        progress.saved = progress.contiguous_batches();
        progress.remove_from(progress.saved);
        progress.bytes = directory_bytes(&progress.dir);
        progress.saving = progress.bytes < BYTE_BUDGET;
        Ok(progress)
    }

    /// Batches on disk that follow one another from the first.
    fn contiguous_batches(&self) -> usize {
        let mut count = 0;
        while batch_path(&self.dir, count).is_file() {
            count += 1;
        }
        count
    }

    /// Batches kept on disk.
    pub(crate) fn saved(&self) -> usize {
        self.saved
    }

    /// The saved output of batch `index`, when it is the next batch of the prefix being reused and
    /// was computed from exactly `paths` over exactly the batches before it. Any other answer ends
    /// reuse and discards this batch and every later one.
    pub(crate) fn load(&mut self, index: usize, paths: &[PathHash]) -> Option<BatchRecord> {
        if !self.reusing {
            return None;
        }
        if index >= self.saved {
            self.reusing = false;
            return None;
        }
        let record = fs::read(batch_path(&self.dir, index))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<BatchRecord>(&bytes).ok())
            .filter(|record| {
                record.index == index
                    && record.paths == paths
                    && record.chain == next_chain(&self.chain, paths)
            });
        match record {
            Some(record) => {
                self.loaded = Some((
                    index,
                    std::mem::replace(&mut self.chain, record.chain.clone()),
                ));
                Some(record)
            }
            None => {
                self.reject(index);
                None
            }
        }
    }

    /// Stop reusing and delete batch `index` and every batch after it.
    pub(crate) fn reject(&mut self, index: usize) {
        if let Some((loaded, previous)) = self.loaded.take() {
            if loaded >= index {
                self.chain = previous;
            }
        }
        self.reusing = false;
        self.saved = self.saved.min(index);
        self.remove_from(index);
        self.bytes = directory_bytes(&self.dir);
    }

    fn remove_from(&self, first: usize) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(index) = name
                .to_string_lossy()
                .strip_prefix("batch-")
                .and_then(|rest| rest.strip_suffix(".json"))
                .and_then(|digits| digits.parse::<usize>().ok())
            else {
                continue;
            };
            if index >= first {
                if let Err(error) = fs::remove_file(entry.path()) {
                    stderr_line!(
                        "blueprint refresh progress: cannot remove {}: {error}",
                        entry.path().display()
                    );
                }
            }
        }
    }

    /// Save the batch that just completed as the next batch of the prefix. `Ok(false)` when it was
    /// not saved because saving stopped or the byte budget would be passed; the prefix already
    /// saved is kept and nothing later is saved.
    pub(crate) fn save(
        &mut self,
        index: usize,
        paths: Vec<PathHash>,
        output: BatchOutput,
    ) -> Result<bool, String> {
        if !self.saving || index != self.saved {
            return Ok(false);
        }
        let chain = next_chain(&self.chain, &paths);
        let record = BatchRecord {
            index,
            paths,
            chain: chain.clone(),
            output,
        };
        let allowance = BYTE_BUDGET.saturating_sub(self.bytes);
        let exceeded = Cell::new(false);
        let mut size = 0u64;
        let written = rightkit_fs::atomic_write_with(
            &batch_path(&self.dir, index),
            rightkit_fs::AtomicOptions::private(),
            |file| {
                let mut writer = Limited {
                    inner: io::BufWriter::new(file),
                    written: 0,
                    allowance,
                    exceeded: &exceeded,
                };
                serde_json::to_writer(&mut writer, &record).map_err(io::Error::from)?;
                writer.flush()?;
                size = writer.written;
                Ok(())
            },
        );
        match written {
            Ok(()) => {
                self.saved += 1;
                self.bytes = self.bytes.saturating_add(size);
                self.chain = chain;
                Ok(true)
            }
            Err(_) if exceeded.get() => {
                self.saving = false;
                Ok(false)
            }
            Err(error) => {
                self.saving = false;
                Err(error.to_string())
            }
        }
    }
}

/// Delete the whole progress directory.
pub(crate) fn clear(root: &Path) -> Result<(), String> {
    match fs::remove_dir_all(progress_dir(root)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

fn directory_bytes(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| entry.metadata().ok())
                .filter(|metadata| metadata.is_file())
                .map(|metadata| metadata.len())
                .sum()
        })
        .unwrap_or(0)
}

/// What one run of the large-delta refresh reached, written as one line of
/// `refresh-attempts.jsonl` however it ends.
pub(crate) struct Attempt {
    root: PathBuf,
    id: String,
    started: Instant,
    deadline_ms: u64,
    phase: Cell<&'static str>,
    total: Cell<usize>,
    done: Cell<usize>,
    reused: Cell<usize>,
    remaining_files: Cell<usize>,
    rows: Cell<u64>,
    saved: Cell<usize>,
    published: Cell<bool>,
}

/// Failures that leave the stored generation as it was and say how far the run got.
fn is_preserving_failure(error: &BlueprintError) -> bool {
    [
        BlueprintError::deadline().code,
        BlueprintError::cancelled().code,
        "blueprint_construction_in_progress".to_owned(),
        "blueprint_incremental_deferred_memory_budget".to_owned(),
    ]
    .contains(&error.code)
}

impl Attempt {
    pub(crate) fn begin(root: &Path, request: &crate::api::BlueprintRequest) -> Self {
        static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self {
            root: root.to_path_buf(),
            id: format!(
                "{}-{}-{sequence}",
                std::process::id(),
                crate::engine::now_unix_ms()
            ),
            started: Instant::now(),
            deadline_ms: request.deadline_ms,
            phase: Cell::new("lease"),
            total: Cell::new(0),
            done: Cell::new(0),
            reused: Cell::new(0),
            remaining_files: Cell::new(0),
            rows: Cell::new(0),
            saved: Cell::new(0),
            published: Cell::new(false),
        }
    }

    pub(crate) fn reach(&self, phase: &'static str) {
        self.phase.set(phase);
    }

    pub(crate) fn planned(&self, batches: usize, files: usize) {
        self.total.set(batches);
        self.remaining_files.set(files);
    }

    pub(crate) fn batch_done(&self, files: usize, rows: u64, reused: bool) {
        self.done.set(self.done.get() + 1);
        if reused {
            self.reused.set(self.reused.get() + 1);
        }
        self.remaining_files
            .set(self.remaining_files.get().saturating_sub(files));
        self.rows.set(self.rows.get().saturating_add(rows));
    }

    pub(crate) fn set_saved(&self, batches: usize) {
        self.saved.set(batches);
    }

    /// The publishing commit landed: the stored generation is no longer the one the run began on.
    pub(crate) fn mark_published(&self) {
        self.published.set(true);
    }

    /// Complete the run's answer and write its line. A failure that left the stored generation as
    /// it was carries how far the run got.
    pub(crate) fn finish(
        &self,
        mut result: Result<Value, BlueprintError>,
    ) -> Result<Value, BlueprintError> {
        if result.is_ok() {
            self.phase.set("done");
        }
        if let Err(error) = &mut result {
            if !self.published.get() && is_preserving_failure(error) {
                let mut details = match error.details.take() {
                    Some(Value::Object(details)) => details,
                    _ => serde_json::Map::new(),
                };
                details.insert("preservedGeneration".into(), json!(true));
                details.insert("batchesDone".into(), json!(self.done.get()));
                details.insert("batchesTotal".into(), json!(self.total.get()));
                details.insert("progressSaved".into(), json!(self.saved.get()));
                details.insert("phase".into(), json!(self.phase.get()));
                error.details = Some(Value::Object(details));
            }
        }
        let line = json!({
            "at": crate::engine::now_unix_ms(),
            "attemptId": self.id,
            "kind": "incrementalBatches",
            "phase": self.phase.get(),
            "batchesTotal": self.total.get(),
            "batchesDone": self.done.get(),
            "batchesReused": self.reused.get(),
            "remainingFiles": self.remaining_files.get(),
            "rows": self.rows.get(),
            "deadlineMs": self.deadline_ms,
            "elapsedMs": u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX),
            "outcome": match (&result, self.published.get()) {
                (Err(_), _) => "error",
                (Ok(_), true) => "published",
                (Ok(_), false) => "nothing_staged",
            },
            "code": result.as_ref().err().map(|error| error.code.clone()),
            "preservedGeneration": result.is_err() && !self.published.get(),
            "progressSaved": self.saved.get(),
        });
        if let Err(message) = append_attempt(&self.root, &line) {
            stderr_line!("blueprint refresh attempt record: {message}");
        }
        result
    }
}

/// Add `line` to `refresh-attempts.jsonl`, keeping the newest `ATTEMPTS_KEPT` lines.
fn append_attempt(root: &Path, line: &Value) -> Result<(), String> {
    let path = attempts_path(root);
    let mut lines: Vec<String> = match fs::read_to_string(&path) {
        Ok(text) => text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(str::to_owned)
            .collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error.to_string()),
    };
    lines.push(line.to_string());
    let start = lines.len().saturating_sub(ATTEMPTS_KEPT);
    let mut text = lines[start..].join("\n");
    text.push('\n');
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    rightkit_fs::atomic_write_private(&path, text.as_bytes()).map_err(|error| error.to_string())
}

/// The newest line of `refresh-attempts.jsonl`, or null when there is none.
pub(crate) fn last_attempt(root: &Path) -> Value {
    fs::read_to_string(attempts_path(root))
        .ok()
        .and_then(|text| {
            text.lines()
                .rev()
                .find_map(|line| serde_json::from_str::<Value>(line).ok())
        })
        .unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, hash: &str) -> PathHash {
        PathHash {
            path: path.to_owned(),
            content_hash: hash.to_owned(),
        }
    }

    fn output() -> BatchOutput {
        BatchOutput {
            deltas: Vec::new(),
            dependent_repairs: None,
            source_aggregate: None,
            deferred: 0,
            invalidated: Vec::new(),
        }
    }

    fn open_at(dir: &Path) -> Progress {
        let saved = Progress::contiguous_batches_in(dir);
        Progress {
            dir: dir.to_path_buf(),
            saved,
            bytes: directory_bytes(dir),
            chain: next_chain("seed", &[]),
            loaded: None,
            saving: true,
            reusing: true,
        }
    }

    impl Progress {
        fn contiguous_batches_in(dir: &Path) -> usize {
            (0..)
                .take_while(|index| batch_path(dir, *index).is_file())
                .count()
        }
    }

    /// A batch `load` returned and the caller then rejects (its saved record was unusable) leaves
    /// the chain where it was, so the batch computed in its place is saved over the prefix before
    /// it and a later attempt accepts it.
    #[test]
    fn rejecting_a_loaded_batch_restores_the_chain() {
        let dir = std::env::temp_dir().join(format!("rk-progress-chain-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("progress directory");
        let first = vec![entry("a.rs", "h1")];
        let second = vec![entry("b.rs", "h2")];
        let mut writer = open_at(&dir);
        assert!(writer.save(0, first.clone(), output()).expect("save 0"));
        assert!(writer.save(1, second.clone(), output()).expect("save 1"));

        let mut reader = open_at(&dir);
        assert_eq!(reader.saved(), 2);
        assert!(reader.load(0, &first).is_some());
        assert!(reader.load(1, &second).is_some());
        // The caller finds batch 1 unusable after `load` accepted it.
        reader.reject(1);
        assert_eq!(reader.saved(), 1);
        let replacement = vec![entry("b.rs", "h3")];
        assert!(reader
            .save(1, replacement.clone(), output())
            .expect("save replacement"));

        let mut next = open_at(&dir);
        assert_eq!(next.saved(), 2);
        assert!(next.load(0, &first).is_some());
        assert!(
            next.load(1, &replacement).is_some(),
            "the replacement was saved over the wrong chain and is rejected"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
