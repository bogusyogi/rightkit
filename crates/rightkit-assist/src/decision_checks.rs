//! Decision checks (R11 A2; Pulse intent-and-work `01` section 5): a check that takes a decision's
//! parameters, a check id with typed arguments, and a registry to find it by id. The arguments
//! arrive as `rightkit_agent_task_contract::responsibility::CheckRef`; each check states the
//! parameters it takes, and a reference whose arguments do not match is refused before the check
//! runs. Findings come back in the shape the attention Inbox takes, like the compiled-in checks.

use crate::checks::CheckInput;
use rightkit_agent_engine_attention::inbox::NewInboxItem;
use rightkit_agent_task_contract::responsibility::CheckRef;
use rightkit_time::Date;
use serde_json::{Map, Value};

/// The type of one argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    Text,
    Integer,
    Boolean,
    /// A day as `YYYY-MM-DD`.
    Date,
}

/// One parameter a decision check takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParamSpec {
    pub name: &'static str,
    pub kind: ParamKind,
    pub required: bool,
}

/// The function a decision check runs: the facts, the arguments and the target.
pub type DecisionCheckFn = fn(&CheckInput, &Map<String, Value>, Option<&str>) -> Vec<NewInboxItem>;

/// A check that takes a decision's parameters.
#[derive(Clone, Copy)]
pub struct DecisionCheck {
    pub id: &'static str,
    pub params: &'static [ParamSpec],
    /// Whether the check needs a `target` (for example a branch) on the reference.
    pub needs_target: bool,
    pub run: DecisionCheckFn,
}

/// Why a check reference cannot run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecisionCheckError {
    UnknownCheck(String),
    AlreadyRegistered(&'static str),
    MissingArgument(&'static str),
    UnknownArgument(String),
    WrongType {
        name: &'static str,
        expected: ParamKind,
    },
    MissingTarget,
}

impl std::fmt::Display for DecisionCheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownCheck(id) => write!(f, "no decision check is registered as {id:?}"),
            Self::AlreadyRegistered(id) => write!(f, "{id:?} is already registered"),
            Self::MissingArgument(name) => write!(f, "argument {name:?} is required"),
            Self::UnknownArgument(name) => {
                write!(f, "argument {name:?} is not one this check takes")
            }
            Self::WrongType { name, expected } => {
                write!(f, "argument {name:?} must be {expected:?}")
            }
            Self::MissingTarget => write!(f, "this check needs a target"),
        }
    }
}

impl std::error::Error for DecisionCheckError {}

fn is_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
        && matches!(
            (
                text[0..4].parse::<i64>(),
                text[5..7].parse::<u32>(),
                text[8..10].parse::<u32>()
            ),
            (Ok(year), Ok(month), Ok(day)) if Date::new(year, month, day).is_some()
        )
}

fn kind_matches(kind: ParamKind, value: &Value) -> bool {
    match kind {
        ParamKind::Text => value.is_string(),
        ParamKind::Integer => value.is_i64() || value.is_u64(),
        ParamKind::Boolean => value.is_boolean(),
        ParamKind::Date => value.as_str().is_some_and(is_date),
    }
}

impl DecisionCheck {
    /// Refuses a reference whose arguments or target do not match what this check takes.
    pub fn validate(&self, reference: &CheckRef) -> Result<(), DecisionCheckError> {
        if reference.check_id != self.id {
            return Err(DecisionCheckError::UnknownCheck(reference.check_id.clone()));
        }
        for name in reference.args.keys() {
            if !self.params.iter().any(|p| p.name == name) {
                return Err(DecisionCheckError::UnknownArgument(name.clone()));
            }
        }
        for param in self.params {
            match reference.args.get(param.name) {
                None if param.required => {
                    return Err(DecisionCheckError::MissingArgument(param.name))
                }
                None => {}
                Some(value) if !kind_matches(param.kind, value) => {
                    return Err(DecisionCheckError::WrongType {
                        name: param.name,
                        expected: param.kind,
                    })
                }
                Some(_) => {}
            }
        }
        if self.needs_target
            && reference
                .target
                .as_deref()
                .is_none_or(|t| t.trim().is_empty())
        {
            return Err(DecisionCheckError::MissingTarget);
        }
        Ok(())
    }
}

/// The registry: one check per id, in the order they were registered.
#[derive(Default, Clone)]
pub struct DecisionCheckRegistry {
    checks: Vec<DecisionCheck>,
}

impl DecisionCheckRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, check: DecisionCheck) -> Result<(), DecisionCheckError> {
        if self.checks.iter().any(|c| c.id == check.id) {
            return Err(DecisionCheckError::AlreadyRegistered(check.id));
        }
        self.checks.push(check);
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&DecisionCheck> {
        self.checks.iter().find(|c| c.id == id)
    }

    pub fn ids(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.checks.iter().map(|c| c.id)
    }

    /// Validates the reference against its registered check, then runs it.
    pub fn run(
        &self,
        reference: &CheckRef,
        input: &CheckInput,
    ) -> Result<Vec<NewInboxItem>, DecisionCheckError> {
        let check = self
            .get(&reference.check_id)
            .ok_or_else(|| DecisionCheckError::UnknownCheck(reference.check_id.clone()))?;
        check.validate(reference)?;
        Ok((check.run)(
            input,
            &reference.args,
            reference.target.as_deref(),
        ))
    }
}

#[cfg(test)]
mod date_tests {
    use super::is_date;

    #[test]
    fn a_date_must_exist_in_its_month() {
        assert!(is_date("2026-02-28"));
        assert!(!is_date("2026-02-31"));
        assert!(!is_date("2026-04-31"));
        assert!(!is_date("2026-13-01"));
    }
}
