//! Adapt shared journal rows to the host's device link replay protocol.

use std::sync::Arc;

use rightkit_job_queue::JobResult;
use rightkit_mesh::devicelink::link_inbound::{JournalFailure, RequestJournal, Submitted};
use rightkit_mesh::devicelink::{LinkError, ReplayEntry, ReplayOutcome, ReplayRecord, ReplayStore};
use serde_json::Value;

use rightkit_agent_task_journal::LinkSubmit as JournalSubmit;
use rightkit_agent_task_journal::{Journal, LinkEntry, LinkOutcome, LinkRecord, UNAVAILABLE_CODE};

pub fn error_code(error: &LinkError) -> Option<&'static str> {
    matches!(error, LinkError::ReplayStore(_)).then_some(UNAVAILABLE_CODE)
}

fn entry_in(entry: &ReplayEntry) -> LinkEntry {
    LinkEntry {
        request_id: entry.request_id.clone(),
        device_id: entry.device_id.clone(),
        pairing_id: entry.pairing_id.clone(),
        body_sha256: entry.body_sha256,
        issued_at_ms: entry.issued_at_ms,
        expires_at_ms: entry.expires_at_ms,
    }
}

fn entry_out(entry: LinkEntry) -> ReplayEntry {
    ReplayEntry {
        request_id: entry.request_id,
        device_id: entry.device_id,
        pairing_id: entry.pairing_id,
        body_sha256: entry.body_sha256,
        issued_at_ms: entry.issued_at_ms,
        expires_at_ms: entry.expires_at_ms,
    }
}

fn outcome_out(outcome: LinkOutcome) -> ReplayOutcome {
    match outcome {
        LinkOutcome::Accepted { task_id } => ReplayOutcome::Accepted { task_id },
        LinkOutcome::Refused { reason } => ReplayOutcome::Refused { reason },
    }
}

fn record_out(record: LinkRecord) -> ReplayRecord {
    ReplayRecord {
        entry: entry_out(record.entry),
        outcome: outcome_out(record.outcome),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LinkSubmit {
    Accepted(Value),
    Duplicate {
        outcome: ReplayOutcome,
        receipt: Option<Value>,
    },
    Mismatch,
}

impl From<JournalSubmit> for LinkSubmit {
    fn from(submit: JournalSubmit) -> LinkSubmit {
        match submit {
            JournalSubmit::Accepted(receipt) => LinkSubmit::Accepted(receipt),
            JournalSubmit::Duplicate { outcome, receipt } => LinkSubmit::Duplicate {
                outcome: outcome_out(outcome),
                receipt,
            },
            JournalSubmit::Mismatch => LinkSubmit::Mismatch,
        }
    }
}

pub trait JournalLink {
    fn submit_link(&self, body: &Value, entry: &ReplayEntry) -> JobResult<LinkSubmit>;

    fn record_link_refusal(&self, entry: &ReplayEntry, reason: &str) -> JobResult<LinkSubmit>;
}

impl JournalLink for Journal {
    fn submit_link(&self, body: &Value, entry: &ReplayEntry) -> JobResult<LinkSubmit> {
        Journal::submit_linked(self, body, &entry_in(entry)).map(LinkSubmit::from)
    }

    fn record_link_refusal(&self, entry: &ReplayEntry, reason: &str) -> JobResult<LinkSubmit> {
        Journal::record_linked_refusal(self, &entry_in(entry), reason).map(LinkSubmit::from)
    }
}

fn failure(error: rightkit_job_queue::JobError) -> JournalFailure {
    JournalFailure {
        code: error.code.to_string(),
        message: error.message.to_string(),
    }
}

fn unavailable() -> JournalFailure {
    JournalFailure {
        code: UNAVAILABLE_CODE.to_string(),
        message: "the task journal is not open".to_string(),
    }
}

impl RequestJournal for crate::shared::Inbound {
    fn record_refusal(&self, entry: &ReplayEntry, reason: &str) -> Result<(), JournalFailure> {
        self.p
            .journal
            .as_deref()
            .ok_or_else(unavailable)?
            .record_link_refusal(entry, reason)
            .map(drop)
            .map_err(failure)
    }

    fn submit_request(
        &self,
        body: &Value,
        entry: &ReplayEntry,
    ) -> Result<Submitted, JournalFailure> {
        let journal = self.p.journal.as_deref().ok_or_else(unavailable)?;
        match journal.submit_link(body, entry).map_err(failure)? {
            LinkSubmit::Accepted(receipt) => Ok(Submitted::Accepted(receipt)),
            LinkSubmit::Duplicate { outcome, receipt } => Ok(Submitted::Duplicate {
                outcome,
                receipt: receipt.unwrap_or(Value::Null),
            }),
            LinkSubmit::Mismatch => Ok(Submitted::Mismatch),
        }
    }
}

#[derive(Clone)]
pub struct JournalReplay {
    journal: Option<Arc<Journal>>,
}

impl JournalReplay {
    pub fn new(journal: Option<Arc<Journal>>) -> JournalReplay {
        JournalReplay { journal }
    }
}

impl ReplayStore for JournalReplay {
    fn lookup(&self, request_id: &str) -> Result<Option<ReplayRecord>, LinkError> {
        let Some(journal) = &self.journal else {
            return Err(LinkError::ReplayStore(
                "the task journal is not open".into(),
            ));
        };
        journal
            .link_row(request_id)
            .map(|row| row.map(record_out))
            .map_err(|e| LinkError::ReplayStore(e.code))
    }
}
