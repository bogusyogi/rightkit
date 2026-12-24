//! Channels and their proofs in the channel store. `rightkit-channel-memory` owns proof validation and status
//! transitions; this module owns the rows. Each row keeps the full proof record as JSON (`record_json`), so
//! every transition is checked against the stored record. Import writes `collected` only. Approvals,
//! withdrawals and supersessions come from [`apply_history`], as the person.

use std::path::{Path, PathBuf};

use rightkit_channel_memory::{
    check_proof_write, check_supersession, conflicts_with, validate_proof, Author, Decimal,
    MemoryError, Proof, ProofStatus, ReasonCode, Unit,
};
use rightkit_db::rusqlite::{params, Connection, OptionalExtension};
use rightkit_social_publish::protocol::Scope;
use serde_json::{Map, Value};

use crate::channels_wire::{
    ApplyHistoryInput, ChannelListOutput, ChannelRow, HistoryOutput, ImportInput, ImportOutput,
    ProofListInput, ProofListOutput, ProofRow, Rejection, StatusCounts, PROOF_STATUSES,
};
use crate::{ChannelStore, Fail};

/// The file names of a channel directory, as the application's existing directories have them.
#[derive(Clone, Copy, Debug)]
pub struct ChannelFiles {
    /// The scope, brand code and licence.
    pub scope: &'static str,
    /// The interview answers that become `collected` proofs.
    pub interview: &'static str,
    /// The history file applied when the input names none.
    pub history: &'static str,
}

/// The proof rules this store does not own. Both run on the open write transaction.
pub trait ProofPolicy {
    /// Keeps the claim texts of a record that is about to become superseded or withdrawn. Idempotent.
    fn retire_claims(
        &self,
        conn: &Connection,
        scope: &Scope,
        proof_id: &str,
        approved_record: &Value,
    ) -> Result<(), Fail>;

    /// Refuses an approval the policy does not allow.
    fn approval_policy(
        &self,
        conn: &Connection,
        scope: &Scope,
        proof_id: &str,
        author: &str,
        next_valid_until: Option<&str>,
        now: Option<&str>,
    ) -> Result<(), Fail>;
}

/// `foreign_scope` unless the scope exactly matches a stored channel.
pub(crate) fn require_channel(conn: &Connection, scope: &Scope) -> Result<(), Fail> {
    let known: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM channels WHERE venture = ?1 AND channel = ?2 AND account = ?3",
            params![scope.venture, scope.channel, scope.account],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    if known == 0 {
        return Err((
            "foreign_scope",
            format!(
                "no stored channel for venture={} channel={} account={}",
                scope.venture, scope.channel, scope.account
            ),
        ));
    }
    Ok(())
}

/// Everything a channel import reads from a fixture directory, validated before any write.
struct ChannelIn {
    scope: Scope,
    brand_code: String,
    monetised: bool,
    asset_rights: String,
}

fn bad(msg: impl Into<String>) -> Fail {
    ("bad_input", msg.into())
}

fn db_err(e: impl std::fmt::Display) -> Fail {
    ("db_error", e.to_string())
}

fn text<'a>(v: &'a Value, key: &str, what: &str) -> Result<&'a str, Fail> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| bad(format!("{what}: missing or empty string `{key}`")))
}

fn read_json(path: &Path) -> Result<Value, Fail> {
    let raw =
        std::fs::read_to_string(path).map_err(|e| bad(format!("read {}: {e}", path.display())))?;
    serde_json::from_str(&raw).map_err(|e| bad(format!("{} is not JSON: {e}", path.display())))
}

/// Callers pass either separator; Windows verbatim paths (`\\?\`) accept only `\`.
fn dir_of(raw: &str) -> PathBuf {
    PathBuf::from(raw.replace(['/', '\\'], std::path::MAIN_SEPARATOR_STR))
}

fn scope_of(v: &Value, what: &str) -> Result<Scope, Fail> {
    Ok(Scope {
        venture: text(v, "venture", what)?.to_string(),
        channel: text(v, "channel", what)?.to_string(),
        account: text(v, "account", what)?.to_string(),
    })
}

