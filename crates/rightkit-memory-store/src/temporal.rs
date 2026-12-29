//! Cortex temporal validity and supersession.
//!
//! The store keeps the `TemporalFact` API, but both that API and the durable
//! `memories` lifecycle columns are read as [`TemporalValidityV1`].  Nothing is
//! copied to a second temporal table; `membrane_temporal_fact` is created with
//! `MemDb`'s schema.

use crate::MemDb;
use rightkit_db::rusqlite::{self, OptionalExtension};
use serde::{Deserialize, Serialize};

pub const TEMPORAL_VALIDITY_SCHEMA_VERSION: u32 = 1;
const UNKNOWN_AUTHORED_TIME: &str = "authored_time_unavailable";
const UNKNOWN_RECORDED_TIME: &str = "recorded_time_unavailable";

/// A timestamp whose absence is explicit and typed.  In particular,
/// `Unavailable` is never filled with the ingest timestamp.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", tag = "status")]
pub enum TemporalInstantV1 {
    Known { value: String },
    Unavailable { reason: String },
}

impl TemporalInstantV1 {
    pub fn known(value: impl Into<String>) -> Self {
        Self::Known {
            value: value.into(),
        }
    }

    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self::Unavailable {
            reason: reason.into(),
        }
    }

    fn value(&self) -> Option<&str> {
        match self {
            Self::Known { value } => Some(value),
            Self::Unavailable { .. } => None,
        }
    }

    fn reason(&self, default: &'static str) -> Option<&str> {
        match self {
            Self::Known { .. } => None,
            Self::Unavailable { reason } if !reason.trim().is_empty() => Some(reason),
            Self::Unavailable { .. } => Some(default),
        }
    }
}

