//! The shared records through the journal: threads and messages, claims, effects, mandate
//! reservations, the owner computer, tool picks and the reads and writes the record store uses.
//!
//! Every call that writes takes the journal's gate and runs in one store transaction, so a decision
//! made on a read cannot go stale before its write and a failure leaves nothing behind. The rules
//! themselves are in `records.rs` and `schema.rs`; this file only runs them under the gate.

use rightkit_agent_task_contract::{
    Claim, ClaimBasis, Effect, EffectState, Message, ObservedOutcome, OwnerComputer, PersonScope,
    Reconciler, TaskLinks, TaskStatus,
};
use rightkit_job_queue::{JobError, JobResult};
use serde_json::json;

use super::{lock, unsigned_now, Journal};
use crate::host::{FinishedTask, LogLevel};
use crate::records::{
    self, ClaimGrant, ClaimRequest, ClaimStanding, EffectBegin, EffectBegun, EffectOutcome,
    OwnerHandoff,
};
use crate::schema::{
    self, now_ms, ClaimWrite, MandateReserve, NewMessage, PostedMessage, Reservation,
    ReservationState, StoredRecord, ToolPick,
};

impl Journal {
    fn local_device_id(&self) -> JobResult<&str> {
        self.local_device.as_deref().ok_or_else(|| {
            JobError::new(
                "journal_device_unknown",
                "this journal does not know its own device id",
            )
        })
    }

    pub fn post_message(&self, scope: &PersonScope, new: &NewMessage) -> JobResult<PostedMessage> {
        let _gate = lock(&self.gate);
        self.store
            .write(|conn| schema::post_message(conn, scope, new, now_ms()))
    }

    pub fn link_message_task(
        &self,
        thread_id: &str,
        message_id: &str,
        task_id: &str,
        origin_device: &str,
    ) -> JobResult<Message> {
        let _gate = lock(&self.gate);
        self.store.write(|conn| {
            schema::link_message_task(
                conn,
                thread_id,
                message_id,
                task_id,
                origin_device,
                now_ms(),
            )
        })
    }

    pub fn read_messages(
        &self,
        thread_id: &str,
        after_order: u64,
        limit: usize,
    ) -> JobResult<Vec<Message>> {
        self.store
            .read(|conn| schema::read_messages(conn, thread_id, after_order, limit))
    }

    /// Writes a task's links and its first claim in one transaction.
    pub fn begin_task(
        &self,
        links: &TaskLinks,
        first_claim: &Claim,
    ) -> JobResult<(StoredRecord, ClaimWrite)> {
        let _gate = lock(&self.gate);
        self.store
            .write(|conn| schema::begin_task(conn, links, first_claim, now_ms()))
    }

    pub fn grant_claim(&self, request: &ClaimRequest<'_>) -> JobResult<ClaimGrant> {
        let _gate = lock(&self.gate);
        self.store.write(|conn| records::grant_claim(conn, request))
    }

    pub fn claim(&self, key: &str) -> JobResult<Option<Claim>> {
        self.store.read(|conn| schema::get_claim(conn, key))
    }

    pub fn confirm_claim_by_acknowledgements(
        &self,
        key: &str,
        generation: u64,
        present: &[String],
        acknowledged: &[String],
    ) -> JobResult<ClaimStanding> {
        let _gate = lock(&self.gate);
        self.store.write(|conn| {
            records::confirm_by_acknowledgements(
                conn,
                key,
                generation,
                present,
                acknowledged,
                unsigned_now(),
            )
        })
    }

    pub fn confirm_claim_after_sync_round(
        &self,
        key: &str,
        generation: u64,
    ) -> JobResult<ClaimStanding> {
        let local = self.local_device_id()?;
        let _gate = lock(&self.gate);
        self.store.write(|conn| {
            records::confirm_after_sync_round(conn, key, generation, local, unsigned_now())
        })
    }

    pub fn confirm_claim(&self, key: &str, generation: u64, basis: ClaimBasis) -> JobResult<Claim> {
        let _gate = lock(&self.gate);
        self.store
            .write(|conn| schema::confirm_claim(conn, key, generation, basis, now_ms()))
    }

    /// Writes an effect `intended` before the outside call. See `records::begin_effect`.
    pub fn begin_effect(&self, begin: &EffectBegin<'_>) -> JobResult<EffectBegun> {
        let _gate = lock(&self.gate);
        self.store
            .write(|conn| records::begin_effect(conn, begin, unsigned_now()))
    }

