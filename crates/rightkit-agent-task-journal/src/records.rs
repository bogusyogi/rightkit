//! The rules that sit on the shared records: claims, effects, the owner computer and its handoff.
//!
//! Every function takes the journal's connection and runs inside the caller's transaction (see
//! `Journal` for the gate and the transaction). Nothing here starts a run, and nothing replays an
//! effect: a held effect stays held until the outside service has been read again.
//!
//! * Claims. [`grant_claim`] records a claim durably, against one membership revision and one
//!   generation, before any work starts. A claim on a task this computer originated is confirmed
//!   at once; a claim on background work is confirmed by [`confirm_by_acknowledgements`] or
//!   [`confirm_after_sync_round`]. [`permit_effect`] refuses an effect the claim does not cover.
//! * Effects. [`begin_effect`] writes `intended` before the outside call, [`finish_effect`] the
//!   outcome after it, [`hold_lost_effects`] turns what a stopped process left `intended` into
//!   `uncertain`, and [`apply_observation`] settles an `uncertain` effect from what a
//!   [`rightkit_agent_task_contract::Reconciler`] saw.
//! * Owner computer. Unattended work that cannot be undone runs only on the one recorded owner.
//!   Moving it is a handoff the new owner acknowledges ([`propose_handoff`],
//!   [`acknowledge_handoff`]); nothing moves it by itself.

use rightkit_agent_task_contract::{
    check_id, Claim, ClaimBasis, ClaimEpoch, ClaimHolder, ClaimTerm, Effect, EffectClass,
    EffectError, EffectStart, EffectState, ObservedOutcome, OwnerBasis, OwnerComputer, PersonScope,
};
use rightkit_job_queue::rusqlite::Connection;
use rightkit_job_queue::{JobError, JobResult};
use serde_json::{json, Value};

use crate::schema::{
    apply_remote, claim_key, confirm_claim, get_claim, get_effect, get_record, held_effects,
    put_claim, put_effect, put_record, ClaimWrite, RecordPlace, StoredRecord, COLLECTION_DEVICE,
};

const OWNER_RECORD_ID: &str = "owner-computer";
const HANDOFF_RECORD_PREFIX: &str = "handoff/";
const OWNER_RECORD_SCHEMA: u32 = 1;
const HANDOFF_RECORD_SCHEMA: u32 = 1;

fn refuse(code: &str, why: impl std::fmt::Display) -> JobError {
    JobError::new(code, why.to_string())
}

fn signed(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// A request for a claim on one task or one occurrence of background work.
#[derive(Clone, Debug)]
pub struct ClaimRequest<'a> {
    pub task_id: &'a str,
    /// The occurrence id (see `rightkit_agent_task_contract::schedule_occurrence_id` and
    /// `mail_occurrence_id`) for background work, so competing claims write one record.
    pub occurrence_id: Option<&'a str>,
    pub scope: &'a PersonScope,
    pub holder: ClaimHolder,
    /// The computer the task was submitted on, when known. Equal to the holder: confirmed at once.
    pub origin_device: Option<&'a str>,
    /// The circle membership revision this computer holds now.
    pub membership_revision: u64,
    pub ttl_ms: u64,
    pub now_ms: u64,
}

/// What [`grant_claim`] decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimGrant {
    /// The claim is recorded and is this computer's.
    Granted(Claim),
    /// Another computer's claim stands for the same task or occurrence; this one was not stored.
    Lost(Claim),
}

