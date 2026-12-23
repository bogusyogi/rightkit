//! The assistant's records as sync families: facts, standing instructions and the mail cursor.
use std::path::PathBuf;

use rightkit_sync::adapter::{Row, Rows};
use rightkit_sync::families::item_id;
use rightkit_sync::ApplyOutcome;

use crate::facts::Fact;
use crate::instruction::{merge_synced, StandingInstruction, SyncedRule};
use crate::poll;
use crate::state::AssistStore;

pub struct FactRows<S>(pub S);

impl<S: AssistStore + Send + Sync> Rows for FactRows<S> {
    fn schema(&self) -> u32 {
        1
    }

    fn all(&self) -> Result<Vec<Row>, String> {
        let state = self.0.snapshot()?;
        Ok(state
            .facts
            .values()
            .filter_map(|fact| {
                let at = fact.created_at.saturating_mul(1000);
                Some(Row {
                    id: item_id(&["fact", &fact.id]),
                    created_ms: at,
                    updated_ms: at,
                    body: serde_json::to_vec(fact).ok()?,
                })
            })
            .collect())
    }

    fn put(&self, rows: &[Row]) -> Result<Vec<ApplyOutcome>, String> {
        self.0.update(|state| {
            rows.iter()
                .map(|row| match serde_json::from_slice::<Fact>(&row.body) {
                    Ok(fact) => {
                        state.facts.entry(fact.id.clone()).or_insert(fact);
                        ApplyOutcome::Applied
                    }
                    Err(_) => ApplyOutcome::Skipped("not a fact".to_string()),
                })
                .collect()
        })
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        let target = id.to_owned();
        self.0.update(|state| {
            state
                .facts
                .retain(|key, _| item_id(&["fact", key]) != target)
        })
    }
}

/// Standing instructions the owner made. Built-in ones never travel and are never removed.
pub struct InstructionRows<S> {
    pub store: S,
    /// Told of a rule two computers changed at one revision: its id and the two digests.
    pub conflict: fn(&str, &str, &str),
}

impl<S: AssistStore + Send + Sync> Rows for InstructionRows<S> {
    fn schema(&self) -> u32 {
        1
    }

    fn all(&self) -> Result<Vec<Row>, String> {
        let state = self.store.snapshot()?;
        Ok(state
            .instructions
            .values()
            .filter(|instruction| !instruction.builtin)
            .filter_map(|instruction| {
                Some(Row {
                    id: item_id(&["instruction", &instruction.id]),
                    created_ms: 0,
                    updated_ms: i64::from(instruction.revision),
                    body: serde_json::to_vec(instruction).ok()?,
                })
            })
            .collect())
    }

    fn put(&self, rows: &[Row]) -> Result<Vec<ApplyOutcome>, String> {
        let mut conflicts = Vec::new();
        let mut outcomes = Vec::with_capacity(rows.len());
        self.store.update(|state| {
            for row in rows {
                let Ok(instruction) = serde_json::from_slice::<StandingInstruction>(&row.body)
                else {
                    outcomes.push(ApplyOutcome::Skipped("not an instruction".to_string()));
                    continue;
                };
                let id = instruction.id.clone();
                match merge_synced(state.instructions.get(&id), instruction) {
                    SyncedRule::Take(rule) => {
                        state.instructions.insert(id.clone(), rule);
                    }
                    SyncedRule::Keep => {}
                    SyncedRule::Conflict {
                        local_digest,
                        incoming_digest,
                    } => conflicts.push((id.clone(), local_digest, incoming_digest)),
                }
                let held = state
                    .instructions
                    .get(&id)
                    .is_some_and(|rule| !rule.builtin);
                outcomes.push(if held {
                    ApplyOutcome::Applied
                } else {
                    ApplyOutcome::Skipped("a built-in instruction does not travel".to_string())
                });
            }
        })?;
        for (id, local_digest, incoming_digest) in conflicts {
            (self.conflict)(&id, &local_digest, &incoming_digest);
        }
        Ok(outcomes)
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        let target = id.to_owned();
        self.store.update(|state| {
            state.instructions.retain(|key, instruction| {
                instruction.builtin || item_id(&["instruction", key]) != target
            })
        })
    }
}

/// The mail cursor kept in the poll's folder, as one row named `id`.
pub struct CursorRows {
    pub dir: PathBuf,
    pub id: &'static str,
    pub warn: fn(&str, &str),
}

impl Rows for CursorRows {
    fn schema(&self) -> u32 {
        1
    }

    fn all(&self) -> Result<Vec<Row>, String> {
        Ok(poll::cursor_row(&self.dir)?
            .map(|(updated_ms, body)| Row {
                id: item_id(&["cursor", self.id]),
                created_ms: updated_ms,
                updated_ms,
                body,
            })
            .into_iter()
            .collect())
    }

    fn put(&self, rows: &[Row]) -> Result<Vec<ApplyOutcome>, String> {
        rows.iter()
            .map(|row| {
                let cursor = serde_json::from_slice::<serde_json::Value>(&row.body);
                if !cursor.is_ok_and(|cursor| cursor["lastOkAt"].is_i64()) {
                    return Ok(ApplyOutcome::Skipped("not a cursor".to_string()));
                }
                let mut unsaved = None;
                poll::cursor_apply(&self.dir, &row.body, |event, message| {
                    unsaved = Some(message.to_owned());
                    (self.warn)(event, message);
                })?;
                Ok(unsaved.map_or(ApplyOutcome::Applied, ApplyOutcome::Deferred))
            })
            .collect()
    }

    fn remove(&self, _id: &str) -> Result<(), String> {
        Ok(())
    }
}