fn memory_scope(scope: &Scope) -> rightkit_channel_memory::Scope {
    rightkit_channel_memory::Scope {
        venture: scope.venture.clone(),
        channel: scope.channel.clone(),
        account: scope.account.clone(),
    }
}

fn parse_channel(doc: &Value, file: &str) -> Result<ChannelIn, Fail> {
    let scope = scope_of(
        doc.get("scope").unwrap_or(&Value::Null),
        &format!("{file} scope"),
    )?;
    let brand_code = text(doc, "brandCode", file)?.to_string();
    let licence = doc.get("licenceScope").unwrap_or(&Value::Null);
    let monetised = licence
        .get("monetised")
        .and_then(Value::as_bool)
        .ok_or_else(|| bad(format!("{file}: licenceScope.monetised must be a boolean")))?;
    let asset_rights = text(licence, "assetRights", &format!("{file} licenceScope"))?.to_string();
    Ok(ChannelIn {
        scope,
        brand_code,
        monetised,
        asset_rights,
    })
}

/// The crate's refusal as (reason, detail). A crate reason code is passed through unchanged;
/// the other variants name the stage that refused.
fn refusal(error: MemoryError) -> (&'static str, String) {
    match error {
        MemoryError::Refused { code, detail } => (code.as_str(), detail),
        MemoryError::Parse { message } => ("parse", message),
        MemoryError::Schema { errors } => ("schema", errors.join("; ")),
        MemoryError::Semantic { rule } => ("semantic", rule),
        other => ("contract", other.to_string()),
    }
}

/// One stored row, derived from the crate's record. The record is the authority; the columns
/// exist for listing and filtering.
struct Row {
    answer_id: String,
    proof_id: String,
    status: String,
    subject: String,
    value: String,
    units: String,
    origin: String,
    observed_from: String,
    observed_to: String,
    source_excerpt: String,
    superseded_by: Option<String>,
    withdrawal_note: Option<String>,
    record: String,
}

fn text_at<'a>(v: &'a Value, pointer: &str) -> &'a str {
    v.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn opt_at(v: &Value, pointer: &str) -> Option<String> {
    v.pointer(pointer)
        .and_then(Value::as_str)
        .map(str::to_string)
}

impl Row {
    fn of(answer_id: &str, proof: &Proof) -> Result<Row, Fail> {
        let v = serde_json::to_value(proof).map_err(db_err)?;
        Ok(Row {
            answer_id: answer_id.to_string(),
            proof_id: proof.id.clone(),
            status: text_at(&v, "/status").to_string(),
            subject: proof.subject.clone(),
            value: proof.value.as_str().to_string(),
            units: proof.units.as_str().to_string(),
            origin: text_at(&v, "/source/kind").to_string(),
            observed_from: text_at(&v, "/period/from").to_string(),
            observed_to: text_at(&v, "/period/to").to_string(),
            source_excerpt: proof.source_excerpt.clone(),
            superseded_by: opt_at(&v, "/supersededBy"),
            withdrawal_note: opt_at(&v, "/withdrawal/reason"),
            record: serde_json::to_string(proof).map_err(db_err)?,
        })
    }
}

const UPSERT_CHANNEL: &str = "
INSERT INTO channels (venture, channel, account, brand_code, monetised, asset_rights)
VALUES (?1, ?2, ?3, ?4, ?5, ?6)
ON CONFLICT (venture, channel, account) DO UPDATE SET
    brand_code = excluded.brand_code,
    monetised = excluded.monetised,
    asset_rights = excluded.asset_rights";

const UPSERT_PROOF: &str = "
INSERT INTO proofs (venture, channel, account, answer_id, proof_id, status, subject, value,
    units, origin, observed_from, observed_to, source_excerpt, superseded_by, withdrawal_note,
    record_json)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
ON CONFLICT (venture, channel, account, answer_id) DO UPDATE SET
    proof_id = excluded.proof_id,
    status = excluded.status,
    subject = excluded.subject,
    value = excluded.value,
    units = excluded.units,
    origin = excluded.origin,
    observed_from = excluded.observed_from,
    observed_to = excluded.observed_to,
    source_excerpt = excluded.source_excerpt,
    superseded_by = excluded.superseded_by,
    withdrawal_note = excluded.withdrawal_note,
    record_json = excluded.record_json";

