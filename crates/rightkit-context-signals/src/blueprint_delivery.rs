use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use rightkit_repo_graph::agent_line::{lines_enabled, render, AgentLine, Recipient};
use rightkit_repo_graph::change_baseline::{ChangeBaseline, ChangeRecord, ProblemInputs};
use rightkit_repo_graph::change_delivery::{evaluate, AnalysisInput, AnalysisOutcome};
use rightkit_repo_graph::delivery_event::{decide, ShowDecision};
use rightkit_repo_graph::diagnostic_problem::{AnalysisStatus, Problem};
use rightkit_repo_graph::hook::{HookDirs, Mode};
use rightkit_repo_graph::shared_regression::WorkItem;
use rightkit_repo_graph::suppression_detect::{DetectedSuppression, SuppressionReceipt};
use rightkit_repo_graph::work_condition::{Condition, PassVerdict, Waiver};
use rightkit_repo_graph::work_store::{WorkStore, WorkStoreError};

pub const DEFAULT_WINDOW_MS: u64 = 600_000;
pub const DEFAULT_BATCH: usize = 64;

pub fn work_store_path(repository_root: &Path) -> PathBuf {
    // The work store lives under the host's state root, never inside the repository.
    rightkit_repo_graph::graph_dir::set_state_root(crate::paths::state_root());
    rightkit_repo_graph::graph_dir::repo_state_dir(repository_root)
        .join("work")
        .join("work.db")
}

pub fn effective_hook_mode(state_root: &Path) -> Mode {
    HookDirs::new(state_root).effective_mode()
}

pub struct AnalysisRequest<'a> {
    pub change_id: &'a str,
    pub generation: u64,
    pub after: &'a [Problem],
    pub status: AnalysisStatus,
    pub suppressions: &'a [DetectedSuppression],
    pub work_items: &'a [WorkItem],
    pub reverted_changes: &'a [String],
    pub inputs_of: &'a dyn Fn(&Problem) -> ProblemInputs,
    pub window_ms: u64,
    pub now_ms: u64,
}

pub struct ChangeStart<'a> {
    pub session: &'a str,
    pub agent: &'a str,
    pub work_id: &'a str,
    pub files: Vec<String>,
    pub sequence: u64,
    pub baseline: Vec<Problem>,
    pub now_ms: u64,
}

pub struct DeliverRequest<'a> {
    pub subscriber: &'a str,
    pub session: &'a str,
    pub work_id: Option<&'a str>,
    pub hook_mode: Mode,
    pub epoch: u64,
    pub limit: usize,
    pub not_before_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    pub gated: bool,
    pub lines: Vec<AgentLine>,
    pub through_seq: u64,
    pub already_shown: usize,
}

pub struct BlueprintDelivery {
    repository: String,
    store: Mutex<WorkStore>,
}

impl BlueprintDelivery {
    pub fn open(repository_root: &Path) -> Result<Self, WorkStoreError> {
        let store = WorkStore::open(&work_store_path(repository_root))?;
        Ok(Self {
            repository: repository_root.to_string_lossy().into_owned(),
            store: Mutex::new(store),
        })
    }

