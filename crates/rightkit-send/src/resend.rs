//! What a sender keeps so a send can be tried again: a record per batch on disk, the plan built
//! from it, the content hashes that tie a retried file to the one first sent, and the claim that
//! stops two retries of one send. The host owns where the records live, how long they stay and
//! what its tag `A` on a batch is.

use crate::Entry;
use crate::proto::random_hex;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Serialize, Deserialize)]
pub struct SendRecord<A> {
    pub batch: String,
    pub transfer_id: String,
    pub device_id: String,
    pub paths: Vec<String>,
    pub clipboard: bool,
    pub files: Vec<FileRecord>,
    pub at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<A>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct FileRecord {
    pub name: String,
    pub size: u64,
    pub attempt: String,
    #[serde(default)]
    pub delivered: Option<String>,
    #[serde(default)]
    pub hash: Option<String>,
}

/// Remove the files in `dir` last written more than `keep` ago.
pub(crate) fn prune_older(dir: &Path, keep: Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > keep);
        if old {
            // A file that stays is met again at the next write.
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The send records, one file per batch.
pub struct Records {
    dir: PathBuf,
    keep: Duration,
    failed: fn(&str),
}

impl Records {
    /// `failed` is told the batch of a record that could not be written.
    pub fn new(dir: PathBuf, keep: Duration, failed: fn(&str)) -> Self {
        Records { dir, keep, failed }
    }

    /// Replace the batch's record and drop old ones. A folder that cannot be made, or an empty
    /// batch, is skipped.
    pub fn write<A: Serialize>(&self, record: &SendRecord<A>) {
        if std::fs::create_dir_all(&self.dir).is_err() || record.batch.is_empty() {
            return;
        }
        let path = self.dir.join(format!("{}.json", record.batch));
        let written = serde_json::to_vec(record)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                rightkit_fs::atomic_write_with(
                    &path,
                    rightkit_fs::AtomicOptions {
                        durable: false,
                        ..Default::default()
                    },
                    |file| file.write_all(&bytes),
                )
                .map_err(|e| e.to_string())
            });
        if written.is_err() {
            (self.failed)(&record.batch);
        }
        prune_older(&self.dir, self.keep);
    }

    /// The record whose latest transfer is `transfer_id`.
    pub fn of<A: DeserializeOwned>(&self, transfer_id: &str) -> Option<SendRecord<A>> {
        std::fs::read_dir(&self.dir)
            .ok()?
            .flatten()
            .filter_map(|e| {
                serde_json::from_slice::<SendRecord<A>>(&std::fs::read(e.path()).ok()?).ok()
            })
            .find(|r| r.transfer_id == transfer_id)
    }

    /// Mark file `index` of `batch` delivered. `sent` is the hash of the bytes that went; a
    /// different one than recorded drops the recorded hash.
    pub fn mark_delivered<A: Serialize + DeserializeOwned>(
        &self,
        batch: &str,
        index: usize,
        how: &str,
        sent: Option<&str>,
    ) {
        let path = self.dir.join(format!("{batch}.json"));
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        let Ok(mut record) = serde_json::from_slice::<SendRecord<A>>(&bytes) else {
            return;
        };
        if let Some(file) = record.files.get_mut(index) {
            file.delivered = Some(how.to_string());
            if let (Some(want), Some(sent)) = (&file.hash, sent) {
                if want != sent {
                    file.hash = None;
                }
            }
        }
        self.write(&record);
    }

    pub fn mark_all_delivered<A: Serialize + DeserializeOwned>(
        &self,
        transfer_id: &str,
        how: &str,
    ) {
        let Some(mut record) = self.of::<A>(transfer_id) else {
            return;
        };
        for file in &mut record.files {
            file.delivered = Some(how.to_string());
        }
        self.write(&record);
    }
}

/// How one batch is to be sent: its ids, what already arrived and the hashes to hold files to.
#[derive(Clone)]
pub struct SendPlan<A> {
    pub batch: String,
    pub attempts: Vec<String>,
    pub delivered: HashSet<usize>,
    pub hashes: Vec<Option<String>>,
    /// The hashes are still to be taken from the files.
    pub hash_new: bool,
    pub agent: Option<A>,
}

impl<A: Clone> SendPlan<A> {
    /// A first send of `files` files, with new ids.
    pub fn new(files: usize, agent: Option<A>, hash_new: bool) -> Self {
        SendPlan {
            batch: format!("b{}", random_hex(8)),
            attempts: (0..files).map(|_| random_hex(16)).collect(),
            delivered: HashSet::new(),
            hashes: Vec::new(),
            hash_new,
            agent,
        }
    }

