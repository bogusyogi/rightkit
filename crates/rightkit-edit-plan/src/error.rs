use rightkit_video_project::ProjectError;
use serde::Serialize;
use thiserror::Error;

/// One problem found while validating an edit plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanIssue {
    /// Index of the offending op; `None` for plan-level problems.
    pub op: Option<usize>,
    pub code: String,
    pub message: String,
}

/// Every failure of the ledger and the plan; [`LedgerError::code`] is the stable machine code.
#[derive(Debug, Error)]
pub enum LedgerError {
    #[error("{0}")]
    BadInput(String),
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
    #[error("ledger chain is broken at seq {seq}: {detail}")]
    ChainBroken { seq: u64, detail: String },
    #[error("ledger is busy (lock held): {0}")]
    Busy(String),
    #[error("edit plan rejected: {}", .0.iter().map(|i| i.message.as_str()).collect::<Vec<_>>().join("; "))]
    PlanRejected(Vec<PlanIssue>),
    /// A plan application is unfinished or inconsistent and cannot be settled safely.
    #[error("edit plan {plan_id} needs recovery: {detail}")]
    PlanRecovery { plan_id: String, detail: String },
    /// The id already landed with another document.
    #[error("edit plan {0} was applied with other contents; submit the changed plan under a new plan_id")]
    PlanIdConflict(String),
    #[error("{0}")]
    Project(#[from] ProjectError),
}

impl LedgerError {
    pub fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            LedgerError::BadInput(_) => "bad_input",
            LedgerError::Io { .. } => "io_error",
            LedgerError::ChainBroken { .. } => "ledger_chain_broken",
            LedgerError::Busy(_) => "ledger_busy",
            LedgerError::PlanRejected(_) => "plan_rejected",
            LedgerError::PlanRecovery { .. } => "plan_recovery_required",
            LedgerError::PlanIdConflict(_) => "plan_id_conflict",
            LedgerError::Project(e) => e.code(),
        }
    }
}