/// Records a claim before any work starts.
///
/// The generation is the stored one plus one when the holder changes or the stored claim has
/// expired (expiry does not prove its holder stopped, so a returning holder is fenced by the
/// number); it stays when the same holder renews a live claim. A live claim held by another
/// computer is refused (`claim_held`), and so is a request made against an older membership
/// revision than the stored claim's (`claim_stale_membership`). Two computers that first claim the
/// same occurrence at the same generation collide on one record and the always-on computer, then
/// the lower device id, wins.
pub fn grant_claim(conn: &Connection, request: &ClaimRequest<'_>) -> JobResult<ClaimGrant> {
    check_id("task_id", request.task_id).map_err(|e| refuse("claim_invalid", e))?;
    let key = request.occurrence_id.unwrap_or(request.task_id);
    let generation = match get_claim(conn, key)? {
        None => 1,
        Some(old) => {
            if request.membership_revision < old.membership_revision {
                return Err(refuse(
                    "claim_stale_membership",
                    "the circle membership moved on since this computer last saw it",
                ));
            }
            let same_holder = old.holder_device_id == request.holder.device_id;
            let live = !old.is_expired(request.now_ms);
            if live && !same_holder {
                return Err(refuse(
                    "claim_held",
                    "another computer holds a live claim on this work",
                ));
            }
            if same_holder && live {
                old.generation
            } else {
                old.generation + 1
            }
        }
    };
    let term = ClaimTerm {
        generation,
        membership_revision: request.membership_revision,
        now_ms: request.now_ms,
        ttl_ms: request.ttl_ms,
    };
    let originated = request.origin_device == Some(request.holder.device_id.as_str())
        && request.occurrence_id.is_none();
    let mut claim = Claim::originated(
        request.task_id,
        request.scope.clone(),
        request.holder.clone(),
        term,
    );
    claim.occurrence_id = request.occurrence_id.map(str::to_string);
    if !originated {
        claim.confirmed = false;
        claim.basis = ClaimBasis::Unconfirmed;
    }
    match put_claim(conn, &claim, signed(request.now_ms))? {
        ClaimWrite::Written(_) => Ok(ClaimGrant::Granted(
            get_claim(conn, claim_key(&claim))?.unwrap_or(claim),
        )),
        ClaimWrite::Lost(winner) => Ok(ClaimGrant::Lost(*winner)),
    }
}

/// Where a background claim stands after a confirmation attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimStanding {
    Confirmed(Claim),
    /// Not confirmed yet; the work stays unable to start an effect that cannot be undone.
    Pending(Claim),
    /// Another computer's claim stands at this key.
    Lost(Claim),
}

/// Confirms a background claim once every present agent computer has acknowledged it. `present` is
/// the agent computers the circle shows now; `acknowledged` is who answered. The holder counts as
/// having acknowledged its own claim.
pub fn confirm_by_acknowledgements(
    conn: &Connection,
    key: &str,
    generation: u64,
    present: &[String],
    acknowledged: &[String],
    now_ms: u64,
) -> JobResult<ClaimStanding> {
    let claim = standing_claim(conn, key, generation)?;
    if claim.confirmed {
        return Ok(ClaimStanding::Confirmed(claim));
    }
    let everyone = present.iter().all(|device| {
        *device == claim.holder_device_id || acknowledged.iter().any(|a| a == device)
    });
    if !everyone {
        return Ok(ClaimStanding::Pending(claim));
    }
    confirm_claim(
        conn,
        key,
        generation,
        ClaimBasis::Acknowledged,
        signed(now_ms),
    )
    .map(ClaimStanding::Confirmed)
}

/// Confirms a background claim after one sync round with every reachable agent computer in which no
/// competing claim appeared. The caller runs it only after that round completed; the claim stored
/// now is the winner of any collision, so this computer's claim standing means no competitor won.
pub fn confirm_after_sync_round(
    conn: &Connection,
    key: &str,
    generation: u64,
    local_device_id: &str,
    now_ms: u64,
) -> JobResult<ClaimStanding> {
    let claim = standing_claim(conn, key, generation)?;
    if claim.holder_device_id != local_device_id {
        return Ok(ClaimStanding::Lost(claim));
    }
    if claim.confirmed {
        return Ok(ClaimStanding::Confirmed(claim));
    }
    confirm_claim(conn, key, generation, ClaimBasis::SyncRound, signed(now_ms))
        .map(ClaimStanding::Confirmed)
}

fn standing_claim(conn: &Connection, key: &str, generation: u64) -> JobResult<Claim> {
    let claim = get_claim(conn, key)?.ok_or_else(|| refuse("claim_unknown", "no such claim"))?;
    if claim.generation != generation {
        return Err(refuse(
            "claim_stale_generation",
            "the stored claim is of another generation",
        ));
    }
    Ok(claim)
}