fn upsert_proof(conn: &Connection, scope: &Scope, row: &Row) -> Result<(), Fail> {
    conn.execute(
        UPSERT_PROOF,
        params![
            scope.venture,
            scope.channel,
            scope.account,
            row.answer_id,
            row.proof_id,
            row.status,
            row.subject,
            row.value,
            row.units,
            row.origin,
            row.observed_from,
            row.observed_to,
            row.source_excerpt,
            row.superseded_by,
            row.withdrawal_note,
            row.record,
        ],
    )
    .map_err(db_err)?;
    Ok(())
}

fn counts(conn: &Connection, scope: &Scope) -> Result<StatusCounts, Fail> {
    let mut stmt = conn
        .prepare("SELECT status, COUNT(*) FROM proofs WHERE venture = ?1 AND channel = ?2 AND account = ?3 GROUP BY status")
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![scope.venture, scope.channel, scope.account], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(db_err)?;
    let mut out = StatusCounts::default();
    for row in rows {
        let (status, n) = row.map_err(db_err)?;
        let n = n as u64;
        match status.as_str() {
            "collected" => out.collected = n,
            "approved" => out.approved = n,
            "withdrawn" => out.withdrawn = n,
            "superseded" => out.superseded = n,
            _ => {}
        }
    }
    Ok(out)
}

