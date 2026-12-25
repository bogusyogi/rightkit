//! What a run keeps while it waits for the owner: one owner-only JSON file per task and part, under a folder the host names.

use std::path::{Path, PathBuf};

use rightkit_agent_task_contract::responsibility::{
    CancelCondition, CheckRef, DurableWait, WorkRef, DURABLE_WAIT_SCHEMA_VERSION,
};
use serde_json::{json, Value};

use crate::receipts::finished_calls;
use crate::Journal;

const PARTS: [&str; 4] = ["asked", "said", "answer", "sealed"];
const SAID_MAX_CHARS: usize = 4000;

/// The parked files under `dir`; `warn` hears a write or removal that failed, as `(step, error)`.
pub struct ParkedStore {
    pub dir: PathBuf,
    pub warn: fn(&str, String),
}

impl ParkedStore {
    pub fn path(&self, task_id: &str, part: &str) -> PathBuf {
        self.dir.join(format!("{task_id}.{part}.json"))
    }

    pub fn write(&self, task_id: &str, part: &str, value: &Value) -> bool {
        let path = self.path(task_id, part);
        let written = match path.parent() {
            Some(dir) => rightkit_fs::ensure_private_dir(dir)
                .map_err(|e| e.to_string())
                .and_then(|_| {
                    rightkit_fs::atomic_write_private(&path, value.to_string().as_bytes())
                        .map_err(|e| e.to_string())
                }),
            None => Err("no parent folder".to_string()),
        };
        written
            .map_err(|error| (self.warn)("parked_write_failed", error))
            .is_ok()
    }

    pub fn read(&self, task_id: &str, part: &str) -> Option<Value> {
        let text = std::fs::read_to_string(self.path(task_id, part)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn remove(&self, task_id: &str, part: &str) {
        match std::fs::remove_file(self.path(task_id, part)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                (self.warn)("parked_remove_failed", error.to_string());
            }
            _ => {}
        }
    }

    pub fn keep_said(&self, task_id: &str, said: &str) {
        let said: String = said.chars().take(SAID_MAX_CHARS).collect();
        self.write(task_id, "said", &json!(said));
    }

    pub fn forget(&self, task_id: &str) {
        for part in PARTS {
            self.remove(task_id, part);
        }
    }

    pub fn resumed(&self, task_id: &str) -> bool {
        self.path(task_id, "answer").exists()
    }

    /// What a resumed run is told, as data: what it asked and said, the calls its receipts show finished, and the answer.
    pub fn resume_context(&self, task_id: &str, receipts: &[&Path]) -> Option<Value> {
        let answer = self.read(task_id, "answer")?;
        Some(json!({
            "asked": self.read(task_id, "asked").map(|asked| asked["asked"].clone()),
            "saidWhenStopping": self.read(task_id, "said"),
            "callsAlreadyMade": finished_calls(receipts, task_id),
            "ownerAnswer": answer,
        }))
    }

    /// Whether the host's seal holds for a parked task. A live seal (`live`) is kept; after a resume, the kept proof
    /// of the same text and MAC stands in for one the running process can no longer check.
    pub fn seal_holds(
        &self,
        task_id: &str,
        text: &str,
        mac: &str,
        live: impl FnOnce(&str, &str) -> bool,
    ) -> bool {
        let proof = json!({ "text": text, "mac": mac });
        if live(text, mac) {
            self.write(task_id, "sealed", &proof);
            return true;
        }
        self.resumed(task_id) && self.read(task_id, "sealed") == Some(proof)
    }

    /// Hands the owner's `answer` to a task parked on a question and puts it back in the queue. `false`: not a task
    /// of this store, or the answer was not delivered. A cancelled task drops what was kept and counts as handled.
    /// `answered` runs after the task left the park; a failed unpark takes the answer back.
    pub fn resume(
        &self,
        journal: &Journal,
        task: &str,
        answer: &Value,
        answered: impl FnOnce(),
        unpark_failed: impl FnOnce(&str),
    ) -> bool {
        if !self.path(task, "asked").exists() {
            return false;
        }
        let status = match journal.status(task) {
            Ok(view) => view["status"].as_str().unwrap_or_default().to_string(),
            Err(_) => return false,
        };
        if status == "cancelled" {
            self.forget(task);
            return true;
        }
        if status != "waiting-user" || !self.write(task, "answer", answer) {
            return false;
        }
        match journal.unpark(task) {
            Ok(true) => {
                answered();
                true
            }
            Ok(false) => {
                self.remove(task, "answer");
                false
            }
            Err(error) => {
                self.remove(task, "answer");
                unpark_failed(&error.code);
                false
            }
        }
    }
}

/// Drops what was parked for `task` when a run ends, unless `keep` was set.
pub struct Leftovers<'a> {
    pub store: ParkedStore,
    pub task: &'a str,
    pub keep: bool,
}

impl Drop for Leftovers<'_> {
    fn drop(&mut self) {
        if !self.keep {
            self.store.forget(self.task);
        }
    }
}

/// The durable wait of a task parked on the question `request_id`; only the owner cancels it.
pub fn answer_wait(task_id: &str, request_id: &str) -> DurableWait {
    DurableWait {
        schema_version: DURABLE_WAIT_SCHEMA_VERSION,
        work: WorkRef::Task(task_id.to_string()),
        earliest_ms: None,
        latest_ms: None,
        cancel_when: vec![CancelCondition::Owner],
        satisfied_by: CheckRef {
            check_id: "needs.answered".to_string(),
            args: serde_json::Map::new(),
            target: Some(request_id.to_string()),
        },
        last_event_id: None,
        next_check_ms: None,
    }
}