/// Refuses an effect the claim at `key` does not cover on this computer: another holder, an older
/// generation, another membership revision, an expired claim, or an unconfirmed claim for an effect
/// that cannot be undone.
pub fn permit_effect(
    conn: &Connection,
    key: &str,
    local_device_id: &str,
    class: EffectClass,
    epoch: ClaimEpoch,
) -> JobResult<Claim> {
    let claim = get_claim(conn, key)?.ok_or_else(|| refuse("claim_unknown", "no such claim"))?;
    if claim.holder_device_id != local_device_id {
        return Err(refuse(
            "claim_not_holder",
            "this computer does not hold the claim",
        ));
    }
    claim
        .permits(class, epoch)
        .map_err(|e| refuse("claim_refused", e))?;
    Ok(claim)
}

/// Everything [`begin_effect`] needs to write an effect as `intended`.
#[derive(Clone, Debug)]
pub struct EffectBegin<'a> {
    pub task_id: &'a str,
    pub operation: &'a str,
    pub scope: &'a PersonScope,
    pub class: EffectClass,
    pub digest: &'a str,
    /// The key of the claim the effect runs under (its occurrence id, else its task id).
    pub claim_key: &'a str,
    pub local_device_id: &'a str,
    pub epoch: ClaimEpoch,
    /// Work nobody is watching: a pre-approved scheduled send, a standing-mandate payment.
    pub unattended: bool,
}

/// What [`begin_effect`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EffectBegun {
    /// Written as `intended`; the outside call may be made with `Effect::idempotency_key`.
    Started(Effect),
    /// The effect already settled; it is returned as it stands and nothing is written. Whether to
    /// attempt a failed operation again is the caller's decision, never an automatic replay.
    Settled(Effect),
}

/// Writes an effect `intended` before the outside call.
///
/// Refused: an effect still `intended` or `uncertain` under this key (`effect_held`), a claim that
/// does not cover it ([`permit_effect`]), and unattended work that cannot be undone on any computer
/// but its recorded owner (`effect_owner_elsewhere`: the work waits there and the caller says so).
pub fn begin_effect(
    conn: &Connection,
    begin: &EffectBegin<'_>,
    now_ms: u64,
) -> JobResult<EffectBegun> {
    let key = rightkit_agent_task_contract::effect_key(begin.task_id, begin.operation);
    if let Some(existing) = get_effect(conn, &key)? {
        existing
            .check_retry()
            .map_err(|e| refuse("effect_held", e))?;
        return Ok(EffectBegun::Settled(existing));
    }
    permit_effect(
        conn,
        begin.claim_key,
        begin.local_device_id,
        begin.class,
        begin.epoch,
    )?;
    let owner = if begin.unattended && begin.class.is_irreversible() {
        let owner = current_owner(conn)?.ok_or_else(|| {
            refuse(
                "effect_owner_missing",
                "unattended work that cannot be undone needs a recorded owner computer",
            )
        })?;
        if !owner.may_run(begin.local_device_id) {
            return Err(refuse(
                "effect_owner_elsewhere",
                format!(
                    "this work runs only on its owner computer {}; it waits there",
                    owner.device_id
                ),
            ));
        }
        Some(owner)
    } else {
        None
    };
    let effect = Effect::intended(
        begin.task_id,
        begin.operation,
        begin.scope.clone(),
        begin.class,
        begin.digest.to_string(),
        EffectStart {
            claim_generation: begin.epoch.generation,
            owner,
            unattended: begin.unattended,
            now_ms,
        },
    );
    put_effect(conn, &effect, signed(now_ms))?;
    Ok(EffectBegun::Started(effect))
}

/// How an outside call ended, as the caller knows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectOutcome {
    /// The outside service confirmed it.
    Done,
    /// The outside service refused it, or it provably did not happen.
    Failed,
    /// The call's outcome is unknown (a timeout, a dropped connection). Held until reconciled.
    Uncertain,
}