    /// The plan that resumes `record`; `matched` is [`same_files`] of the files now on disk.
    pub fn resume(record: &SendRecord<A>, matched: &[usize]) -> Self {
        SendPlan {
            batch: record.batch.clone(),
            attempts: matched
                .iter()
                .map(|&j| record.files[j].attempt.clone())
                .collect(),
            delivered: matched
                .iter()
                .enumerate()
                .filter(|(_, j)| record.files[**j].delivered.is_some())
                .map(|(i, _)| i)
                .collect(),
            hashes: matched
                .iter()
                .map(|&j| record.files[j].hash.clone())
                .collect(),
            hash_new: false,
            agent: record.agent.clone(),
        }
    }

    pub fn record(
        &self,
        transfer_id: &str,
        device_id: &str,
        paths: Vec<String>,
        clipboard: bool,
        entries: &[Entry],
        at_ms: u64,
    ) -> SendRecord<A> {
        SendRecord {
            batch: self.batch.clone(),
            transfer_id: transfer_id.to_string(),
            device_id: device_id.to_string(),
            paths,
            clipboard,
            files: entries
                .iter()
                .enumerate()
                .map(|(i, e)| FileRecord {
                    name: e.name.clone(),
                    size: e.size,
                    attempt: self.attempts.get(i).cloned().unwrap_or_default(),
                    delivered: self.delivered.contains(&i).then(|| "saved".to_string()),
                    hash: self.hashes.get(i).cloned().flatten(),
                })
                .collect(),
            at_ms,
            agent: self.agent.clone(),
        }
    }

    /// Nothing of `record` is known to have arrived and every file is held to a hash, so the
    /// batch may still be sent whole another way.
    pub fn untouched(&self, record: &SendRecord<A>) -> bool {
        self.delivered.is_empty()
            && record.agent.is_none()
            && record.files.iter().all(|f| f.hash.is_some())
    }
}

/// Which recorded file each entry is, or `None` when the files are not the ones first sent. A
/// recorded hash must match; a file without one matches by name and size.
pub fn same_files<A>(entries: &[Entry], record: &SendRecord<A>) -> Option<Vec<usize>> {
    if entries.len() != record.files.len() {
        return None;
    }
    let mut used = vec![false; record.files.len()];
    let mut matched: Vec<Option<usize>> = vec![None; entries.len()];
    let mut hashes: Vec<Option<Option<String>>> = vec![None; entries.len()];
    for (n, entry) in entries.iter().enumerate() {
        for (i, f) in record.files.iter().enumerate() {
            let Some(want) = &f.hash else { continue };
            if used[i] || f.name != entry.name || f.size != entry.size {
                continue;
            }
            let got = hashes[n].get_or_insert_with(|| hash_entry(entry));
            if got.as_deref() == Some(want.as_str()) {
                used[i] = true;
                matched[n] = Some(i);
                break;
            }
        }
    }
    for (n, entry) in entries.iter().enumerate() {
        if matched[n].is_some() {
            continue;
        }
        let at = record.files.iter().enumerate().position(|(i, f)| {
            !used[i] && f.hash.is_none() && f.name == entry.name && f.size == entry.size
        })?;
        used[at] = true;
        matched[n] = Some(at);
    }
    matched.into_iter().collect()
}

fn hash_entry(entry: &Entry) -> Option<String> {
    let mut reader = entry.open_reader().ok()?;
    rightkit_fs::digest::sha256_reader(&mut reader).ok()
}

/// The SHA-256 of every entry, or none at all when one cannot be read or together they are over
/// `budget` bytes.
pub fn content_hashes(entries: &[Entry], budget: u64) -> Vec<Option<String>> {
    if entries.iter().map(|e| e.size).sum::<u64>() > budget {
        return Vec::new();
    }
    let mut hashes = Vec::with_capacity(entries.len());
    for entry in entries {
        match hash_entry(entry) {
            Some(hash) => hashes.push(Some(hash)),
            None => return Vec::new(),
        }
    }
    hashes
}

struct SentState {
    hasher: Mutex<Option<rightkit_fs::digest::Sha256Hasher>>,
    out: Mutex<Option<String>>,
}

/// The hash of the bytes a send actually read.
#[derive(Clone)]
pub struct SentHash(Arc<SentState>);

impl Default for SentHash {
    fn default() -> Self {
        SentHash(Arc::new(SentState {
            hasher: Mutex::new(Some(rightkit_fs::digest::Sha256Hasher::new())),
            out: Mutex::new(None),
        }))
    }
}