/// The stored record for one answer. A row with no record (a v1 row) reads as absent.
fn stored_by_answer(
    conn: &Connection,
    scope: &Scope,
    answer_id: &str,
) -> Result<Option<Proof>, Fail> {
    let record: Option<Option<String>> = conn
        .query_row(
            "SELECT record_json FROM proofs WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND answer_id = ?4",
            params![scope.venture, scope.channel, scope.account, answer_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    match record.flatten() {
        Some(json) => serde_json::from_str(&json).map(Some).map_err(db_err),
        None => Ok(None),
    }
}

/// The stored answer id and record for one proof id in this scope.
fn stored_by_proof(
    conn: &Connection,
    scope: &Scope,
    proof_id: &str,
) -> Result<Option<(String, Option<Proof>)>, Fail> {
    let found: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT answer_id, record_json FROM proofs WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND proof_id = ?4",
            params![scope.venture, scope.channel, scope.account, proof_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db_err)?;
    match found {
        None => Ok(None),
        Some((answer_id, json)) => {
            let record = match json {
                Some(json) => Some(serde_json::from_str(&json).map_err(db_err)?),
                None => None,
            };
            Ok(Some((answer_id, record)))
        }
    }
}

/// Checks one interview answer and decides what to store. `Ok(None)` means the stored record is
/// already this record. An error is the crate's refusal, and nothing is stored for the answer.
fn stage_answer(
    conn: &Connection,
    scope: &Scope,
    answer: &Value,
) -> Result<Option<Row>, (&'static str, String)> {
    let answer_id = answer
        .get("answerId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // The crate's typed constructors refuse a bad value or unit with its own code (E_NUMBER_INVALID,
    // E_UNIT_INVALID) before the record is read.
    match answer.get("value") {
        Some(Value::String(text)) => {
            Decimal::try_parse(text).map_err(refusal)?;
        }
        _ => {
            return Err((
                ReasonCode::NumberInvalid.as_str(),
                "value must be an exact decimal string".into(),
            ))
        }
    }
    match answer.get("units") {
        Some(Value::String(text)) => {
            Unit::try_parse(text).map_err(refusal)?;
        }
        _ => {
            return Err((
                ReasonCode::UnitInvalid.as_str(),
                "units must be a unit string".into(),
            ))
        }
    }
    // `answerId` and `question` are interview metadata; the crate's proof record starts at `id`.
    let mut record = answer.clone();
    if let Some(object) = record.as_object_mut() {
        object.remove("answerId");
        object.remove("question");
    }
    let proof: Proof = serde_json::from_value(record).map_err(|e| ("parse", e.to_string()))?;
    validate_proof(&proof, &memory_scope(scope)).map_err(refusal)?;
    match stored_by_answer(conn, scope, answer_id).map_err(|(_, m)| ("db_error", m))? {
        None => {
            check_proof_write(None, &proof, Author::Skill).map_err(refusal)?;
            Ok(Some(
                Row::of(answer_id, &proof).map_err(|(_, m)| ("db_error", m))?,
            ))
        }
        Some(before) if before == proof => Ok(None),
        Some(before) => {
            // A changed answer for a stored proof is the next revision. A skill may not edit a
            // proof, so the crate refuses this unless the stored status would allow it.
            let next = Proof {
                revision: before.revision + 1,
                supersedes_revision: Some(before.revision),
                ..proof
            };
            check_proof_write(Some(&before), &next, Author::Skill).map_err(refusal)?;
            Ok(Some(
                Row::of(answer_id, &next).map_err(|(_, m)| ("db_error", m))?,
            ))
        }
    }
}

/// `channel.import`: idempotent upsert of one fixture channel and its proofs. Each answer is
/// checked by the crate; a refused answer is reported in `rejected` and not stored.
pub fn import(
    store: &ChannelStore,
    files: &ChannelFiles,
    root: &Path,
    input: Value,
) -> Result<Value, Fail> {
    let req: ImportInput =
        serde_json::from_value(input).map_err(|e| bad(format!("input needs `dir`: {e}")))?;
    let dir = dir_of(&req.dir);
    let channel = parse_channel(&read_json(&dir.join(files.scope))?, files.scope)?;
    let interview = read_json(&dir.join(files.interview))?;
    if let Some(declared) = interview.get("scope") {
        if scope_of(declared, "proof bank scope")? != channel.scope {
            return Err(bad(format!(
                "{} scope does not match {}",
                files.interview, files.scope
            )));
        }
    }
    let answers = interview
        .get("answers")
        .and_then(Value::as_array)
        .ok_or_else(|| bad(format!("{}: `answers` must be an array", files.interview)))?;
    for answer in answers {
        text(answer, "answerId", "answer")?;
    }

    let (mut conn, _) = store.open(root)?;
    let scope = &channel.scope;
    let mut rejected = Vec::new();
    {
        let tx = rightkit_db::write_txn(&mut conn).map_err(db_err)?;
        tx.execute(
            UPSERT_CHANNEL,
            params![
                scope.venture,
                scope.channel,
                scope.account,
                channel.brand_code,
                channel.monetised,
                channel.asset_rights
            ],
        )
        .map_err(db_err)?;
        for answer in answers {
            let answer_id = answer
                .get("answerId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match stage_answer(&tx, scope, answer) {
                Ok(Some(row)) => upsert_proof(&tx, scope, &row)?,
                Ok(None) => {}
                Err((reason, detail)) => rejected.push(Rejection {
                    answer_id: answer_id.to_string(),
                    reason: reason.to_string(),
                    detail,
                }),
            }
        }
        tx.commit().map_err(db_err)?;
    }
    let out = ImportOutput {
        proofs: counts(&conn, scope)?,
        scope: channel.scope,
        rejected,
    };
    serde_json::to_value(out).map_err(db_err)
}

/// Applies one history entry. `Ok(true)` wrote a revision; `Ok(false)` means the stored record is
/// already at or past the entry's `revision`, so the entry is in effect. The change is the entry's
/// `changes` merged over the stored record; `null` removes a field.
fn apply_entry(
    conn: &Connection,
    policy: &dyn ProofPolicy,
    scope: &Scope,
    entry: &Value,
) -> Result<bool, Fail> {
    let proof_id = text(entry, "proofId", "history entry")?;
    let status = text(entry, "status", "history entry")?;
    let at = text(entry, "at", "history entry")?;
    let target = entry
        .get("revision")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            bad(format!(
                "history entry for {proof_id}: `revision` must be the revision this write produces"
            ))
        })?;
    let changes = entry
        .get("changes")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            bad(format!(
                "history entry for {proof_id}: `changes` must be an object"
            ))
        })?;
    let (answer_id, before) = stored_by_proof(conn, scope, proof_id)?.ok_or_else(|| {
        (
            ReasonCode::UnknownProof.as_str(),
            format!("`{proof_id}` is not stored for this scope"),
        )
    })?;
    let before = before.ok_or_else(|| {
        (
            "bad_state",
            format!(
                "`{proof_id}` has no stored record (schema v1 row); re-import the channel first"
            ),
        )
    })?;
    let stored = u64::from(before.revision);
    if stored >= target {
        return Ok(false);
    }
    if stored + 1 != target {
        return Err((
            ReasonCode::RevisionConflict.as_str(),
            format!("`{proof_id}` is at revision {stored}; the entry produces revision {target}, so a revision is missing"),
        ));
    }
    let mut next_json = serde_json::to_value(&before).map_err(db_err)?;
    let object: &mut Map<String, Value> = next_json
        .as_object_mut()
        .ok_or_else(|| ("internal", "a proof record is not an object".to_string()))?;
    object.insert("status".into(), Value::from(status));
    object.insert("revision".into(), Value::from(target));
    object.insert("supersedesRevision".into(), Value::from(stored));
    object.insert("updatedAt".into(), Value::from(at));
    for (key, value) in changes {
        if value.is_null() {
            object.remove(key);
        } else {
            object.insert(key.clone(), value.clone());
        }
    }
    // Withdrawn and superseded records carry no claims (channel-memory v1 schema); their texts move
    // to the retired list so they can never reach copy again.
    if status == "withdrawn" || status == "superseded" {
        policy.retire_claims(
            conn,
            scope,
            proof_id,
            &serde_json::to_value(&before).map_err(db_err)?,
        )?;
        object.insert("permittedClaims".into(), Value::Array(Vec::new()));
        // The schema allows no `approval` on a withdrawn or superseded record.
        object.remove("approval");
    }
    let next: Proof = serde_json::from_value(next_json).map_err(|e| ("parse", e.to_string()))?;
    check_proof_write(Some(&before), &next, Author::Adrian).map_err(refusal)?;
    let predecessor = entry.get("supersedes").and_then(Value::as_str);
    if predecessor.is_some() && next.status != ProofStatus::Approved {
        return Err(bad(format!(
            "history entry for {proof_id}: `supersedes` is only valid on an approval"
        )));
    }
    if next.status == ProofStatus::Superseded {
        let successor_id = next.superseded_by.clone().unwrap_or_default();
        let (_, successor) = stored_by_proof(conn, scope, &successor_id)?.ok_or_else(|| {
            (
                ReasonCode::UnknownProof.as_str(),
                format!("successor `{successor_id}` is not stored for this scope"),
            )
        })?;
        let successor = successor.ok_or_else(|| {
            ("bad_state", format!("`{successor_id}` has no stored record (schema v1 row); re-import the channel first"))
        })?;
        check_supersession(&next, &successor).map_err(refusal)?;
    }
    let mut rows = vec![Row::of(&answer_id, &next)?];
    if next.status == ProofStatus::Approved {
        // Approval-time scope rule: no other approved proof in this scope may share subject, period
        // and units with a different value. A proof named in `supersedes` leaves approval in this write.
        if let Some((other, other_value)) = conflicting_approval(conn, scope, &next, predecessor)? {
            return Err((
                ReasonCode::ProofConflictScope.as_str(),
                format!(
                    "`{proof_id}` would approve {} for `{}` over the same period and units as approved `{other}`, which states {other_value}; supersede `{other}` in the same entry or leave it",
                    next.value, next.subject
                ),
            ));
        }
    }
    if let Some(pred_id) = predecessor {
        let (pred_answer, pred_record) =
            stored_by_proof(conn, scope, pred_id)?.ok_or_else(|| {
                (
                    ReasonCode::UnknownProof.as_str(),
                    format!("`{pred_id}` is not stored for this scope"),
                )
            })?;
        let pred = pred_record.ok_or_else(|| {
            (
                "bad_state",
                format!(
                    "`{pred_id}` has no stored record (schema v1 row); re-import the channel first"
                ),
            )
        })?;
        policy.retire_claims(
            conn,
            scope,
            pred_id,
            &serde_json::to_value(&pred).map_err(db_err)?,
        )?;
        let pred_next = superseded_record(&pred, proof_id, at)?;
        check_supersession(&pred_next, &next).map_err(refusal)?;
        rows.insert(0, Row::of(&pred_answer, &pred_next)?);
    }
    if next.status == ProofStatus::Approved {
        // P3 approval policy (decisions 2026-10-16): Adrian only, never out of withdrawn, not past the
        // 90-day collected expiry, and an explicit validUntil. Runs after the crate's transition and
        // conflict refusals, so those reason codes keep their order.
        policy.approval_policy(
            conn,
            scope,
            proof_id,
            "adrian",
            next.valid_until.as_deref(),
            Some(at),
        )?;
    }
    for row in &rows {
        upsert_proof(conn, scope, row)?;
    }
    Ok(true)
}