/// Writes the outcome after the outside call. The claim generation must be the one the effect was
/// written under, so a returning holder cannot settle an effect another holder now owns.
pub fn finish_effect(
    conn: &Connection,
    key: &str,
    outcome: EffectOutcome,
    claim_generation: u64,
    outside_ref: Option<String>,
    now_ms: u64,
) -> JobResult<Effect> {
    let mut effect =
        get_effect(conn, key)?.ok_or_else(|| refuse("effect_unknown", "no such effect"))?;
    let to = match outcome {
        EffectOutcome::Done => EffectState::Done,
        EffectOutcome::Failed => EffectState::Failed,
        EffectOutcome::Uncertain => EffectState::Uncertain,
    };
    if effect.state == to && effect.claim_generation == claim_generation {
        return Ok(effect);
    }
    effect
        .advance(to, claim_generation, outside_ref, now_ms)
        .map_err(|e| match e {
            EffectError::StaleGeneration => refuse("effect_stale_generation", e),
            other => refuse("effect_illegal_transition", other),
        })?;
    put_effect(conn, &effect, signed(now_ms))?;
    Ok(effect)
}

/// Turns every effect still `intended` into `uncertain`: the process that wrote it stopped before it
/// recorded an outcome, so the outside call may or may not have happened. Run when the journal opens,
/// before any work leases. Returns the effects now held.
pub fn hold_lost_effects(conn: &Connection, now_ms: u64) -> JobResult<Vec<Effect>> {
    let mut held = Vec::new();
    for effect in held_effects(conn)? {
        if effect.state != EffectState::Intended {
            continue;
        }
        held.push(finish_effect(
            conn,
            &effect.effect_key,
            EffectOutcome::Uncertain,
            effect.claim_generation,
            None,
            now_ms,
        )?);
    }
    Ok(held)
}

/// Settles an `uncertain` effect from what the outside service showed. `Unknown` leaves it held.
/// The caller observed first, outside any transaction (`Reconciler::observe` reads a service and may
/// be slow), and passes the result here.
pub fn apply_observation(
    conn: &Connection,
    key: &str,
    observed: ObservedOutcome,
    outside_ref: Option<String>,
    now_ms: u64,
) -> JobResult<Effect> {
    let mut effect =
        get_effect(conn, key)?.ok_or_else(|| refuse("effect_unknown", "no such effect"))?;
    effect
        .reconcile(observed, outside_ref, now_ms)
        .map_err(|e| refuse("effect_not_reconcilable", e))?;
    if effect.state == EffectState::Reconciled {
        put_effect(conn, &effect, signed(now_ms))?;
    }
    Ok(effect)
}

fn owner_place(device_id: &str) -> RecordPlace {
    RecordPlace {
        parent_id: None,
        ordinal: None,
        origin_device: Some(device_id.to_string()),
    }
}

/// The one owner computer of unattended work that cannot be undone, if one is recorded.
pub fn current_owner(conn: &Connection) -> JobResult<Option<OwnerComputer>> {
    match get_record(conn, COLLECTION_DEVICE, OWNER_RECORD_ID)? {
        Some(StoredRecord {
            body: Some(body), ..
        }) => serde_json::from_value(body)
            .map(Some)
            .map_err(|e| refuse("record_body_unreadable", e)),
        _ => Ok(None),
    }
}

/// Records the owner computer the first time, or refreshes it for the same computer. A different
/// computer takes over only through [`acknowledge_handoff`] (`owner_exists`).
pub fn record_owner(conn: &Connection, owner: &OwnerComputer, now_ms: u64) -> JobResult<()> {
    owner.validate().map_err(|e| refuse("owner_invalid", e))?;
    if owner.basis == OwnerBasis::Handoff {
        return Err(refuse(
            "owner_invalid",
            "a handoff owner is recorded by acknowledging the handoff",
        ));
    }
    if let Some(existing) = current_owner(conn)? {
        if existing.device_id != owner.device_id {
            return Err(refuse(
                "owner_exists",
                "an owner computer is recorded; moving it is a handoff the new owner acknowledges",
            ));
        }
    }
    write_owner(conn, owner, now_ms)
}

