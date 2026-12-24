//! Append-only, hash-chained decision ledger.
//!
//! Every accepted or rejected editorial decision (cut, retake, caption, reframe
//! approval, colour, audio, package) is one JSON line in
//! `<project>/feedback/ledger.v1.jsonl`, recorded with its evidence, actor, time
//! and the timeline revision hash it was made against. Each entry carries the
//! BLAKE3 of the previous entry, so an edit, a reordering or a removal from the
//! middle of history is detected by [`Ledger::verify`]. Appends are idempotent
//! per `client_request_id`, and refuse to extend a broken chain.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use rightkit_video_project::Project;
use serde::{Deserialize, Serialize};

use crate::error::LedgerError;

pub const LEDGER_SCHEMA_VERSION: u32 = 1;
pub const LEDGER_FILE: &str = "feedback/ledger.v1.jsonl";
/// `prev_hash` of the first entry.
pub const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

const LOCK_FILE: &str = "feedback/.ledger.lock";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionKind {
    Cut,
    Retake,
    Caption,
    Reframe,
    Colour,
    Audio,
    Package,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Accepted,
    Rejected,
    Acknowledged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    User,
    Agent,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    pub kind: ActorKind,
    pub id: String,
}

impl Actor {
    pub fn agent(id: impl Into<String>) -> Self {
        Self {
            kind: ActorKind::Agent,
            id: id.into(),
        }
    }
}

/// One piece of evidence behind a decision (a waveform, a frame, a QA report, a transcript).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    /// Free vocabulary, e.g. `transcript`, `waveform`, `frame`, `qa_report`.
    pub kind: String,
    /// Project-relative path, id, or other stable reference.
    pub reference: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blake3: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// What a caller supplies. Id, sequence, time and chain fields are assigned on append.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionInput {
    pub kind: DecisionKind,
    pub verdict: Verdict,
    /// What was decided on, e.g. `clip:c3`, `captions:reels`, `package:final`.
    pub subject: String,
    /// Short reason code or sentence.
    pub reason: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    pub actor: Actor,
    /// Timeline revision hash the decision was made against; filled from the
    /// project head by [`Ledger::append_for_project`] when absent.
    #[serde(default)]
    pub timeline_revision: Option<String>,
    /// Deliverable the decision applies to (e.g. `reels`); `None` means any.
    #[serde(default)]
    pub format: Option<String>,
    /// The concrete choices that were accepted or rejected, by axis, e.g.
    /// `{"cut_preset": "tight", "duck_db": "-12"}`. The preference recommender
    /// learns from these.
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    /// Retry key: re-appending the same id returns the existing entry.
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerEntry {
    pub schema_version: u32,
    pub seq: u64,
    /// `dec-000001` style id, unique within one ledger.
    pub id: String,
    /// RFC 3339 UTC.
    pub ts: String,
    pub project_id: String,
    pub kind: DecisionKind,
    pub verdict: Verdict,
    pub subject: String,
    pub reason: String,
    pub note: Option<String>,
    pub evidence: Vec<Evidence>,
    pub actor: Actor,
    pub timeline_revision: Option<String>,
    pub format: Option<String>,
    pub params: BTreeMap<String, String>,
    pub client_request_id: Option<String>,
    pub prev_hash: String,
    /// BLAKE3 hex of this entry serialized with `hash` empty.
    pub hash: String,
}

impl LedgerEntry {
    fn compute_hash(&self) -> String {
        let mut bare = self.clone();
        bare.hash = String::new();
        let bytes = serde_json::to_vec(&bare).expect("ledger entry serializes");
        rightkit_fs::digest::blake3_bytes(&bytes)
    }
}

/// An entry with its replay status.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LedgerView {
    #[serde(flatten)]
    pub entry: LedgerEntry,
    /// A later entry of the same kind on the same subject replaced this one.
    pub superseded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChainReport {
    pub entries: u64,
    /// Hash of the last entry (`GENESIS_HASH` when empty).
    pub head_hash: String,
    pub ok: bool,
    /// First broken `seq`, with the reason.
    pub broken_at: Option<(u64, String)>,
}

pub struct Ledger {
    dir: PathBuf,
    project_id: String,
    lock_label: &'static str,
}

impl Ledger {
    pub fn open(
        project_dir: &Path,
        project_id: impl Into<String>,
        lock_label: &'static str,
    ) -> Self {
        Self {
            dir: project_dir.to_path_buf(),
            project_id: project_id.into(),
            lock_label,
        }
    }

