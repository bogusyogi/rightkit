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

    fn put(&self, rows: &[Row]) -> Result<(), String> {
        let incoming: Vec<Fact> = rows
            .iter()
            .filter_map(|row| serde_json::from_slice::<Fact>(&row.body).ok())
            .collect();
        self.0.update(|state| {
            for fact in incoming {
                state.facts.entry(fact.id.clone()).or_insert(fact);
            }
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

    fn put(&self, rows: &[Row]) -> Result<(), String> {
        let incoming: Vec<StandingInstruction> = rows
            .iter()
            .filter_map(|row| serde_json::from_slice::<StandingInstruction>(&row.body).ok())
            .collect();
        let mut conflicts = Vec::new();
        self.store.update(|state| {
            for instruction in incoming {
                let id = instruction.id.clone();
                match merge_synced(state.instructions.get(&id), instruction) {
                    SyncedRule::Take(rule) => {
                        state.instructions.insert(id, rule);
                    }
                    SyncedRule::Keep => {}
                    SyncedRule::Conflict {
                        local_digest,
                        incoming_digest,
                    } => conflicts.push((id, local_digest, incoming_digest)),
                }
            }
        })?;
        for (id, local_digest, incoming_digest) in conflicts {
            (self.conflict)(&id, &local_digest, &incoming_digest);
        }
        Ok(())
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

    fn put(&self, rows: &[Row]) -> Result<(), String> {
        self.land(rows).map(drop)
    }

    fn land(&self, rows: &[Row]) -> Result<Vec<ApplyOutcome>, String> {
        rows.iter()
            .map(|row| {
                // A row that is not JSON is passed over; it would stop the family in every pass.
                if serde_json::from_slice::<serde_json::Value>(&row.body).is_err() {
                    return Ok(ApplyOutcome::Applied);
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