    /// Writes the outcome after the outside call and moves the mandate reservation with it: a
    /// `Done` payment settles it (`settled_minor`, else the amount reserved), a `Failed` one frees
    /// it, an `Uncertain` one keeps it held.
    pub fn finish_effect(
        &self,
        key: &str,
        outcome: EffectOutcome,
        claim_generation: u64,
        outside_ref: Option<String>,
        settled_minor: Option<i64>,
    ) -> JobResult<Effect> {
        let _gate = lock(&self.gate);
        self.store.write(|conn| {
            let effect = records::finish_effect(
                conn,
                key,
                outcome,
                claim_generation,
                outside_ref,
                unsigned_now(),
            )?;
            if let Some(reservation) = schema::get_reservation(conn, key)? {
                if reservation.state == ReservationState::Reserved {
                    match outcome {
                        EffectOutcome::Done => {
                            schema::settle_reservation(
                                conn,
                                key,
                                settled_minor.unwrap_or(reservation.reserved_minor),
                                now_ms(),
                            )?;
                        }
                        EffectOutcome::Failed => {
                            schema::release_reservation(conn, key, now_ms())?;
                        }
                        EffectOutcome::Uncertain => {}
                    }
                }
            }
            Ok(effect)
        })
    }

    pub fn effect(&self, key: &str) -> JobResult<Option<Effect>> {
        self.store.read(|conn| schema::get_effect(conn, key))
    }

    pub fn effects_for_task(&self, task_id: &str) -> JobResult<Vec<Effect>> {
        self.store
            .read(|conn| schema::effects_for_task(conn, task_id))
    }

    /// Effects whose outcome is unknown or not yet written: they block a retry.
    pub fn held_effects(&self) -> JobResult<Vec<Effect>> {
        self.store.read(schema::held_effects)
    }

    /// Refuses a new attempt of an operation whose effect is held (`effect_held`).
    pub fn check_effect_retry(&self, key: &str) -> JobResult<()> {
        self.store
            .read(|conn| schema::check_effect_retry(conn, key))
    }

    /// Reads the outside service for one `uncertain` effect and settles it. The service is read
    /// with no lock held; the result is applied under the gate. `Unknown` and an unreachable service
    /// leave the effect held. A reconciled payment settles its reservation in full when it happened
    /// and frees it when it did not; a partial one keeps it for the person.
    pub fn reconcile_effect<R>(&self, key: &str, reconciler: &R) -> JobResult<Effect>
    where
        R: Reconciler,
        R::Error: std::fmt::Display,
    {
        let effect = self
            .effect(key)?
            .ok_or_else(|| JobError::new("effect_unknown", "no such effect"))?;
        if effect.state != EffectState::Uncertain {
            return Ok(effect);
        }
        let (observed, outside_ref) = reconciler.observe(&effect).map_err(|e| {
            JobError::new(
                "reconcile_unavailable",
                format!("the outside service could not be read: {e}"),
            )
        })?;
        let _gate = lock(&self.gate);
        self.store.write(|conn| {
            let settled =
                records::apply_observation(conn, key, observed, outside_ref, unsigned_now())?;
            if settled.state == EffectState::Reconciled {
                if let Some(reservation) = schema::get_reservation(conn, key)? {
                    if reservation.state == ReservationState::Reserved {
                        match observed {
                            ObservedOutcome::Happened => {
                                schema::settle_reservation(
                                    conn,
                                    key,
                                    reservation.reserved_minor,
                                    now_ms(),
                                )?;
                            }
                            ObservedOutcome::NotHappened => {
                                schema::release_reservation(conn, key, now_ms())?;
                            }
                            ObservedOutcome::Partial | ObservedOutcome::Unknown => {}
                        }
                    }
                }
            }
            Ok(settled)
        })
    }

    /// Reconciles every `uncertain` effect it can. An effect whose service cannot be read stays
    /// held and is left out of the result; none is replayed.
    pub fn reconcile_held<R>(&self, reconciler: &R) -> JobResult<Vec<Effect>>
    where
        R: Reconciler,
        R::Error: std::fmt::Display,
    {
        let mut settled = Vec::new();
        for effect in self.held_effects()? {
            if effect.state != EffectState::Uncertain {
                continue;
            }
            match self.reconcile_effect(&effect.effect_key, reconciler) {
                Ok(done) => {
                    if done.state == EffectState::Reconciled {
                        settled.push(done);
                    }
                }
                Err(error) => self.log(
                    LogLevel::Warn,
                    "journal.reconcile_failed",
                    json!({ "effect_key": effect.effect_key, "code": error.code }),
                ),
            }
        }
        Ok(settled)
    }