    pub fn for_project(project: &Project, lock_label: &'static str) -> Self {
        Self::open(&project.dir, project.meta.id.clone(), lock_label)
    }

    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(LEDGER_FILE)
    }

    /// Appends one decision, stamping the timeline head revision from `project`
    /// when the input has none.
    pub fn append_for_project(
        project: &Project,
        lock_label: &'static str,
        mut input: DecisionInput,
        now: DateTime<Utc>,
    ) -> Result<LedgerEntry, LedgerError> {
        if input.timeline_revision.is_none() {
            input.timeline_revision = Some(project.store.head_hash());
        }
        Self::for_project(project, lock_label).append(input, now)
    }

    fn read_entries(&self) -> Result<Vec<LedgerEntry>, LedgerError> {
        let path = self.path();
        if !path.is_file() {
            return Ok(Vec::new());
        }
        let file = File::open(&path)
            .map_err(|e| LedgerError::io(format!("opening {}", path.display()), e))?;
        let mut out = Vec::new();
        for (n, line) in BufReader::new(file).lines().enumerate() {
            let line =
                line.map_err(|e| LedgerError::io(format!("reading {}", path.display()), e))?;
            if line.trim().is_empty() {
                continue;
            }
            let entry: LedgerEntry =
                serde_json::from_str(&line).map_err(|e| LedgerError::ChainBroken {
                    seq: n as u64 + 1,
                    detail: format!("line {} is not a ledger entry: {e}", n + 1),
                })?;
            out.push(entry);
        }
        Ok(out)
    }

    fn check_chain(entries: &[LedgerEntry]) -> ChainReport {
        let mut prev = GENESIS_HASH.to_string();
        for (i, e) in entries.iter().enumerate() {
            let expect_seq = i as u64 + 1;
            let broken = if e.seq != expect_seq {
                Some(format!("expected seq {expect_seq}"))
            } else if e.prev_hash != prev {
                Some("prev_hash does not match the previous entry".to_string())
            } else if e.compute_hash() != e.hash {
                Some("entry content does not match its hash".to_string())
            } else {
                None
            };
            if let Some(detail) = broken {
                return ChainReport {
                    entries: entries.len() as u64,
                    head_hash: prev,
                    ok: false,
                    broken_at: Some((e.seq, detail)),
                };
            }
            prev = e.hash.clone();
        }
        ChainReport {
            entries: entries.len() as u64,
            head_hash: prev,
            ok: true,
            broken_at: None,
        }
    }

    /// Verifies every hash link. A tampered, reordered or truncated-in-the-middle
    /// ledger reports `ok: false` with the first broken `seq`.
    pub fn verify(&self) -> Result<ChainReport, LedgerError> {
        match self.read_entries() {
            Ok(entries) => Ok(Self::check_chain(&entries)),
            Err(LedgerError::ChainBroken { seq, detail }) => Ok(ChainReport {
                entries: 0,
                head_hash: GENESIS_HASH.into(),
                ok: false,
                broken_at: Some((seq, detail)),
            }),
            Err(e) => Err(e),
        }
    }

    /// Appends one decision (idempotent per `client_request_id`).
    pub fn append(
        &self,
        input: DecisionInput,
        now: DateTime<Utc>,
    ) -> Result<LedgerEntry, LedgerError> {
        if input.subject.trim().is_empty() {
            return Err(LedgerError::BadInput("decision subject is empty".into()));
        }
        if input.reason.trim().is_empty() {
            return Err(LedgerError::BadInput("decision reason is empty".into()));
        }
        if input.actor.id.trim().is_empty() {
            return Err(LedgerError::BadInput("decision actor id is empty".into()));
        }
        let lock_path = self.dir.join(LOCK_FILE);
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| LedgerError::io(format!("creating {}", parent.display()), e))?;
        }
        let _lock = rightkit_fs::FileLock::acquire_kind(
            &lock_path,
            rightkit_fs::LockKind::Flock,
            &rightkit_fs::LockOptions {
                timeout: Duration::from_secs(2),
                poll: Duration::from_millis(20),
                label: self.lock_label.into(),
            },
        )
        .map_err(|e| match e {
            rightkit_fs::FsError::Locked { .. } | rightkit_fs::FsError::LockTimeout { .. } => {
                LedgerError::Busy(lock_path.display().to_string())
            }
            other => LedgerError::io(format!("locking {}", lock_path.display()), other.into()),
        })?;
        let entries = self.read_entries()?;
        let report = Self::check_chain(&entries);
        if let Some((seq, detail)) = report.broken_at {
            return Err(LedgerError::ChainBroken { seq, detail });
        }
        if let Some(id) = input.client_request_id.as_deref().filter(|s| !s.is_empty()) {
            if let Some(existing) = entries
                .iter()
                .find(|e| e.client_request_id.as_deref() == Some(id))
            {
                return Ok(existing.clone());
            }
        }
        let seq = entries.len() as u64 + 1;
        let mut entry = LedgerEntry {
            schema_version: LEDGER_SCHEMA_VERSION,
            seq,
            id: format!("dec-{seq:06}"),
            ts: now.to_rfc3339_opts(SecondsFormat::Secs, true),
            project_id: self.project_id.clone(),
            kind: input.kind,
            verdict: input.verdict,
            subject: input.subject,
            reason: input.reason,
            note: input.note,
            evidence: input.evidence,
            actor: input.actor,
            timeline_revision: input.timeline_revision,
            format: input.format,
            params: input.params,
            client_request_id: input.client_request_id.filter(|s| !s.is_empty()),
            prev_hash: report.head_hash,
            hash: String::new(),
        };
        entry.hash = entry.compute_hash();
        let mut line = serde_json::to_string(&entry).expect("ledger entry serializes");
        line.push('\n');
        let path = self.path();
        rightkit_fs::append_record(
            &path,
            line.as_bytes(),
            rightkit_fs::AppendOptions::default(),
        )
        .map_err(|e| LedgerError::io(format!("writing {}", path.display()), e.into()))?;
        Ok(entry)
    }

    /// All entries in order, each flagged with whether a later entry superseded it.
    pub fn replay(&self) -> Result<Vec<LedgerView>, LedgerError> {
        let entries = self.read_entries()?;
        let mut last: HashMap<(DecisionKind, String), u64> = HashMap::new();
        for e in &entries {
            last.insert((e.kind, e.subject.clone()), e.seq);
        }
        Ok(entries
            .into_iter()
            .map(|entry| {
                let superseded = last.get(&(entry.kind, entry.subject.clone())) != Some(&entry.seq);
                LedgerView { entry, superseded }
            })
            .collect())
    }
}
