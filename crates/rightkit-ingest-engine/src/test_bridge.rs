//! In-memory desktop for the module tests: rows with bodies, a job table and a record of
//! what the sync layer asked of the engine.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use rightkit_ingest_protocol::{HistoryRow, JobInfo, TranscriptDetail, TranscriptImport};

use crate::cloud_sync_bridge::EngineBridge;

#[derive(Default)]
struct State {
    rows: Vec<(String, String)>,
    jobs: BTreeMap<String, JobInfo>,
    unreadable: BTreeSet<String>,
    imported: Vec<TranscriptImport>,
    deleted: Vec<String>,
    submitted: Vec<JobInfo>,
    cancelled: Vec<String>,
    submit_error: Option<String>,
    history_error: Option<String>,
    import_error: Option<String>,
}

#[derive(Default)]
pub(crate) struct FakeBridge {
    state: Mutex<State>,
}

pub(crate) fn history_row(id: &str, created_at: &str) -> HistoryRow {
    serde_json::from_value(serde_json::json!({
        "id": id, "title": null, "url": format!("https://example.com/{id}"),
        "kind": "article", "created_at": created_at, "duration_s": null
    }))
    .unwrap_or_else(|e| panic!("history row fixture: {e}"))
}

impl FakeBridge {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn add_row(&self, id: &str, text: &str) {
        self.state().rows.push((id.to_string(), text.to_string()));
    }

    pub(crate) fn remove_row(&self, id: &str) {
        self.state().rows.retain(|(row, _)| row != id);
    }

    pub(crate) fn make_unreadable(&self, id: &str) {
        self.state().unreadable.insert(id.to_string());
    }

    pub(crate) fn set_job(&self, job: JobInfo) {
        self.state().jobs.insert(job.id.clone(), job);
    }

    pub(crate) fn fail_submit_with(&self, message: &str) {
        self.state().submit_error = Some(message.to_string());
    }

    pub(crate) fn fail_history_with(&self, message: &str) {
        self.state().history_error = Some(message.to_string());
    }

    pub(crate) fn fail_import_with(&self, message: &str) {
        self.state().import_error = Some(message.to_string());
    }

    pub(crate) fn imported(&self) -> Vec<TranscriptImport> {
        self.state().imported.clone()
    }

    pub(crate) fn deleted(&self) -> Vec<String> {
        self.state().deleted.clone()
    }

    pub(crate) fn submitted(&self) -> Vec<JobInfo> {
        self.state().submitted.clone()
    }

    pub(crate) fn cancelled(&self) -> Vec<String> {
        self.state().cancelled.clone()
    }

    pub(crate) fn row_ids(&self) -> Vec<String> {
        self.state().rows.iter().map(|(id, _)| id.clone()).collect()
    }
}

impl EngineBridge for FakeBridge {
    fn submit(&self, job: &JobInfo) -> Result<(), String> {
        let mut state = self.state();
        if let Some(message) = &state.submit_error {
            return Err(message.clone());
        }
        state.submitted.push(job.clone());
        state.jobs.insert(job.id.clone(), job.clone());
        Ok(())
    }

    fn cancel(&self, job_id: &str) -> Result<(), String> {
        self.state().cancelled.push(job_id.to_string());
        Ok(())
    }

    fn job(&self, job_id: &str) -> Result<Option<JobInfo>, String> {
        Ok(self.state().jobs.get(job_id).cloned())
    }

    fn transcript(&self, job_id: &str) -> Result<TranscriptDetail, String> {
        let state = self.state();
        if state.unreadable.contains(job_id) {
            return Err(format!("transcript {job_id} unreadable"));
        }
        let Some((_, text)) = state.rows.iter().find(|(id, _)| id == job_id) else {
            return Err(format!("no transcript {job_id}"));
        };
        serde_json::from_value(serde_json::json!({
            "id": job_id, "url": format!("https://example.com/{job_id}"), "kind": "article",
            "title": null, "text": text, "slides": [], "media_path": null,
            "media_meta": null, "media_action": null
        }))
        .map_err(|e| e.to_string())
    }

    fn history(&self) -> Result<Vec<HistoryRow>, String> {
        let state = self.state();
        if let Some(message) = &state.history_error {
            return Err(message.clone());
        }
        Ok(state
            .rows
            .iter()
            .map(|(id, _)| history_row(id, "1000"))
            .collect())
    }

    fn delete_transcript(&self, id: &str) -> Result<(), String> {
        let mut state = self.state();
        state.rows.retain(|(row, _)| row != id);
        state.deleted.push(id.to_string());
        Ok(())
    }

    fn import_transcript(&self, item: &TranscriptImport) -> Result<String, String> {
        let mut state = self.state();
        if let Some(message) = &state.import_error {
            return Err(message.clone());
        }
        state.imported.push(item.clone());
        if !state.rows.iter().any(|(id, _)| *id == item.item_id) {
            state.rows.push((item.item_id.clone(), item.text.clone()));
        }
        Ok(item.item_id.clone())
    }
}