fn write_owner(conn: &Connection, owner: &OwnerComputer, now_ms: u64) -> JobResult<()> {
    let body = serde_json::to_value(owner).map_err(|e| refuse("record_body_invalid", e))?;
    put_record(
        conn,
        COLLECTION_DEVICE,
        OWNER_RECORD_ID,
        OWNER_RECORD_SCHEMA,
        &body,
        &owner_place(&owner.device_id),
        signed(now_ms),
    )?;
    Ok(())
}

/// A request to move unattended work to another computer, kept until that computer acknowledges it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerHandoff {
    pub handoff_id: String,
    pub from_device_id: String,
    pub to_device_id: String,
    pub membership_revision: u64,
    pub proposed_at_ms: u64,
    pub acknowledged_at_ms: Option<u64>,
}

impl OwnerHandoff {
    fn to_value(&self) -> Value {
        json!({
            "schema_version": HANDOFF_RECORD_SCHEMA,
            "handoff_id": self.handoff_id,
            "from_device_id": self.from_device_id,
            "to_device_id": self.to_device_id,
            "membership_revision": self.membership_revision,
            "proposed_at_ms": self.proposed_at_ms,
            "acknowledged_at_ms": self.acknowledged_at_ms,
        })
    }

    fn from_value(value: &Value) -> JobResult<Self> {
        let text = |name: &str| {
            value
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| refuse("record_body_unreadable", format!("handoff {name}")))
        };
        let number = |name: &str| {
            value
                .get(name)
                .and_then(Value::as_u64)
                .ok_or_else(|| refuse("record_body_unreadable", format!("handoff {name}")))
        };
        Ok(Self {
            handoff_id: text("handoff_id")?,
            from_device_id: text("from_device_id")?,
            to_device_id: text("to_device_id")?,
            membership_revision: number("membership_revision")?,
            proposed_at_ms: number("proposed_at_ms")?,
            acknowledged_at_ms: value.get("acknowledged_at_ms").and_then(Value::as_u64),
        })
    }
}

fn handoff_record_id(handoff_id: &str) -> String {
    format!("{HANDOFF_RECORD_PREFIX}{handoff_id}")
}

pub fn get_handoff(conn: &Connection, handoff_id: &str) -> JobResult<Option<OwnerHandoff>> {
    match get_record(conn, COLLECTION_DEVICE, &handoff_record_id(handoff_id))? {
        Some(StoredRecord {
            body: Some(body), ..
        }) => OwnerHandoff::from_value(&body).map(Some),
        _ => Ok(None),
    }
}

/// Proposes moving the owner role to `to_device_id`. Run on the current owner. The owner does not
/// change: the new owner acknowledges it on its own journal ([`acknowledge_handoff`]) and until then
/// the work stays with the old owner.
pub fn propose_handoff(
    conn: &Connection,
    handoff_id: &str,
    to_device_id: &str,
    local_device_id: &str,
    membership_revision: u64,
    now_ms: u64,
) -> JobResult<OwnerHandoff> {
    check_id("handoff_id", handoff_id).map_err(|e| refuse("handoff_invalid", e))?;
    check_id("to_device_id", to_device_id).map_err(|e| refuse("handoff_invalid", e))?;
    let owner = current_owner(conn)?
        .ok_or_else(|| refuse("owner_missing", "no owner computer is recorded"))?;
    if !owner.may_run(local_device_id) {
        return Err(refuse(
            "handoff_not_owner",
            "only the owner computer proposes a handoff",
        ));
    }
    if owner.device_id == to_device_id {
        return Err(refuse(
            "handoff_invalid",
            "the computer already owns the work",
        ));
    }
    if let Some(existing) = get_handoff(conn, handoff_id)? {
        if existing.to_device_id == to_device_id && existing.from_device_id == owner.device_id {
            return Ok(existing);
        }
        return Err(refuse(
            "handoff_id_reused",
            "this handoff id was proposed for another move",
        ));
    }
    let handoff = OwnerHandoff {
        handoff_id: handoff_id.to_string(),
        from_device_id: owner.device_id,
        to_device_id: to_device_id.to_string(),
        membership_revision,
        proposed_at_ms: now_ms,
        acknowledged_at_ms: None,
    };
    put_record(
        conn,
        COLLECTION_DEVICE,
        &handoff_record_id(handoff_id),
        HANDOFF_RECORD_SCHEMA,
        &handoff.to_value(),
        &owner_place(local_device_id),
        signed(now_ms),
    )?;
    Ok(handoff)
}

