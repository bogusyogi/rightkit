//! What a run keeps while it waits for the owner: one owner-only JSON file per task and part, under a folder the host names.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::receipts::finished_calls;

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
}