/// Unified temporal vocabulary for both durable-memory and temporal-fact rows.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TemporalValidityV1 {
    pub record_id: String,
    pub subject: String,
    pub predicate: String,
    pub object: serde_json::Value,
    pub scope_id: String,
    pub authority: String,
    pub valid_at: TemporalInstantV1,
    pub recorded_at: TemporalInstantV1,
    pub invalid_at: Option<String>,
    pub superseded_by: Option<String>,
    pub revoked: bool,
    pub independently_verified: bool,
    pub expires_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TemporalTransitionV1 {
    pub from_record_id: String,
    pub to_record_id: String,
    pub invalid_at: String,
    pub transition_sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TemporalValidityReceiptV1 {
    pub schema_version: u32,
    pub record_id: String,
    pub payload_sha256: String,
    pub transitions: Vec<TemporalTransitionV1>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TemporalConflictV1 {
    pub reason: String,
    pub record_ids: Vec<String>,
}

/// A resolved read or an explicit conflict.  A conflict is not represented as
/// several records in `records`, which prevents callers from accidentally
/// blending incompatible values.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TemporalQueryOutcomeV1 {
    pub records: Vec<TemporalValidityV1>,
    pub conflict: Option<TemporalConflictV1>,
}

impl TemporalQueryOutcomeV1 {
    fn resolved(record: TemporalValidityV1) -> Self {
        Self {
            records: vec![record],
            conflict: None,
        }
    }

    fn conflict(record_ids: Vec<String>) -> Self {
        Self {
            records: Vec::new(),
            conflict: Some(TemporalConflictV1 {
                reason: "unresolved_temporal_conflict".into(),
                record_ids,
            }),
        }
    }
}

/// Shape used by the MCP temporal-fact operation.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TemporalFact {
    pub fact_id: String,
    pub subject: String,
    pub predicate: String,
    pub object: serde_json::Value,
    pub scope_id: String,
    pub authority: String,
    pub veracity: String,
    pub observed_at: String,
    pub valid_from: String,
    pub valid_until: Option<String>,
    pub expires_at: Option<String>,
    pub supersedes: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TemporalTransition {
    pub from_fact_id: String,
    pub to_fact_id: String,
    pub effective_at: String,
    pub transition_sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TemporalFactReceipt {
    pub fact_id: String,
    pub payload_sha256: String,
    pub transitions: Vec<TemporalTransition>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TemporalFactQuery {
    pub scope_chain: Vec<String>,
    pub subject: String,
    pub predicate: String,
    pub as_of: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ParsedUtcInstant {
    epoch_secs: i64,
    nanos: u32,
}

fn parse_ascii_digits(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    bytes.iter().try_fold(0u32, |acc, &d| {
        acc.checked_mul(10)?.checked_add((d - b'0') as u32)
    })
}

fn parse_utc_instant(value: &str) -> Option<ParsedUtcInstant> {
    let b = value.as_bytes();
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || !b.ends_with(b"Z")
    {
        return None;
    }
    let year = parse_ascii_digits(&b[0..4])? as i64;
    let month = parse_ascii_digits(&b[5..7])?;
    let day = parse_ascii_digits(&b[8..10])?;
    let hour = parse_ascii_digits(&b[11..13])?;
    let minute = parse_ascii_digits(&b[14..16])?;
    let second = parse_ascii_digits(&b[17..19])?;
    if !(1..=12).contains(&month)
        || day == 0
        || day > rightkit_time::days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let frac_part = &b[19..b.len() - 1];
    let nanos = if frac_part.is_empty() {
        0
    } else {
        if frac_part[0] != b'.' || frac_part.len() < 2 {
            return None;
        }
        let frac = &frac_part[1..];
        if !frac.iter().all(u8::is_ascii_digit) {
            return None;
        }
        if frac.len() > 9 && frac[9..].iter().any(|&d| d != b'0') {
            return None;
        }
        let mut scaled = 0u32;
        for k in 0..9 {
            let digit = frac.get(k).map_or(0, |&d| (d - b'0') as u32);
            scaled = scaled * 10 + digit;
        }
        scaled
    };
    let days = rightkit_time::days_from_civil(year, month, day);
    let epoch_secs = days
        .checked_mul(86_400)?
        .checked_add((hour * 3_600 + minute * 60 + second) as i64)?;
    Some(ParsedUtcInstant { epoch_secs, nanos })
}

fn valid_instant(value: &str) -> bool {
    parse_utc_instant(value).is_some()
}

fn compare_instants(a: &str, b: &str) -> std::cmp::Ordering {
    match (parse_utc_instant(a), parse_utc_instant(b)) {
        (Some(pa), Some(pb)) => pa.cmp(&pb),
        _ => a.cmp(b),
    }
}

fn digest<T: Serialize>(value: &T) -> Result<String, String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    Ok(format!(
        "sha256:{}",
        rightkit_fs::digest::sha256_bytes(&bytes)
    ))
}

fn authority_rank(value: &str) -> u8 {
    value
        .strip_prefix('A')
        .and_then(|n| n.parse::<u8>().ok())
        .unwrap_or(0)
}

fn timestamp_from_ms(value: i64) -> String {
    let seconds = value.div_euclid(1_000);
    let millis = value.rem_euclid(1_000);
    let days = seconds.div_euclid(86_400);
    let rem = seconds.rem_euclid(86_400);
    let (hour, minute, second) = (rem / 3_600, (rem % 3_600) / 60, rem % 60);
    let (year, month, day) = rightkit_time::civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

impl TemporalValidityV1 {
    fn validate(&self) -> Result<(), String> {
        if self.record_id.trim().is_empty()
            || self.subject.trim().is_empty()
            || self.predicate.trim().is_empty()
            || self.scope_id.trim().is_empty()
        {
            return Err("temporal_validity_identity_invalid".into());
        }
        for instant in [&self.valid_at, &self.recorded_at] {
            if let Some(value) = instant.value() {
                if !valid_instant(value) {
                    return Err("temporal_validity_timestamp_invalid".into());
                }
            } else if instant.reason(UNKNOWN_AUTHORED_TIME).is_none() {
                return Err("temporal_validity_unavailable_reason_missing".into());
            }
        }
        if self
            .invalid_at
            .as_deref()
            .is_some_and(|value| !valid_instant(value))
            || self
                .expires_at
                .as_deref()
                .is_some_and(|value| !valid_instant(value))
        {
            return Err("temporal_validity_timestamp_invalid".into());
        }
        if let (Some(valid_at), Some(invalid_at)) =
            (self.valid_at.value(), self.invalid_at.as_deref())
        {
            if compare_instants(invalid_at, valid_at).is_le() {
                return Err("temporal_validity_interval_invalid".into());
            }
        }
        if !matches!(
            self.authority.as_str(),
            "A0" | "A1" | "A2" | "A3" | "A4" | "A5"
        ) {
            return Err("temporal_validity_authority_invalid".into());
        }
        Ok(())
    }
}

/// Supplies the existing writer connection for each temporal operation.
pub trait TemporalDatabase {
    fn lock_temporal(&self) -> std::sync::MutexGuard<'_, rusqlite::Connection>;
}

impl TemporalDatabase for MemDb {
    fn lock_temporal(&self) -> std::sync::MutexGuard<'_, rusqlite::Connection> {
        self.lock()
    }
}

pub struct TemporalFactStore<D = MemDb> {
    pub(crate) db: D,
}

impl<D: TemporalDatabase> TemporalFactStore<D> {
    pub fn new(db: D) -> Self {
        Self { db }
    }

    /// Admit a record using the unified V1 vocabulary.  A single-valued key
    /// supersedes open predecessors; it never deletes them.
    pub fn record_validity(
        &self,
        record: TemporalValidityV1,
        single_valued: bool,
    ) -> Result<TemporalValidityReceiptV1, String> {
        self.record_validity_observed(record, single_valued, None)
    }

    /// Admit a validity record while durably preserving the instant the fact
    /// was *observed*.
    ///
    /// CTX-009 keeps observed, valid, recorded and expiry distinct.
    /// `TemporalValidityV1` is the validity view and carries only valid and
    /// recorded time, so a caller that knows the observation instant — the
    /// governed temporal admission path, which holds the proposer's
    /// `TemporalFact` — must pass it here or the fourth dimension is lost at
    /// the moment of admission. `None` means the writer genuinely has no
    /// observation instant; the column is then left empty rather than being
    /// backfilled from recorded time, which would silently conflate the two.
    pub fn record_validity_observed(
        &self,
        record: TemporalValidityV1,
        single_valued: bool,
        observed_at: Option<&str>,
    ) -> Result<TemporalValidityReceiptV1, String> {
        record.validate()?;
        let conn = self.db.lock_temporal();
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let payload_sha256 = digest(&record)?;

        if let Some(existing) = tx
            .query_row(
                "SELECT payload_sha256 FROM membrane_temporal_fact WHERE fact_id=?1",
                [&record.record_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
        {
            if existing != payload_sha256 {
                return Err("temporal_validity_conflict".into());
            }
            return Ok(TemporalValidityReceiptV1 {
                schema_version: TEMPORAL_VALIDITY_SCHEMA_VERSION,
                record_id: record.record_id,
                payload_sha256,
                transitions: Vec::new(),
            });
        }

        let valid_at = record.valid_at.value().map(str::to_owned);
        let mut transitions = Vec::new();
        if single_valued && valid_at.is_some() {
            let valid_at = valid_at.as_deref().expect("valid_at checked above");
            let mut stmt = tx
                .prepare(
                    "SELECT fact_id,valid_at FROM membrane_temporal_fact
                     WHERE scope_id=?1 AND subject=?2 AND predicate=?3
                       AND revoked=0 AND veracity <> 'revoked'
                       AND superseded_by IS NULL AND invalid_at IS NULL
                       AND valid_at IS NOT NULL ORDER BY valid_at,fact_id",
                )
                .map_err(|e| e.to_string())?;
            let current: Vec<(String, String)> = stmt
                .query_map(
                    rusqlite::params![record.scope_id, record.subject, record.predicate],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(|e| e.to_string())?
                .collect::<rusqlite::Result<_>>()
                .map_err(|e| e.to_string())?;
            if current
                .iter()
                .any(|(_, old_valid_at)| compare_instants(old_valid_at, valid_at).is_ge())
            {
                return Err("temporal_validity_conflict".into());
            }
            for (from_record_id, _) in current {
                let transition_sha256 = digest(&(
                    from_record_id.clone(),
                    record.record_id.clone(),
                    valid_at.to_string(),
                ))?;
                tx.execute(
                    "UPDATE membrane_temporal_fact
                     SET invalid_at=?1, superseded_by=?2, valid_until=?1,
                         supersedes=CASE WHEN supersedes IS NULL THEN ?2 ELSE supersedes END,
                         transition_sha256=?3
                     WHERE fact_id=?4",
                    rusqlite::params![
                        valid_at,
                        record.record_id,
                        transition_sha256,
                        from_record_id
                    ],
                )
                .map_err(|e| e.to_string())?;
                transitions.push(TemporalTransitionV1 {
                    from_record_id,
                    to_record_id: record.record_id.clone(),
                    invalid_at: valid_at.to_string(),
                    transition_sha256,
                });
            }
        }

        let valid_at_value = record.valid_at.value().map(str::to_owned);
        let recorded_at_value = record.recorded_at.value().map(str::to_owned);
        let valid_at_reason = record
            .valid_at
            .reason(UNKNOWN_AUTHORED_TIME)
            .map(str::to_owned);
        let recorded_at_reason = record
            .recorded_at
            .reason(UNKNOWN_RECORDED_TIME)
            .map(str::to_owned);
        let object_json = serde_json::to_string(&record.object).map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO membrane_temporal_fact
             (fact_id,subject,predicate,object_json,scope_id,authority,veracity,
              observed_at,valid_from,valid_until,expires_at,supersedes,payload_sha256,
              transition_sha256,valid_at,valid_at_unavailable_reason,recorded_at,
              recorded_at_unavailable_reason,invalid_at,superseded_by,revoked,
              independently_verified)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,NULL,?12,'',
                     ?19,?13,?14,?15,?10,?16,?17,?18)",
            rusqlite::params![
                record.record_id,
                record.subject,
                record.predicate,
                object_json,
                record.scope_id,
                record.authority,
                if record.revoked {
                    "revoked"
                } else {
                    "supported"
                },
                observed_at
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or(""),
                valid_at_value.as_deref().unwrap_or(""),
                record.invalid_at,
                record.expires_at,
                payload_sha256,
                valid_at_reason,
                recorded_at_value.as_deref(),
                recorded_at_reason,
                record.superseded_by,
                record.revoked as i64,
                record.independently_verified as i64,
                valid_at_value.as_deref(),
            ],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(TemporalValidityReceiptV1 {
            schema_version: TEMPORAL_VALIDITY_SCHEMA_VERSION,
            record_id: record.record_id,
            payload_sha256,
            transitions,
        })
    }

    /// Reconstruct canonical receipt after response loss. Transition rows are
    /// durable predecessors pointing at this record, so replay remains exact.
    pub fn validity_receipt(
        &self,
        record_id: &str,
    ) -> Result<Option<TemporalValidityReceiptV1>, String> {
        let conn = self.db.lock_temporal();
        let Some(payload_sha256) = conn
            .query_row(
                "SELECT payload_sha256 FROM membrane_temporal_fact WHERE fact_id=?1",
                [record_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        let mut statement = conn
            .prepare(
                "SELECT fact_id,invalid_at,transition_sha256 FROM membrane_temporal_fact
                 WHERE superseded_by=?1 ORDER BY fact_id",
            )
            .map_err(|error| error.to_string())?;
        let transitions = statement
            .query_map([record_id], |row| {
                Ok(TemporalTransitionV1 {
                    from_record_id: row.get(0)?,
                    to_record_id: record_id.to_owned(),
                    invalid_at: row.get(1)?,
                    transition_sha256: row.get(2)?,
                })
            })
            .map_err(|error| error.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| error.to_string())?;
        Ok(Some(TemporalValidityReceiptV1 {
            schema_version: TEMPORAL_VALIDITY_SCHEMA_VERSION,
            record_id: record_id.to_owned(),
            payload_sha256,
            transitions,
        }))
    }

    /// Alias named for the Cortex admission boundary.
    pub fn admit(
        &self,
        record: TemporalValidityV1,
        single_valued: bool,
    ) -> Result<TemporalValidityReceiptV1, String> {
        self.record_validity(record, single_valued)
    }

    /// Read with deterministic conflict ordering.  The returned `Err` is a
    /// typed compatibility error; callers needing structured detail should use
    /// `query_validity`.
    pub fn query_validity(
        &self,
        scope_chain: Vec<String>,
        subject: String,
        predicate: String,
        as_of: String,
    ) -> Result<TemporalQueryOutcomeV1, String> {
        if scope_chain.is_empty()
            || subject.trim().is_empty()
            || predicate.trim().is_empty()
            || !valid_instant(&as_of)
        {
            return Err("temporal_validity_query_invalid".into());
        }
        let conn = self.db.lock_temporal();
        for scope in scope_chain {
            let candidates = load_candidates(&conn, &scope, &subject, &predicate)?;
            if candidates.is_empty() {
                continue;
            }
            let outcome = resolve_candidates(candidates, &as_of);
            if outcome.conflict.is_some() {
                return Ok(outcome);
            }
            if !outcome.records.is_empty() {
                return Ok(outcome);
            }
        }
        Ok(TemporalQueryOutcomeV1 {
            records: Vec::new(),
            conflict: None,
        })
    }

    /// Short alias for callers that already have an as-of query boundary.
    pub fn query_as_of(
        &self,
        scope_chain: Vec<String>,
        subject: String,
        predicate: String,
        as_of: String,
    ) -> Result<TemporalQueryOutcomeV1, String> {
        self.query_validity(scope_chain, subject, predicate, as_of)
    }

    /// Read a durable `memories` row through the same canonical vocabulary.
    /// This is the compatibility read for rows that predate TemporalValidityV1.
    pub fn memory_validity(&self, record_id: &str) -> Result<Option<TemporalValidityV1>, String> {
        if record_id.trim().is_empty() {
            return Err("temporal_validity_identity_invalid".into());
        }
        let conn = self.db.lock_temporal();
        load_memory_record(&conn, record_id)
    }

    /// Return the complete predecessor/successor chain for one temporal fact.
    pub fn lineage(&self, record_id: &str) -> Result<Vec<TemporalValidityV1>, String> {
        if record_id.trim().is_empty() {
            return Err("temporal_validity_identity_invalid".into());
        }
        let conn = self.db.lock_temporal();
        if load_record(&conn, record_id)?.is_none() {
            return memory_lineage(&conn, record_id);
        }
        let mut current = record_id.to_string();
        let mut chain = Vec::new();
        while let Some(record) = load_record(&conn, &current)? {
            current = conn
                .query_row(
                    "SELECT fact_id FROM membrane_temporal_fact WHERE superseded_by=?1
                     ORDER BY valid_at,fact_id LIMIT 1",
                    [&current],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(|e| e.to_string())?
                .unwrap_or_default();
            chain.push(record);
            if current.is_empty() || chain.len() > 10_000 {
                break;
            }
        }
        chain.reverse();
        let mut successor = chain.last().and_then(|r| r.superseded_by.clone());
        while let Some(id) = successor {
            let Some(record) = load_record(&conn, &id)? else {
                break;
            };
            successor = record.superseded_by.clone();
            chain.push(record);
            if chain.len() > 10_000 {
                break;
            }
        }
        Ok(chain)
    }

    /// Existing temporal-fact write boundary, retained as an adapter over the
    /// unified storage columns.
    pub fn record(
        &self,
        fact: TemporalFact,
        single_valued: bool,
    ) -> Result<TemporalFactReceipt, String> {
        validate_fact(&fact)?;
        let conn = self.db.lock_temporal();
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let mut fact = fact;
        if let Some((existing, stored_supersedes)) = tx
            .query_row(
                "SELECT payload_sha256,supersedes FROM membrane_temporal_fact WHERE fact_id=?1",
                [&fact.fact_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?
        {
            fact.supersedes = stored_supersedes;
            if existing != digest(&fact)? {
                return Err("temporal_fact_conflict".into());
            }
            return Ok(TemporalFactReceipt {
                fact_id: fact.fact_id,
                payload_sha256: existing,
                transitions: Vec::new(),
            });
        }
        let mut transitions = Vec::new();
        if single_valued {
            let current: Vec<(String, String)> = tx
                .prepare(
                    "SELECT fact_id,valid_from FROM membrane_temporal_fact
                     WHERE scope_id=?1 AND subject=?2 AND predicate=?3
                       AND veracity='supported' AND valid_until IS NULL
                     ORDER BY valid_from,fact_id",
                )
                .map_err(|e| e.to_string())?
                .query_map(
                    rusqlite::params![fact.scope_id, fact.subject, fact.predicate],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(|e| e.to_string())?
                .collect::<rusqlite::Result<_>>()
                .map_err(|e| e.to_string())?;
            if !current.is_empty() && fact.supersedes.is_none() {
                fact.supersedes = Some(
                    current
                        .iter()
                        .map(|(id, _)| id.clone())
                        .collect::<Vec<_>>()
                        .join(","),
                );
            }
            if current
                .iter()
                .any(|(_, from)| compare_instants(from, &fact.valid_from).is_ge())
            {
                return Err("temporal_fact_conflict".into());
            }
            for (from_id, _) in current {
                let transition_sha256 = digest(&(
                    from_id.clone(),
                    fact.fact_id.clone(),
                    fact.valid_from.clone(),
                ))?;
                tx.execute(
                    "UPDATE membrane_temporal_fact SET valid_until=?1,invalid_at=?1,
                     superseded_by=?2,supersedes=CASE WHEN supersedes IS NULL THEN ?2 ELSE supersedes END,
                     transition_sha256=?3 WHERE fact_id=?4",
                    rusqlite::params![fact.valid_from, fact.fact_id, transition_sha256, from_id],
                )
                .map_err(|e| e.to_string())?;
                transitions.push(TemporalTransition {
                    from_fact_id: from_id,
                    to_fact_id: fact.fact_id.clone(),
                    effective_at: fact.valid_from.clone(),
                    transition_sha256,
                });
            }
        }
        let payload_sha256 = digest(&fact)?;
        tx.execute(
            "INSERT INTO membrane_temporal_fact
             (fact_id,subject,predicate,object_json,scope_id,authority,veracity,observed_at,
              valid_from,valid_until,expires_at,supersedes,payload_sha256,transition_sha256,
              valid_at,recorded_at,invalid_at,superseded_by,revoked,independently_verified)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,'',?9,?8,?10,NULL,?14,?15)",
            rusqlite::params![
                fact.fact_id,
                fact.subject,
                fact.predicate,
                serde_json::to_string(&fact.object).map_err(|e| e.to_string())?,
                fact.scope_id,
                fact.authority,
                fact.veracity,
                fact.observed_at,
                fact.valid_from,
                fact.valid_until,
                fact.expires_at,
                fact.supersedes,
                payload_sha256,
                (fact.veracity == "revoked") as i64,
                (fact.veracity == "independently_verified") as i64,
            ],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(TemporalFactReceipt {
            fact_id: fact.fact_id,
            payload_sha256,
            transitions,
        })
    }

    /// Compatibility query.  It uses the V1 resolver and therefore refuses to
    /// return an unresolved conflicting blend.
    pub fn query(&self, query: TemporalFactQuery) -> Result<Vec<TemporalFact>, String> {
        let outcome = self
            .query_validity(
                query.scope_chain,
                query.subject,
                query.predicate,
                query.as_of,
            )
            .map_err(|error| {
                if error == "temporal_validity_query_invalid" {
                    "temporal_fact_query_invalid".to_string()
                } else {
                    error
                }
            })?;
        if let Some(conflict) = outcome.conflict {
            return Err(format!(
                "temporal_conflict_unresolved:{}",
                conflict.record_ids.join(",")
            ));
        }
        // CTX-009 keeps observed, valid, recorded and expiry distinct.
        // `TemporalValidityV1` is the *validity* view and carries only valid /
        // recorded, so `TemporalFact::try_from` has to fall back to recorded
        // time for `observed_at`. Since recorded time became the admission
        // clock (rather than a copy of observed time), that fallback would
        // report the admission instant as the observation instant on this
        // compatibility surface. Re-read the durably stored observation from
        // `membrane_temporal_fact` so the fact-shaped read stays truthful;
        // rows with no fact-table entry (memory-derived validity) keep the
        // recorded-time fallback.
        let conn = self.db.lock_temporal();
        outcome
            .records
            .into_iter()
            .map(|record| {
                let observed = observed_at_for(&conn, &record.record_id);
                TemporalFact::try_from(record).map(|mut fact| {
                    if let Some(observed) = observed {
                        fact.observed_at = observed;
                    }
                    fact
                })
            })
            .collect()
    }
}

/// Durably stored observation instant for a fact id, if the fact table has one.
fn observed_at_for(conn: &rusqlite::Connection, fact_id: &str) -> Option<String> {
    conn.query_row(
        "SELECT observed_at FROM membrane_temporal_fact WHERE fact_id=?1",
        rusqlite::params![fact_id],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .filter(|value| !value.trim().is_empty())
}

fn load_candidates(
    conn: &rusqlite::Connection,
    scope: &str,
    subject: &str,
    predicate: &str,
) -> Result<Vec<TemporalValidityV1>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT fact_id,subject,predicate,object_json,scope_id,authority,veracity,
                    valid_at,valid_at_unavailable_reason,recorded_at,
                    recorded_at_unavailable_reason,invalid_at,superseded_by,expires_at,
                    revoked,independently_verified
             FROM membrane_temporal_fact
             WHERE scope_id=?1 AND subject=?2 AND predicate=?3
             ORDER BY fact_id",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params![scope, subject, predicate], |row| {
            let veracity: String = row.get(6)?;
            let valid_at: Option<String> = row.get(7)?;
            let valid_at = valid_at.filter(|value| !value.is_empty());
            let valid_at_reason: Option<String> = row.get(8)?;
            let recorded_at: Option<String> = row.get(9)?;
            let recorded_at = recorded_at.filter(|value| !value.is_empty());
            let recorded_at_reason: Option<String> = row.get(10)?;
            Ok(TemporalValidityV1 {
                record_id: row.get(0)?,
                subject: row.get(1)?,
                predicate: row.get(2)?,
                object: serde_json::from_str(&row.get::<_, String>(3)?)
                    .unwrap_or(serde_json::Value::Null),
                scope_id: row.get(4)?,
                authority: row.get(5)?,
                valid_at: valid_at.map(TemporalInstantV1::known).unwrap_or_else(|| {
                    TemporalInstantV1::unavailable(
                        valid_at_reason.unwrap_or_else(|| UNKNOWN_AUTHORED_TIME.into()),
                    )
                }),
                recorded_at: recorded_at
                    .map(TemporalInstantV1::known)
                    .unwrap_or_else(|| {
                        TemporalInstantV1::unavailable(
                            recorded_at_reason.unwrap_or_else(|| UNKNOWN_RECORDED_TIME.into()),
                        )
                    }),
                invalid_at: row.get(11)?,
                superseded_by: row.get(12)?,
                revoked: row.get::<_, i64>(14)? != 0 || veracity == "revoked",
                independently_verified: row.get::<_, i64>(15)? != 0
                    || veracity == "independently_verified",
                expires_at: row.get(13)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>()
        .map_err(|e| e.to_string())
}

fn ended_at_or_before(record: &TemporalValidityV1, as_of: &str) -> bool {
    record
        .invalid_at
        .as_deref()
        .is_some_and(|invalid_at| compare_instants(invalid_at, as_of).is_le())
        || record
            .expires_at
            .as_deref()
            .is_some_and(|expires_at| compare_instants(expires_at, as_of).is_le())
}

fn valid_at_requested_time(record: &TemporalValidityV1, as_of: &str) -> bool {
    let Some(valid_at) = record.valid_at.value() else {
        return false;
    };
    compare_instants(valid_at, as_of).is_le() && !ended_at_or_before(record, as_of)
}

fn resolve_candidates(
    mut candidates: Vec<TemporalValidityV1>,
    as_of: &str,
) -> TemporalQueryOutcomeV1 {
    // The stages are intentionally separate.  In particular, authority is not
    // allowed to rescue a record that is not valid at the requested instant.
    candidates.retain(|record| !record.revoked);
    if candidates.is_empty() {
        return TemporalQueryOutcomeV1 {
            records: Vec::new(),
            conflict: None,
        };
    }
    let known_valid_times = candidates
        .iter()
        .any(|record| record.valid_at.value().is_some());
    // Known end bounds (`invalid_at`, `expires_at`) exclude a row at and after
    // that instant regardless of whether `valid_at` is known.
    candidates.retain(|record| !ended_at_or_before(record, as_of));
    if candidates.is_empty() {
        return TemporalQueryOutcomeV1 {
            records: Vec::new(),
            conflict: None,
        };
    }
    let valid_now: Vec<_> = candidates
        .iter()
        .filter(|record| valid_at_requested_time(record, as_of))
        .cloned()
        .collect();
    if !valid_now.is_empty() {
        candidates = valid_now;
    } else if known_valid_times {
        // A future or already-invalid known record is not a valid fallback for
        // an as-of read.  Unknown authored time remains representable only when
        // there is no known temporal candidate at all.
        return TemporalQueryOutcomeV1 {
            records: Vec::new(),
            conflict: None,
        };
    }
    let highest_authority = candidates
        .iter()
        .map(|record| authority_rank(&record.authority))
        .max()
        .unwrap_or(0);
    candidates.retain(|record| authority_rank(&record.authority) == highest_authority);
    let independently_verified = candidates
        .iter()
        .any(|record| record.independently_verified);
    if independently_verified {
        candidates.retain(|record| record.independently_verified);
    }

    let first_object = candidates.first().map(|record| &record.object);
    if candidates
        .iter()
        .any(|record| Some(&record.object) != first_object)
    {
        candidates.sort_by(|left, right| left.record_id.cmp(&right.record_id));
        return TemporalQueryOutcomeV1::conflict(
            candidates
                .into_iter()
                .map(|record| record.record_id)
                .collect(),
        );
    }
    candidates.sort_by(|left, right| left.record_id.cmp(&right.record_id));
    TemporalQueryOutcomeV1::resolved(candidates.remove(0))
}

fn load_memory_record(
    conn: &rusqlite::Connection,
    record_id: &str,
) -> Result<Option<TemporalValidityV1>, String> {
    let row = conn
        .query_row(
            "SELECT id,content,scope_id,authority,effective_from_ms,created_at,
                    effective_until_ms,superseded_by,expires_at_ms,lifecycle_state
             FROM memories WHERE id=?1",
            [record_id],
            |row| {
                let lifecycle: String = row.get(9)?;
                let valid_at: Option<i64> = row.get(4)?;
                let recorded_at: String = row.get(5)?;
                Ok(TemporalValidityV1 {
                    record_id: row.get(0)?,
                    subject: format!("memory:{}", record_id),
                    predicate: "content".into(),
                    object: serde_json::Value::String(row.get(1)?),
                    scope_id: row.get(2)?,
                    authority: row.get(3)?,
                    valid_at: valid_at
                        .map(timestamp_from_ms)
                        .map(TemporalInstantV1::known)
                        .unwrap_or_else(|| {
                            TemporalInstantV1::unavailable(UNKNOWN_AUTHORED_TIME.to_string())
                        }),
                    recorded_at: if recorded_at.is_empty() {
                        TemporalInstantV1::unavailable(UNKNOWN_RECORDED_TIME.to_string())
                    } else {
                        TemporalInstantV1::known(recorded_at)
                    },
                    invalid_at: row.get::<_, Option<i64>>(6)?.map(timestamp_from_ms),
                    superseded_by: row.get(7)?,
                    expires_at: row.get::<_, Option<i64>>(8)?.map(timestamp_from_ms),
                    revoked: lifecycle == "revoked",
                    independently_verified: false,
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(row)
}

fn memory_lineage(
    conn: &rusqlite::Connection,
    record_id: &str,
) -> Result<Vec<TemporalValidityV1>, String> {
    let mut current = record_id.to_string();
    let mut chain = Vec::new();
    while let Some(record) = load_memory_record(conn, &current)? {
        current = conn
            .query_row(
                "SELECT id FROM memories WHERE superseded_by=?1
                 ORDER BY effective_from_ms,id LIMIT 1",
                [&current],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        chain.push(record);
        if current.is_empty() || chain.len() > 10_000 {
            break;
        }
    }
    chain.reverse();
    let mut successor = chain.last().and_then(|record| record.superseded_by.clone());
    while let Some(id) = successor {
        let Some(record) = load_memory_record(conn, &id)? else {
            break;
        };
        successor = record.superseded_by.clone();
        chain.push(record);
        if chain.len() > 10_000 {
            break;
        }
    }
    Ok(chain)
}

fn load_record(
    conn: &rusqlite::Connection,
    record_id: &str,
) -> Result<Option<TemporalValidityV1>, String> {
    let row = conn
        .query_row(
            "SELECT subject,predicate,scope_id,object_json,authority,veracity,valid_at,
                    valid_at_unavailable_reason,recorded_at,recorded_at_unavailable_reason,
                    invalid_at,superseded_by,expires_at,revoked,independently_verified
             FROM membrane_temporal_fact WHERE fact_id=?1",
            [record_id],
            |row| {
                let veracity: String = row.get(5)?;
                let valid_at: Option<String> = row.get(6)?;
                let valid_at = valid_at.filter(|value| !value.is_empty());
                let valid_at_reason: Option<String> = row.get(7)?;
                let recorded_at: Option<String> = row.get(8)?;
                let recorded_at = recorded_at.filter(|value| !value.is_empty());
                let recorded_at_reason: Option<String> = row.get(9)?;
                Ok(TemporalValidityV1 {
                    record_id: record_id.to_string(),
                    subject: row.get(0)?,
                    predicate: row.get(1)?,
                    scope_id: row.get(2)?,
                    object: serde_json::from_str(&row.get::<_, String>(3)?)
                        .unwrap_or(serde_json::Value::Null),
                    authority: row.get(4)?,
                    valid_at: valid_at.map(TemporalInstantV1::known).unwrap_or_else(|| {
                        TemporalInstantV1::unavailable(
                            valid_at_reason.unwrap_or_else(|| UNKNOWN_AUTHORED_TIME.into()),
                        )
                    }),
                    recorded_at: recorded_at
                        .map(TemporalInstantV1::known)
                        .unwrap_or_else(|| {
                            TemporalInstantV1::unavailable(
                                recorded_at_reason.unwrap_or_else(|| UNKNOWN_RECORDED_TIME.into()),
                            )
                        }),
                    invalid_at: row.get(10)?,
                    superseded_by: row.get(11)?,
                    expires_at: row.get(12)?,
                    revoked: row.get::<_, i64>(13)? != 0 || veracity == "revoked",
                    independently_verified: row.get::<_, i64>(14)? != 0
                        || veracity == "independently_verified",
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(row)
}

impl TryFrom<TemporalValidityV1> for TemporalFact {
    type Error = String;

    fn try_from(record: TemporalValidityV1) -> Result<Self, Self::Error> {
        let valid_from = record
            .valid_at
            .value()
            .ok_or_else(|| "temporal_fact_valid_at_unavailable".to_string())?;
        let observed_at = record
            .recorded_at
            .value()
            .ok_or_else(|| "temporal_fact_recorded_at_unavailable".to_string())?;
        Ok(Self {
            fact_id: record.record_id,
            subject: record.subject,
            predicate: record.predicate,
            object: record.object,
            scope_id: record.scope_id,
            authority: record.authority,
            veracity: if record.revoked {
                "revoked".into()
            } else {
                "supported".into()
            },
            observed_at: observed_at.into(),
            valid_from: valid_from.into(),
            valid_until: record.invalid_at,
            expires_at: record.expires_at,
            supersedes: record.superseded_by,
        })
    }
}

fn validate_fact(f: &TemporalFact) -> Result<(), String> {
    if f.fact_id.trim().is_empty()
        || f.subject.trim().is_empty()
        || f.predicate.trim().is_empty()
        || f.scope_id.trim().is_empty()
    {
        return Err("temporal_fact_identity_invalid".into());
    }
    if !valid_instant(&f.observed_at)
        || !valid_instant(&f.valid_from)
        || f.valid_until.as_deref().is_some_and(|v| !valid_instant(v))
        || f.expires_at.as_deref().is_some_and(|v| !valid_instant(v))
    {
        return Err("temporal_fact_timestamp_invalid".into());
    }
    if f.valid_until
        .as_deref()
        .is_some_and(|v| compare_instants(v, &f.valid_from).is_le())
    {
        return Err("temporal_fact_interval_invalid".into());
    }
    if !matches!(
        f.authority.as_str(),
        "A0" | "A1" | "A2" | "A3" | "A4" | "A5"
    ) {
        return Err("temporal_fact_authority_invalid".into());
    }
    Ok(())
}

/// Validate caller temporal payload without mutating canonical state.
pub fn validate_fact_proposal(fact: &TemporalFact) -> Result<(), String> {
    validate_fact(fact)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(id: &str, valid_from: &str, object: serde_json::Value) -> TemporalFact {
        TemporalFact {
            fact_id: id.to_string(),
            subject: "user".to_string(),
            predicate: "lives_in".to_string(),
            object,
            scope_id: "global".to_string(),
            authority: "A2".to_string(),
            veracity: "supported".to_string(),
            observed_at: "2026-01-01T00:00:00Z".to_string(),
            valid_from: valid_from.to_string(),
            valid_until: None,
            expires_at: None,
            supersedes: None,
        }
    }

    #[test]
    fn valid_instant_accepts_utc_seconds_with_optional_fraction() {
        assert!(valid_instant("2026-01-02T03:04:05Z"));
        assert!(valid_instant("2026-01-02T03:04:05.678Z"));
    }

    #[test]
    fn valid_instant_rejects_malformed_timestamps() {
        for bad in [
            "",
            "2026-01-02",
            "2026-01-02T03:04:05",
            "2026-01-02T03:04:05+00:00",
            "2026/01/02T03:04:05Z",
            "2026-01-02 03:04:05Z",
            "2026-01-02T03:04:0xZ",
        ] {
            assert!(!valid_instant(bad), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn timestamp_from_ms_formats_epoch_leap_days_and_negative_values() {
        assert_eq!(timestamp_from_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            timestamp_from_ms(1_700_000_000_123),
            "2023-11-14T22:13:20.123Z"
        );
        assert_eq!(
            timestamp_from_ms(951_782_400_000),
            "2000-02-29T00:00:00.000Z"
        );
        assert_eq!(timestamp_from_ms(-1), "1969-12-31T23:59:59.999Z");
    }

    #[test]
    fn timestamp_from_ms_output_is_a_valid_instant() {
        assert!(valid_instant(&timestamp_from_ms(1_234_567_890_123)));
    }

    #[test]
    fn authority_rank_parses_a_levels_and_defaults_to_zero() {
        assert_eq!(authority_rank("A0"), 0);
        assert_eq!(authority_rank("A5"), 5);
        assert_eq!(authority_rank("B3"), 0);
        assert_eq!(authority_rank("A"), 0);
        assert_eq!(authority_rank(""), 0);
    }

    #[test]
    fn digest_is_deterministic_and_sha256_prefixed() {
        let a = digest(&serde_json::json!({"k": 1})).unwrap();
        let b = digest(&serde_json::json!({"k": 1})).unwrap();
        let c = digest(&serde_json::json!({"k": 2})).unwrap();
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a.starts_with("sha256:"));
    }

    #[test]
    fn unavailable_instant_has_no_value_and_defaults_blank_reasons() {
        let known = TemporalInstantV1::known("2026-01-01T00:00:00Z");
        assert_eq!(known.value(), Some("2026-01-01T00:00:00Z"));
        assert_eq!(known.reason("default"), None);

        let blank = TemporalInstantV1::unavailable("   ");
        assert_eq!(blank.value(), None);
        assert_eq!(blank.reason("default"), Some("default"));

        let explained = TemporalInstantV1::unavailable("no clock");
        assert_eq!(explained.reason("default"), Some("no clock"));
    }

    #[test]
    fn fact_proposal_validation_reports_specific_error_codes() {
        let good = fact("f1", "2026-01-01T00:00:00Z", serde_json::json!("Paris"));
        assert_eq!(validate_fact_proposal(&good), Ok(()));

        let mut blank_subject = good.clone();
        blank_subject.subject = "  ".to_string();
        assert_eq!(
            validate_fact_proposal(&blank_subject),
            Err("temporal_fact_identity_invalid".to_string())
        );

        let mut bad_time = good.clone();
        bad_time.valid_from = "yesterday".to_string();
        assert_eq!(
            validate_fact_proposal(&bad_time),
            Err("temporal_fact_timestamp_invalid".to_string())
        );

        let mut backwards = good.clone();
        backwards.valid_until = Some(good.valid_from.clone());
        assert_eq!(
            validate_fact_proposal(&backwards),
            Err("temporal_fact_interval_invalid".to_string())
        );

        let mut bad_authority = good.clone();
        bad_authority.authority = "A9".to_string();
        assert_eq!(
            validate_fact_proposal(&bad_authority),
            Err("temporal_fact_authority_invalid".to_string())
        );
    }

    #[test]
    fn recording_the_same_fact_twice_is_idempotent_but_changed_payload_conflicts() {
        let store = TemporalFactStore::new(MemDb::open_in_memory());
        let original = fact("f1", "2026-01-01T00:00:00Z", serde_json::json!("Paris"));
        let first = store.record(original.clone(), false).unwrap();
        let again = store.record(original, false).unwrap();
        assert_eq!(first.fact_id, "f1");
        assert_eq!(first.payload_sha256, again.payload_sha256);
        assert!(again.transitions.is_empty());

        let changed = fact("f1", "2026-01-01T00:00:00Z", serde_json::json!("Rome"));
        assert_eq!(
            store.record(changed, false).unwrap_err(),
            "temporal_fact_conflict"
        );
    }

    #[test]
    fn single_valued_record_closes_the_previous_fact_with_a_transition() {
        let db = MemDb::open_in_memory();
        let store = TemporalFactStore::new(db.clone());
        store
            .record(
                fact("f1", "2026-01-01T00:00:00Z", serde_json::json!("Paris")),
                true,
            )
            .unwrap();
        let receipt = store
            .record(
                fact("f2", "2026-02-01T00:00:00Z", serde_json::json!("Rome")),
                true,
            )
            .unwrap();

        assert_eq!(receipt.transitions.len(), 1);
        let transition = &receipt.transitions[0];
        assert_eq!(transition.from_fact_id, "f1");
        assert_eq!(transition.to_fact_id, "f2");
        assert_eq!(transition.effective_at, "2026-02-01T00:00:00Z");
        assert!(transition.transition_sha256.starts_with("sha256:"));

        let (valid_until, superseded_by): (Option<String>, Option<String>) = db
            .lock()
            .query_row(
                "SELECT valid_until, superseded_by FROM membrane_temporal_fact WHERE fact_id='f1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(valid_until.as_deref(), Some("2026-02-01T00:00:00Z"));
        assert_eq!(superseded_by.as_deref(), Some("f2"));

        let stale = store.record(
            fact("f3", "2025-01-01T00:00:00Z", serde_json::json!("Oslo")),
            true,
        );
        assert_eq!(stale.unwrap_err(), "temporal_fact_conflict");
    }

    #[test]
    fn parsed_utc_instants_validate_calendar_clock_and_order_fractional_seconds() {
        // Calendar and clock range checks, including leap years.
        assert!(valid_instant("2024-02-29T23:59:59.999999999Z"));
        for bad in [
            "2026-02-29T00:00:00Z",
            "2026-00-01T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-01-00T00:00:00Z",
            "2026-04-31T00:00:00Z",
            "2026-01-02T24:00:00Z",
            "2026-01-02T03:60:00Z",
            "2026-01-02T03:04:60Z",
            "2026-01-02T03:04:05.Z",
        ] {
            assert!(!valid_instant(bad), "{bad} must be rejected");
        }

        // Ordering across whole seconds, fractional seconds, and trailing-zero spellings.
        let t0 = parse_utc_instant("2026-01-02T03:04:05Z").unwrap();
        let t0_zero = parse_utc_instant("2026-01-02T03:04:05.000Z").unwrap();
        let t5 = parse_utc_instant("2026-01-02T03:04:05.5Z").unwrap();
        let t5_zero = parse_utc_instant("2026-01-02T03:04:05.500Z").unwrap();
        let t678 = parse_utc_instant("2026-01-02T03:04:05.678Z").unwrap();
        assert_eq!(t0, t0_zero);
        assert!(t0 < t5);
        assert_eq!(t5, t5_zero);
        assert!(t5 < t678);

        // Validation accepts valid whole->fractional intervals and rejects equal trailing-zero bounds.
        let mut ok_interval = fact("fi-ok", "2026-01-02T03:04:05Z", serde_json::json!("A"));
        ok_interval.valid_until = Some("2026-01-02T03:04:05.678Z".to_string());
        assert_eq!(validate_fact_proposal(&ok_interval), Ok(()));

        let mut eq_interval = fact("fi-eq", "2026-01-02T03:04:05Z", serde_json::json!("A"));
        eq_interval.valid_until = Some("2026-01-02T03:04:05.000Z".to_string());
        assert_eq!(
            validate_fact_proposal(&eq_interval),
            Err("temporal_fact_interval_invalid".to_string())
        );

        // Supersession and as-of queries order whole and fractional seconds by instant.
        let store = TemporalFactStore::new(MemDb::open_in_memory());
        store
            .record(
                fact("f0", "2026-01-02T03:04:05Z", serde_json::json!("zero")),
                true,
            )
            .expect("admit whole-second fact");
        store
            .record(
                fact("f5", "2026-01-02T03:04:05.5Z", serde_json::json!("half")),
                true,
            )
            .expect("fractional second later in same second must supersede whole second");
        assert_eq!(
            store.record(
                fact(
                    "f5-dup-time",
                    "2026-01-02T03:04:05.500Z",
                    serde_json::json!("same-instant"),
                ),
                true,
            ),
            Err("temporal_fact_conflict".to_string()),
            "equivalent trailing-zero spelling must be rejected as non-advancing"
        );
        store
            .record(
                fact(
                    "f678",
                    "2026-01-02T03:04:05.678Z",
                    serde_json::json!("later"),
                ),
                true,
            )
            .expect("later fractional second must supersede earlier fraction");

        let at_zero = store
            .query_validity(
                vec!["global".into()],
                "user".into(),
                "lives_in".into(),
                "2026-01-02T03:04:05.000Z".into(),
            )
            .unwrap();
        assert_eq!(at_zero.records.len(), 1);
        assert_eq!(at_zero.records[0].record_id, "f0");

        let at_half = store
            .query_validity(
                vec!["global".into()],
                "user".into(),
                "lives_in".into(),
                "2026-01-02T03:04:05.500Z".into(),
            )
            .unwrap();
        assert_eq!(at_half.records.len(), 1);
        assert_eq!(at_half.records[0].record_id, "f5");

        let at_later = store
            .query_validity(
                vec!["global".into()],
                "user".into(),
                "lives_in".into(),
                "2026-01-02T03:04:05.678Z".into(),
            )
            .unwrap();
        assert_eq!(at_later.records.len(), 1);
        assert_eq!(at_later.records[0].record_id, "f678");
    }

    #[test]
    fn unknown_valid_at_respects_expiry_and_falls_through_to_next_scope() {
        let store = TemporalFactStore::new(MemDb::open_in_memory());
        let expiring_unknown_start = TemporalValidityV1 {
            record_id: "r-local-expiring".into(),
            subject: "user".into(),
            predicate: "editor".into(),
            object: serde_json::json!("vim"),
            scope_id: "workspace".into(),
            authority: "A3".into(),
            valid_at: TemporalInstantV1::unavailable("authored_time_unavailable"),
            recorded_at: TemporalInstantV1::known("2026-01-01T00:00:00Z"),
            invalid_at: None,
            superseded_by: None,
            revoked: false,
            independently_verified: false,
            expires_at: Some("2026-01-02T03:04:05.500Z".into()),
        };
        let fallback_global = TemporalValidityV1 {
            record_id: "r-global-active".into(),
            subject: "user".into(),
            predicate: "editor".into(),
            object: serde_json::json!("helix"),
            scope_id: "global".into(),
            authority: "A2".into(),
            valid_at: TemporalInstantV1::known("2026-01-01T00:00:00Z"),
            recorded_at: TemporalInstantV1::known("2026-01-01T00:00:00Z"),
            invalid_at: None,
            superseded_by: None,
            revoked: false,
            independently_verified: false,
            expires_at: None,
        };
        store
            .record_validity(expiring_unknown_start, false)
            .expect("admit unknown-start expiring record");
        store
            .record_validity(fallback_global, false)
            .expect("admit fallback record in next scope");

        // Before expiry, the workspace unknown-start record is returned.
        let before = store
            .query_validity(
                vec!["workspace".into(), "global".into()],
                "user".into(),
                "editor".into(),
                "2026-01-02T03:04:05Z".into(),
            )
            .unwrap();
        assert_eq!(before.records.len(), 1);
        assert_eq!(before.records[0].record_id, "r-local-expiring");

        // At exact expiry (using equivalent fractional spelling), it is excluded and global wins.
        let at_expiry = store
            .query_validity(
                vec!["workspace".into(), "global".into()],
                "user".into(),
                "editor".into(),
                "2026-01-02T03:04:05.5Z".into(),
            )
            .unwrap();
        assert_eq!(at_expiry.records.len(), 1);
        assert_eq!(at_expiry.records[0].record_id, "r-global-active");

        // After expiry, it stays excluded and global wins.
        let after_expiry = store
            .query_validity(
                vec!["workspace".into(), "global".into()],
                "user".into(),
                "editor".into(),
                "2026-01-03T00:00:00Z".into(),
            )
            .unwrap();
        assert_eq!(after_expiry.records.len(), 1);
        assert_eq!(after_expiry.records[0].record_id, "r-global-active");
    }
}