/// The new owner takes the role: run on the computer the handoff names. The handoff must still start
/// from the recorded owner. Writes the acknowledgement and the owner record (`handoff` basis) in one
/// unit; the same acknowledgement again returns the owner as it stands.
pub fn acknowledge_handoff(
    conn: &Connection,
    handoff_id: &str,
    local_device_id: &str,
    now_ms: u64,
) -> JobResult<OwnerComputer> {
    let mut handoff = get_handoff(conn, handoff_id)?
        .ok_or_else(|| refuse("handoff_unknown", "no such handoff"))?;
    if handoff.to_device_id != local_device_id {
        return Err(refuse(
            "handoff_not_recipient",
            "only the computer the handoff names acknowledges it",
        ));
    }
    let owner = current_owner(conn)?
        .ok_or_else(|| refuse("owner_missing", "no owner computer is recorded"))?;
    if handoff.acknowledged_at_ms.is_some() {
        if owner.device_id == local_device_id && owner.handoff_id.as_deref() == Some(handoff_id) {
            return Ok(owner);
        }
        return Err(refuse(
            "handoff_stale",
            "the handoff was acknowledged and the owner moved on since",
        ));
    }
    if owner.device_id != handoff.from_device_id {
        return Err(refuse(
            "handoff_stale",
            "the owner is no longer the computer that proposed it",
        ));
    }
    handoff.acknowledged_at_ms = Some(now_ms);
    let moved = OwnerComputer {
        schema_version: owner.schema_version,
        device_id: local_device_id.to_string(),
        basis: OwnerBasis::Handoff,
        membership_revision: handoff.membership_revision,
        recorded_at_ms: now_ms,
        handoff_id: Some(handoff_id.to_string()),
    };
    conn.execute_batch("SAVEPOINT pulse_owner_handoff")?;
    let done = put_record(
        conn,
        COLLECTION_DEVICE,
        &handoff_record_id(handoff_id),
        HANDOFF_RECORD_SCHEMA,
        &handoff.to_value(),
        &owner_place(local_device_id),
        signed(now_ms),
    )
    .and_then(|_| write_owner(conn, &moved, now_ms));
    match done {
        Ok(()) => {
            conn.execute_batch("RELEASE pulse_owner_handoff")?;
            Ok(moved)
        }
        Err(error) => {
            let _ =
                conn.execute_batch("ROLLBACK TO pulse_owner_handoff; RELEASE pulse_owner_handoff");
            Err(error)
        }
    }
}

/// Stores a claim copied from a peer. Claims at one key are not ordered by record version but by
/// generation and then [`Claim::beats`], so a copy goes through [`put_claim`]; an older generation
/// than the stored one is ignored. Never starts work.
pub fn apply_remote_claim(conn: &Connection, claim: &Claim, now_ms: u64) -> JobResult<()> {
    match put_claim(conn, claim, signed(now_ms)) {
        Ok(_) => Ok(()),
        Err(error) if error.code == "claim_stale_generation" => Ok(()),
        Err(error) => Err(error),
    }
}

/// Stores a record copied from a peer, through the rule that fits its collection.
pub fn apply_remote_record(
    conn: &Connection,
    incoming: &StoredRecord,
    now_ms: u64,
) -> JobResult<()> {
    if incoming.collection == crate::schema::COLLECTION_CLAIM && !incoming.tombstone {
        let body = incoming
            .body
            .clone()
            .ok_or_else(|| refuse("record_body_invalid", "a live claim has a body"))?;
        let claim: Claim =
            serde_json::from_value(body).map_err(|e| refuse("record_body_unreadable", e))?;
        if claim_key(&claim) != incoming.record_id {
            return Err(refuse(
                "record_body_invalid",
                "a claim is stored under its occurrence or task id",
            ));
        }
        return apply_remote_claim(conn, &claim, now_ms);
    }
    apply_remote(conn, incoming).map(|_| ())
}