/// The predecessor of a same-write supersession, moved to `superseded` by Adrian.
fn superseded_record(pred: &Proof, successor: &str, at: &str) -> Result<Proof, Fail> {
    let mut json = serde_json::to_value(pred).map_err(db_err)?;
    let object: &mut Map<String, Value> = json
        .as_object_mut()
        .ok_or_else(|| ("internal", "a proof record is not an object".to_string()))?;
    object.insert("status".into(), Value::from("superseded"));
    object.insert("revision".into(), Value::from(pred.revision + 1));
    object.insert("supersedesRevision".into(), Value::from(pred.revision));
    object.insert("updatedAt".into(), Value::from(at));
    object.insert("supersededBy".into(), Value::from(successor));
    object.remove("approval");
    object.insert("permittedClaims".into(), Value::Array(Vec::new()));
    let next: Proof = serde_json::from_value(json).map_err(|e| ("parse", e.to_string()))?;
    check_proof_write(Some(pred), &next, Author::Adrian).map_err(refusal)?;
    Ok(next)
}

/// The approved proof in this scope that conflicts with `next`, by the crate's `conflicts_with`.
/// `skip` names the proof this write supersedes, which leaves approval in the same write.
fn conflicting_approval(
    conn: &Connection,
    scope: &Scope,
    next: &Proof,
    skip: Option<&str>,
) -> Result<Option<(String, String)>, Fail> {
    let mut stmt = conn
        .prepare(
            "SELECT proof_id, record_json FROM proofs
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND status = 'approved' AND proof_id != ?4",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(
            params![scope.venture, scope.channel, scope.account, next.id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
        )
        .map_err(db_err)?;
    for row in rows {
        let (id, json) = row.map_err(db_err)?;
        if skip == Some(id.as_str()) {
            continue;
        }
        let Some(json) = json else { continue };
        let other: Proof = serde_json::from_str(&json).map_err(db_err)?;
        if conflicts_with(next, &other) {
            return Ok(Some((id, other.value.as_str().to_string())));
        }
    }
    Ok(None)
}

/// `proof.apply_history`: applies the history file's entries in order as author `adrian`. Each entry
/// names the revision it produces; a stored revision at or past that number means the entry is in
/// effect and is counted as unchanged, so a re-run writes nothing. The first refused entry stops the
/// run and is reported with the crate's reason code; entries before it stay applied.
pub fn apply_history(
    store: &ChannelStore,
    files: &ChannelFiles,
    policy: &dyn ProofPolicy,
    root: &Path,
    input: Value,
) -> Result<Value, Fail> {
    let req: ApplyHistoryInput = serde_json::from_value(input)
        .map_err(|e| bad(format!("input needs `dir` and optional `file`: {e}")))?;
    let dir = dir_of(&req.dir);
    let channel = parse_channel(&read_json(&dir.join(files.scope))?, files.scope)?;
    let file = req.file.unwrap_or_else(|| files.history.to_string());
    let history = read_json(&dir.join(&file))?;
    if history.get("author").and_then(Value::as_str) != Some("adrian") {
        return Err(bad(format!(
            "{file}: author must be `adrian`; only Adrian writes proof status"
        )));
    }
    if scope_of(
        history.get("scope").unwrap_or(&Value::Null),
        "history scope",
    )? != channel.scope
    {
        return Err(bad(format!("{file} scope does not match {}", files.scope)));
    }
    let entries = history
        .get("entries")
        .and_then(Value::as_array)
        .ok_or_else(|| bad(format!("{file}: `entries` must be an array")))?;

    let (mut conn, _) = store.open(root)?;
    let scope = &channel.scope;
    require_channel(&conn, scope)?;

    let total = entries.len();
    let mut applied = 0u64;
    let mut unchanged = 0u64;
    let mut refused: Option<(usize, String, &'static str, String)> = None;
    {
        let tx = rightkit_db::write_txn(&mut conn).map_err(db_err)?;
        for (index, entry) in entries.iter().enumerate() {
            let proof_id = entry
                .get("proofId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            match apply_entry(&tx, policy, scope, entry) {
                Ok(true) => applied += 1,
                Ok(false) => unchanged += 1,
                Err((code, detail)) => {
                    refused = Some((index, proof_id, code, detail));
                    break;
                }
            }
        }
        // Commit the entries before a refusal: they were applied in order and stay applied.
        tx.commit().map_err(db_err)?;
    }
    if let Some((index, proof_id, code, detail)) = refused {
        return Err((
            code,
            format!(
                "entry {} of {total} ({proof_id}): {detail}; applied {applied} of {total} before this refusal",
                index + 1
            ),
        ));
    }
    let out = HistoryOutput {
        proofs: counts(&conn, scope)?,
        scope: channel.scope,
        applied,
        unchanged,
    };
    serde_json::to_value(out).map_err(db_err)
}

/// `channel.list`: every stored channel with its scope ids, sorted by scope.
pub fn list(store: &ChannelStore, root: &Path) -> Result<Value, Fail> {
    let (conn, _) = store.open(root)?;
    let mut stmt = conn
        .prepare("SELECT venture, channel, account, brand_code, monetised, asset_rights FROM channels ORDER BY venture, channel, account")
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(ChannelRow {
                scope: Scope {
                    venture: r.get(0)?,
                    channel: r.get(1)?,
                    account: r.get(2)?,
                },
                brand_code: r.get(3)?,
                monetised: r.get::<_, i64>(4)? != 0,
                asset_rights: r.get(5)?,
            })
        })
        .map_err(db_err)?;
    let channels = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
    serde_json::to_value(ChannelListOutput { channels }).map_err(db_err)
}

