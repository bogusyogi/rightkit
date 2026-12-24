//! Project budgets as one app runs them: the switch over them, the two ledger files in its state
//! folder, the owner's approval of a budget and the seals on mandates.

use std::path::{Path, PathBuf};

use rightkit_owner_approvals::approval_sig::{check_mandate_seal, seal_mandate, Signed};
use serde_json::Value;

use super::{BudgetError, Mandates, Payable, ProjectBudgets, Result, Store};

/// Budgets are on unless the owner switched them off.
pub const SWITCH_DEFAULT: bool = true;

/// What the app supplies.
#[derive(Clone, Copy)]
pub struct BudgetHost {
    pub config: ProjectBudgets,
    /// The app's state folder.
    pub directory: fn() -> std::io::Result<PathBuf>,
    /// The budget ledger and the mandate journal in that folder.
    pub store_file: &'static str,
    pub mandates_file: &'static str,
    /// The state the app publishes, and the key of the budgets switch in its `settings`.
    pub published: fn(&Path) -> Option<Value>,
    pub switch_key: &'static str,
    /// What is said when budgets are switched off.
    pub off_message: &'static str,
    /// What the owner reads when asked to approve, from the budget's id and the budget.
    pub summary: fn(&str, &Value) -> String,
    /// Files the owner's approval of `(tool, bind, summary)`; the request id.
    pub file_act: fn(&str, &str, &str) -> Result<String>,
    /// Takes the owner's answer to the request `(tool, bind, request, summary)`.
    pub take_act: fn(&str, &str, &str, &str) -> Result<()>,
}

impl BudgetHost {
    pub fn enabled(&self) -> bool {
        let Ok(dir) = (self.directory)() else {
            return SWITCH_DEFAULT;
        };
        (self.published)(&dir)
            .and_then(|state| state["settings"][self.switch_key].as_bool())
            .unwrap_or(SWITCH_DEFAULT)
    }

    pub fn require_enabled(&self) -> Result<()> {
        if self.enabled() {
            Ok(())
        } else {
            Err(BudgetError::new("budgets_off", self.off_message))
        }
    }

    fn database(&self, name: &str) -> Result<PathBuf> {
        let dir = (self.directory)()
            .map_err(|e| BudgetError::new("storage", format!("state folder: {e}")))?;
        Ok(dir.join(name))
    }

    pub fn open(&self) -> Result<Store> {
        Store::open_at(&self.database(self.store_file)?, self.config)
    }

    fn mandates(&self) -> Result<Mandates> {
        Mandates::open_at(&self.database(self.mandates_file)?)
    }

    pub fn approval_request(&self, id: &str) -> Result<Value> {
        self.require_enabled()?;
        self.open()?
            .approval_request(id, self.summary, self.file_act)
    }

    pub fn approval_commit(&self, id: &str, request: &str) -> Result<Value> {
        self.require_enabled()?;
        self.open()?
            .approval_commit(id, request, self.summary, self.take_act)
    }

    pub fn mandate_propose(&self, fields: &Value, executor: &str) -> Result<Value> {
        self.require_enabled()?;
        self.mandates()?.propose(fields, executor)
    }

    /// Seals the mandate with the owner's signed answer.
    pub fn mandate_sign(&self, id: &str, signed: &Value) -> Result<Value> {
        self.require_enabled()?;
        self.mandates()?.sign(id, |mandate| {
            let signed = Signed::from_value(signed)?;
            seal_mandate(mandate, &signed)
        })
    }

    /// Reserves a payment under a mandate whose seal still checks.
    pub fn mandate_pay(&self, payable: &Payable<'_>, executor_reachable: bool) -> Result<Value> {
        self.require_enabled()?;
        self.mandates()?
            .pay(payable, executor_reachable, &|mandate| {
                check_mandate_seal(mandate)
            })
    }

    pub fn mandate_settle(&self, id: &str, effect_key: &str, actual_minor: u64) -> Result<Value> {
        self.mandates()?.settle(id, effect_key, actual_minor)
    }

    pub fn mandate_release(&self, id: &str, effect_key: &str) -> Result<Value> {
        self.mandates()?.release(id, effect_key)
    }
}
