//! What the skills routes hold in place of the whole daemon state.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rightkit_agent_policy::WorkspaceTrust;

use crate::api_stores::{
    load_workspace_trust_store, parse_workspace_trust_label, WorkspaceTrustRecord,
    WorkspaceTrustStore,
};

/// The trust records a daemon holds: the file's, under this run's own `--trust-workspace` grants.
#[derive(Clone)]
pub struct WorkspaceTrustRecords {
    held: Arc<Mutex<WorkspaceTrustStore>>,
    path: PathBuf,
}

impl WorkspaceTrustRecords {
    pub fn new(held: Arc<Mutex<WorkspaceTrustStore>>, path: PathBuf) -> Self {
        Self { held, path }
    }

    /// The record that decides for `workspace_root`, after reading the trust file again: `trust`
    /// and a revoke write it while this process runs. The held copy becomes what the file says, so
    /// a record that is gone, or a file that cannot be read, grants nothing. A `--trust-workspace`
    /// grant is in memory only and stays over the file's record.
    pub fn record(&self, workspace_root: &str) -> Option<WorkspaceTrustRecord> {
        // Locked before the read, so an older read cannot land over a newer one.
        let mut store = self.held.lock().unwrap_or_else(|poisoned| {
            tracing::error!(
                mutex = "workspace_trust_store",
                "recovering from poisoned daemon mutex"
            );
            poisoned.into_inner()
        });
        let on_disk = load_workspace_trust_store(&self.path);
        store
            .projects
            .retain(|_, held| held.approved_by.as_deref() == Some("--trust-workspace"));
        for (key, record) in on_disk.projects {
            store.projects.entry(key).or_insert(record);
        }
        // Rule 60: the nearest recorded ancestor decides.
        rightkit_agent_config::nearest_trust_record(workspace_root, |key| {
            store.projects.get(key).cloned()
        })
    }

    pub fn trust_for(&self, workspace_root: &str) -> WorkspaceTrust {
        self.record(workspace_root)
            .and_then(|record| parse_workspace_trust_label(&record.trust))
            .unwrap_or(WorkspaceTrust::Untrusted)
    }
}

#[derive(Clone)]
pub struct SkillsCtx {
    pub skill_dirs: Vec<PathBuf>,
    pub trust: WorkspaceTrustRecords,
}