    fn store(&self) -> MutexGuard<'_, WorkStore> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn begin_change(&self, start: ChangeStart<'_>) -> Result<ChangeRecord, WorkStoreError> {
        let record = ChangeRecord {
            change_id: ChangeRecord::derive_id(
                &self.repository,
                start.session,
                start.agent,
                start.sequence,
                start.now_ms,
            ),
            repository: self.repository.clone(),
            work_id: start.work_id.to_owned(),
            session: start.session.to_owned(),
            agent: start.agent.to_owned(),
            files: start.files,
            at_ms: start.now_ms,
        };
        let baseline = ChangeBaseline {
            change_id: record.change_id.clone(),
            repository: self.repository.clone(),
            work_id: record.work_id.clone(),
            problems: start.baseline,
            taken_at_ms: start.now_ms,
        };
        self.store().record_change(&record, &baseline)?;
        Ok(record)
    }

    pub fn complete_analysis(
        &self,
        request: &AnalysisRequest<'_>,
    ) -> Result<Option<AnalysisOutcome>, WorkStoreError> {
        let store = self.store();
        let Some((change, baseline)) = store.change(request.change_id)? else {
            return Ok(None);
        };
        let window = store.window(
            &self.repository,
            change.at_ms.saturating_sub(request.window_ms),
        )?;
        let open = store.open_conditions(&self.repository)?;
        let outcome = evaluate(&AnalysisInput {
            repository: &self.repository,
            generation: request.generation,
            change: &change,
            baseline: &baseline,
            window: &window,
            after: request.after,
            status: request.status,
            suppressions: request.suppressions,
            work_items: request.work_items,
            open_conditions: &open.readable,
            reverted_changes: request.reverted_changes,
            inputs_of: request.inputs_of,
            now_ms: request.now_ms,
        });
        for event in &outcome.events {
            store.append_event(event)?;
        }
        for condition in outcome.opened.iter().chain(outcome.closed.iter()) {
            store.upsert_condition(condition)?;
        }
        Ok(Some(outcome))
    }

    pub fn deliver(&self, request: &DeliverRequest<'_>) -> Result<Delivery, WorkStoreError> {
        if !lines_enabled(request.hook_mode) {
            return Ok(Delivery {
                gated: true,
                lines: Vec::new(),
                through_seq: 0,
                already_shown: 0,
            });
        }
        let store = self.store();
        let entries = store.read_after(request.subscriber, request.limit)?;
        let mut lines = Vec::new();
        let mut already_shown = 0;
        let mut through_seq = 0;
        for entry in &entries {
            through_seq = entry.seq;
            if entry.event.at_ms < request.not_before_ms {
                continue;
            }
            let shown = store.shown_epoch(request.subscriber, &entry.event.id)?;
            if decide(shown, request.epoch) == ShowDecision::Drop {
                already_shown += 1;
                continue;
            }
            let touches_inputs = match (request.work_id, &entry.event.problem) {
                (Some(work_id), Some(problem)) => {
                    store.has_open_condition(work_id, &problem.fingerprint())?
                }
                _ => false,
            };
            let recipient = Recipient {
                session: request.session,
                touches_inputs,
            };
            if let Some(line) = render(&entry.event, &recipient) {
                lines.push(line);
            }
        }
        Ok(Delivery {
            gated: false,
            lines,
            through_seq,
            already_shown,
        })
    }

    pub fn confirm_shown(
        &self,
        subscriber: &str,
        line: &AgentLine,
        epoch: u64,
        now_ms: u64,
    ) -> Result<(), WorkStoreError> {
        self.store()
            .record_shown(subscriber, &line.event_id, epoch, now_ms)
    }

    pub fn confirm_ids(
        &self,
        subscriber: &str,
        event_ids: &[String],
        through_seq: u64,
        epoch: u64,
        now_ms: u64,
    ) -> Result<(), WorkStoreError> {
        let store = self.store();
        for id in event_ids {
            store.record_shown(subscriber, id, epoch, now_ms)?;
        }
        store.acknowledge(subscriber, through_seq, now_ms)
    }

    pub fn acknowledge(
        &self,
        subscriber: &str,
        through_seq: u64,
        now_ms: u64,
    ) -> Result<(), WorkStoreError> {
        self.store().acknowledge(subscriber, through_seq, now_ms)
    }

    pub fn pass_verdict(&self, work_id: &str) -> Result<PassVerdict, WorkStoreError> {
        self.store().pass_verdict(work_id)
    }

    pub fn open_conditions(&self) -> Result<Vec<Condition>, WorkStoreError> {
        Ok(self.store().open_conditions(&self.repository)?.readable)
    }

    pub fn waive(&self, waiver: &Waiver) -> Result<Condition, WorkStoreError> {
        self.store().record_waiver(waiver)
    }
}

pub fn suppression_receipt_lines(receipts: &[SuppressionReceipt]) -> Vec<String> {
    receipts
        .iter()
        .filter_map(|receipt| serde_json::to_string(receipt).ok())
        .collect()
}