/// `proof.list`: proofs for exactly one stored channel scope. An unknown scope is `foreign_scope`.
pub fn proof_list(store: &ChannelStore, root: &Path, input: Value) -> Result<Value, Fail> {
    let req: ProofListInput = serde_json::from_value(input).map_err(|e| {
        bad(format!(
            "input needs `scope` {{venture, channel, account}}: {e}"
        ))
    })?;
    if let Some(status) = req.status.as_deref() {
        if !PROOF_STATUSES.contains(&status) {
            return Err(bad(format!(
                "status must be one of {}",
                PROOF_STATUSES.join(", ")
            )));
        }
    }
    let scope = req.scope;
    let (conn, _) = store.open(root)?;
    require_channel(&conn, &scope)?;
    let mut stmt = conn
        .prepare(
            "SELECT venture, channel, account, answer_id, proof_id, status, subject, value, units, origin,
                    observed_from, observed_to, source_excerpt, superseded_by, withdrawal_note
             FROM proofs
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND (?4 IS NULL OR status = ?4)
             ORDER BY answer_id",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(
            params![scope.venture, scope.channel, scope.account, req.status],
            |r| {
                Ok(ProofRow {
                    venture: r.get(0)?,
                    channel: r.get(1)?,
                    account: r.get(2)?,
                    answer_id: r.get(3)?,
                    proof_id: r.get(4)?,
                    status: r.get(5)?,
                    subject: r.get(6)?,
                    value: r.get(7)?,
                    units: r.get(8)?,
                    origin: r.get(9)?,
                    observed_from: r.get(10)?,
                    observed_to: r.get(11)?,
                    source_excerpt: r.get(12)?,
                    superseded_by: r.get(13)?,
                    withdrawal_note: r.get(14)?,
                })
            },
        )
        .map_err(db_err)?;
    let proofs = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
    serde_json::to_value(ProofListOutput { scope, proofs }).map_err(db_err)
}