    /// Holds budget for one payment, on the mandate's executor computer only.
    pub fn reserve_mandate(&self, request: &MandateReserve<'_>) -> JobResult<Reservation> {
        let _gate = lock(&self.gate);
        self.store
            .write(|conn| schema::reserve_mandate(conn, request))
    }

    pub fn reservation(&self, effect_key: &str) -> JobResult<Option<Reservation>> {
        self.store
            .read(|conn| schema::get_reservation(conn, effect_key))
    }

    pub fn mandate_spent(&self, mandate_id: &str, window_start_ms: i64) -> JobResult<i64> {
        self.store
            .read(|conn| schema::mandate_spent(conn, mandate_id, window_start_ms))
    }

    pub fn owner_computer(&self) -> JobResult<Option<OwnerComputer>> {
        self.store.read(records::current_owner)
    }

    pub fn record_owner_computer(&self, owner: &OwnerComputer) -> JobResult<()> {
        let _gate = lock(&self.gate);
        self.store
            .write(|conn| records::record_owner(conn, owner, unsigned_now()))
    }

    pub fn propose_owner_handoff(
        &self,
        handoff_id: &str,
        to_device_id: &str,
        membership_revision: u64,
    ) -> JobResult<OwnerHandoff> {
        let local = self.local_device_id()?;
        let _gate = lock(&self.gate);
        self.store.write(|conn| {
            records::propose_handoff(
                conn,
                handoff_id,
                to_device_id,
                local,
                membership_revision,
                unsigned_now(),
            )
        })
    }

    pub fn acknowledge_owner_handoff(&self, handoff_id: &str) -> JobResult<OwnerComputer> {
        let local = self.local_device_id()?;
        let _gate = lock(&self.gate);
        self.store
            .write(|conn| records::acknowledge_handoff(conn, handoff_id, local, unsigned_now()))
    }

    pub fn owner_handoff(&self, handoff_id: &str) -> JobResult<Option<OwnerHandoff>> {
        self.store
            .read(|conn| records::get_handoff(conn, handoff_id))
    }

    /// Writes the tool-pick row the host's `tool_choice` names for a task that just finished. Best
    /// effort: a refused row is logged and the task is untouched.
    pub(crate) fn record_finished_pick(&self, task: &FinishedTask<'_>) {
        let Some(choice) = self.host.tool_choice(task) else {
            return;
        };
        let pick = ToolPick {
            task_id: task.id.to_string(),
            request: choice.request,
            offered_tools: choice.offered_tools,
            tool_used: choice.tool_used,
            outcome: if task.succeeded {
                TaskStatus::Succeeded
            } else {
                TaskStatus::Failed
            },
            recorded_at_ms: now_ms(),
        };
        if let Err(error) = self.record_tool_pick(&pick) {
            self.log(
                LogLevel::Warn,
                "journal.tool_pick_failed",
                json!({ "task_id": task.id, "code": error.code }),
            );
        }
    }

    /// Records one finished task's tool pick; false when the task already has one.
    pub fn record_tool_pick(&self, pick: &ToolPick) -> JobResult<bool> {
        let _gate = lock(&self.gate);
        self.store
            .write(|conn| schema::record_tool_pick(conn, pick))
    }

    pub fn tool_picks_unexported(&self, limit: usize) -> JobResult<Vec<ToolPick>> {
        self.store
            .read(|conn| schema::tool_picks_unexported(conn, limit))
    }

    pub fn mark_tool_picks_exported(&self, task_ids: &[String]) -> JobResult<usize> {
        let _gate = lock(&self.gate);
        self.store
            .write(|conn| schema::mark_tool_picks_exported(conn, task_ids, now_ms()))
    }

    pub fn record(&self, collection: &str, record_id: &str) -> JobResult<Option<StoredRecord>> {
        self.store
            .read(|conn| schema::get_record(conn, collection, record_id))
    }

    pub fn record_changes_since(
        &self,
        collection: &str,
        after_seq: u64,
        limit: usize,
    ) -> JobResult<Vec<StoredRecord>> {
        self.store
            .read(|conn| schema::changes_since(conn, collection, after_seq, limit))
    }

    pub fn record_head(&self, collection: &str) -> JobResult<u64> {
        self.store.read(|conn| schema::head_seq(conn, collection))
    }

    /// Stores a record copied from a peer. It only stores: it never starts a run.
    pub fn apply_remote_record(&self, incoming: &StoredRecord) -> JobResult<()> {
        let _gate = lock(&self.gate);
        self.store
            .write(|conn| records::apply_remote_record(conn, incoming, unsigned_now()))
    }
}
