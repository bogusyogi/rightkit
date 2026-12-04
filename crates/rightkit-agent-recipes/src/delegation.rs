use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// Longest goal text an envelope carries.
pub const MAX_GOAL_CHARS: usize = 2000;

/// Most context references an envelope carries.
pub const MAX_CONTEXT_REFS: usize = 32;

/// Largest serialised size of one returned field.
pub const MAX_RESULT_FIELD_BYTES: usize = 16 * 1024;

/// Largest serialised size of a whole scoped result.
pub const MAX_RESULT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationError {
    pub message: String,
}

impl std::fmt::Display for DelegationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DelegationError {}

fn refuse(message: impl Into<String>) -> DelegationError {
    DelegationError {
        message: message.into(),
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':'))
}

/// What one agent hands to another when it delegates: the goal, the tools the delegate may use,
/// references to the records it may read, what it may return, and a step and time budget.
///
/// An envelope carries references and names, never content, a credential or a machine path. The
/// delegate runs as a profile of the same circle under the same hard rules; the envelope narrows
/// what it may do and never widens it ([`HandoffEnvelope::narrowed_to`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffEnvelope {
    pub delegation_id: String,
    pub from_agent: String,
    pub to_profile: String,
    pub goal: String,
    pub recipe_id: Option<String>,
    /// Exact tool names the delegate may use.
    pub tools: BTreeSet<String>,
    /// Ids of the records the delegate may read. Not their content.
    pub context_refs: Vec<String>,
    /// The top-level result fields the delegator may see back.
    pub return_fields: BTreeSet<String>,
    pub max_steps: u32,
    pub expires_at_ms: i64,
}

impl HandoffEnvelope {
    /// Check an envelope: ids, the goal and the field lists. Run it on every envelope built or
    /// received, so a stored envelope is always well formed.
    pub fn validate(&self) -> Result<(), DelegationError> {
        for (what, id) in [
            ("delegation id", self.delegation_id.as_str()),
            ("from agent", self.from_agent.as_str()),
            ("to profile", self.to_profile.as_str()),
        ] {
            if !valid_id(id) {
                return Err(refuse(format!(
                    "{what} must be 1 to 128 characters of letters, digits, . _ - :"
                )));
            }
        }
        if self.goal.trim().is_empty() || self.goal.chars().count() > MAX_GOAL_CHARS {
            return Err(refuse(format!(
                "goal must be 1 to {MAX_GOAL_CHARS} characters"
            )));
        }
        if self.goal.chars().any(|c| c.is_control() && c != '\n') {
            return Err(refuse("goal must not contain control characters"));
        }
        if self.recipe_id.as_deref().is_some_and(|r| !valid_id(r)) {
            return Err(refuse("recipe id must be a valid id"));
        }
        if self.context_refs.len() > MAX_CONTEXT_REFS
            || self.context_refs.iter().any(|r| !valid_id(r))
        {
            return Err(refuse(format!(
                "context references are at most {MAX_CONTEXT_REFS} ids, not content"
            )));
        }
        if self
            .tools
            .iter()
            .chain(&self.return_fields)
            .any(|n| !valid_id(n))
        {
            return Err(refuse("tool and field names must be valid ids"));
        }
        if self.max_steps == 0 {
            return Err(refuse("a delegation needs at least one step"));
        }
        Ok(())
    }

    /// Refuse an envelope that names a tool the delegator does not have. A delegation passes on
    /// some of what the delegator may do, never more.
    pub fn narrowed_to(&self, delegator_tools: &BTreeSet<String>) -> Result<(), DelegationError> {
        match self.tools.difference(delegator_tools).next() {
            Some(extra) => Err(refuse(format!(
                "`{extra}` is not on the delegator's own tool list"
            ))),
            None => Ok(()),
        }
    }

    pub fn expired(&self, now_ms: i64) -> bool {
        now_ms >= self.expires_at_ms
    }
}

/// How a delegation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DelegationStatus {
    Succeeded,
    Failed,
    Refused,
    Expired,
}

/// What comes back to the delegator: only the fields the envelope named, size capped. What was
/// held back is counted, not shown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedResult {
    pub delegation_id: String,
    pub status: DelegationStatus,
    pub fields: Map<String, Value>,
    pub withheld: usize,
}

impl HandoffEnvelope {
    /// Reduce the delegate's raw result to the scoped result the delegator may see. A result that
    /// arrives after the envelope expired is an `Expired` result with no fields. A field over
    /// [`MAX_RESULT_FIELD_BYTES`], or one that would take the result past [`MAX_RESULT_BYTES`], is
    /// counted as withheld.
    pub fn scope_result(&self, status: DelegationStatus, raw: &Value, now_ms: i64) -> ScopedResult {
        let empty = Map::new();
        let source = raw.as_object().unwrap_or(&empty);
        if self.expired(now_ms) {
            return ScopedResult {
                delegation_id: self.delegation_id.clone(),
                status: DelegationStatus::Expired,
                fields: Map::new(),
                withheld: source.len(),
            };
        }
        let mut fields = Map::new();
        let mut used = 0usize;
        let mut withheld = 0usize;
        for (name, value) in source {
            if !self.return_fields.contains(name) {
                withheld += 1;
                continue;
            }
            let size = value.to_string().len();
            if size > MAX_RESULT_FIELD_BYTES || used + size > MAX_RESULT_BYTES {
                withheld += 1;
                continue;
            }
            used += size;
            fields.insert(name.clone(), value.clone());
        }
        ScopedResult {
            delegation_id: self.delegation_id.clone(),
            status,
            fields,
            withheld,
        }
    }
}
