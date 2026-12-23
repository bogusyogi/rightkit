//! The work links and durable waits of a host, kept in one private JSON file. The path, the switch
//! that turns the feature on and the event that reports a decision are the host's.

use std::io::ErrorKind;
use std::path::Path;
use std::sync::Mutex;

use rightkit_agent_task_contract::principal::check_id;
use rightkit_agent_task_contract::responsibility::{DurableWait, WaitDecision, WorkLinks, WorkRef};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkJournal {
    #[serde(default)]
    pub links: Vec<WorkLinks>,
    #[serde(default)]
    pub waits: Vec<WaitRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitRecord {
    pub wait: DurableWait,
    #[serde(default)]
    pub cancelled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub satisfied_event_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<WaitDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at_ms: Option<i64>,
}

/// One lock over the file; a host keeps one of these for the file's lifetime.
#[derive(Debug, Default)]
pub struct WorkStore {
    lock: Mutex<()>,
}

impl WorkStore {
    pub const fn new() -> WorkStore {
        WorkStore {
            lock: Mutex::new(()),
        }
    }

    pub fn snapshot(&self, path: &Path) -> Result<WorkJournal, String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        load(path)
    }

    pub fn put_links(&self, path: &Path, links: WorkLinks) -> Result<(), String> {
        links.validate().map_err(|e| e.to_string())?;
        self.update(path, |journal| {
            journal.links.retain(|held| held.work != links.work);
            journal.links.push(links);
        })
    }

    pub fn put_wait(&self, path: &Path, wait: DurableWait) -> Result<(), String> {
        wait.validate().map_err(|e| e.to_string())?;
        self.update(path, |journal| {
            journal.waits.retain(|held| held.wait.work != wait.work);
            journal.waits.push(WaitRecord {
                wait,
                cancelled: false,
                satisfied_event_id: None,
                decision: None,
                decided_at_ms: None,
            });
        })
    }

    pub fn cancel_wait(&self, path: &Path, work: &WorkRef) -> Result<bool, String> {
        self.update(path, |journal| {
            open_wait(journal, work)
                .map(|held| held.cancelled = true)
                .is_some()
        })
    }

    pub fn mark_satisfied(
        &self,
        path: &Path,
        work: &WorkRef,
        event_id: &str,
    ) -> Result<bool, String> {
        check_id("event id", event_id).map_err(|e| e.to_string())?;
        self.update(path, |journal| {
            open_wait(journal, work)
                .map(|held| held.satisfied_event_id = Some(event_id.to_string()))
                .is_some()
        })
    }

    /// Decides every unsettled wait at `now_ms` and returns the ones whose decision changed.
    pub fn evaluate(
        &self,
        path: &Path,
        now_ms: i64,
    ) -> Result<Vec<(WorkRef, WaitDecision)>, String> {
        self.update(path, |journal| decide_all(journal, now_ms))
    }

    fn update<T>(
        &self,
        path: &Path,
        change: impl FnOnce(&mut WorkJournal) -> T,
    ) -> Result<T, String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut journal = load(path)?;
        let out = change(&mut journal);
        save(path, &journal)?;
        Ok(out)
    }
}

fn load(path: &Path) -> Result<WorkJournal, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(WorkJournal::default()),
        Err(error) => Err(error.to_string()),
    }
}

fn save(path: &Path, journal: &WorkJournal) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(journal).map_err(|e| e.to_string())?;
    rightkit_fs::atomic_write_private(path, &bytes).map_err(|e| e.to_string())
}

fn open_wait<'a>(journal: &'a mut WorkJournal, work: &WorkRef) -> Option<&'a mut WaitRecord> {
    journal
        .waits
        .iter_mut()
        .find(|held| held.wait.work == *work && !settled(held.decision))
}

fn settled(decision: Option<WaitDecision>) -> bool {
    matches!(
        decision,
        Some(
            WaitDecision::ResumeAfterRevalidation | WaitDecision::Expired | WaitDecision::Cancelled
        )
    )
}

fn decide_all(journal: &mut WorkJournal, now_ms: i64) -> Vec<(WorkRef, WaitDecision)> {
    let mut changed = Vec::new();
    for held in journal.waits.iter_mut().filter(|h| !settled(h.decision)) {
        let decision = held
            .wait
            .decide(now_ms, held.cancelled, held.satisfied_event_id.is_some());
        if held.decision == Some(decision) {
            continue;
        }
        held.decision = Some(decision);
        held.decided_at_ms = Some(now_ms);
        if decision == WaitDecision::ResumeAfterRevalidation {
            held.wait.last_event_id = held.satisfied_event_id.clone();
        }
        changed.push((held.wait.work.clone(), decision));
    }
    changed
}