impl SentHash {
    pub fn finish(&self) {
        if let Some(hasher) = lock(&self.0.hasher).take() {
            *lock(&self.0.out) = Some(hasher.finalize());
        }
    }

    /// The hash, once finished; taken once.
    pub fn take(&self) -> Option<String> {
        lock(&self.0.out).take()
    }

    /// Read `inner` through the hash; it finishes at `expected` bytes or at the end.
    pub fn reader(&self, inner: Box<dyn Read + Send>, expected: u64) -> Box<dyn Read + Send> {
        Box::new(HashingReader {
            inner,
            state: self.clone(),
            expected,
            count: 0,
        })
    }
}

struct HashingReader {
    inner: Box<dyn Read + Send>,
    state: SentHash,
    expected: u64,
    count: u64,
}

impl Read for HashingReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n == 0 {
            self.state.finish();
        } else {
            if let Some(hasher) = lock(&self.state.0.hasher).as_mut() {
                hasher.update(&buf[..n]);
            }
            self.count += n as u64;
            if self.count >= self.expected {
                self.state.finish();
            }
        }
        Ok(n)
    }
}

/// The sends being retried.
pub struct Claims(Mutex<Option<HashSet<String>>>);

impl Claims {
    pub const fn new() -> Self {
        Claims(Mutex::new(None))
    }

    /// `None` while another claim on `transfer_id` is held.
    pub fn take(&'static self, transfer_id: &str) -> Option<Claim> {
        lock(&self.0)
            .get_or_insert_with(HashSet::new)
            .insert(transfer_id.to_string())
            .then(|| Claim(self, transfer_id.to_string()))
    }
}

impl Default for Claims {
    fn default() -> Self {
        Claims::new()
    }
}

/// Held while a send is retried; freed on drop.
pub struct Claim(&'static Claims, String);

impl Drop for Claim {
    fn drop(&mut self) {
        if let Some(set) = lock(&self.0.0).as_mut() {
            set.remove(&self.1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(files: Vec<FileRecord>) -> SendRecord<String> {
        SendRecord {
            batch: "b1".into(),
            transfer_id: "t1".into(),
            device_id: "d".into(),
            paths: Vec::new(),
            clipboard: false,
            files,
            at_ms: 1,
            agent: None,
        }
    }

    fn file(name: &str, hash: Option<&str>) -> FileRecord {
        FileRecord {
            name: name.into(),
            size: 1,
            attempt: format!("a-{name}"),
            delivered: None,
            hash: hash.map(str::to_string),
        }
    }

    #[test]
    fn a_record_keeps_its_fields_and_leaves_out_an_absent_tag() {
        let text = serde_json::to_string(&record(vec![file("a", None)])).unwrap();
        assert_eq!(
            text,
            r#"{"batch":"b1","transfer_id":"t1","device_id":"d","paths":[],"clipboard":false,"files":[{"name":"a","size":1,"attempt":"a-a","delivered":null,"hash":null}],"at_ms":1}"#
        );
    }

    #[test]
    fn a_delivery_with_other_bytes_drops_the_hash() {
        let dir = std::env::temp_dir().join(format!("rk-send-records-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let records = Records::new(dir.clone(), Duration::from_secs(60), |batch| {
            panic!("{batch}")
        });
        records.write(&record(vec![file("a", Some("x")), file("b", Some("y"))]));
        records.mark_delivered::<String>("b1", 0, "saved", Some("z"));
        let held = records.of::<String>("t1").unwrap();
        assert_eq!(held.files[0].hash, None);
        assert_eq!(held.files[0].delivered.as_deref(), Some("saved"));
        records.mark_all_delivered::<String>("t1", "lan");
        let held = records.of::<String>("t1").unwrap();
        assert!(
            held.files
                .iter()
                .all(|f| f.delivered.as_deref() == Some("lan"))
        );
        let plan = SendPlan::resume(&held, &[1, 0]);
        assert_eq!(plan.attempts, ["a-b", "a-a"]);
        assert_eq!(plan.delivered.len(), 2);
        assert!(!plan.untouched(&held));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_claim_is_single_until_dropped() {
        static CLAIMS: Claims = Claims::new();
        let held = CLAIMS.take("t").unwrap();
        assert!(CLAIMS.take("t").is_none());
        drop(held);
        assert!(CLAIMS.take("t").is_some());
    }

    #[test]
    fn the_sent_hash_finishes_at_the_expected_length() {
        let sent = SentHash::default();
        let mut reader = sent.reader(Box::new(std::io::Cursor::new(b"abc".to_vec())), 3);
        let mut out = [0u8; 3];
        reader.read_exact(&mut out).unwrap();
        assert_eq!(
            sent.take().as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
    }
}
