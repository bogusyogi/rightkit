//! Who may approve a proof and when (decisions 2026-10-16): only a named approver, only a collected proof,
//! never a withdrawn one under the same id, not after the collected expiry, and with an explicit
//! `validUntil`. A collected proof past the expiry is marked; the record stays.
//!
//! This is the policy on top of the status rules. The write itself still passes [`crate::check_proof_write`].

use rightkit_time::zones;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::Scope;
use crate::review::{db_err, instant, text_at};
use crate::store::{ProofRow, ProofStore, ReviewError};
use crate::ReasonCode;

const DAY_SECS: i64 = 86_400;

/// The product's approval settings.
#[derive(Debug, Clone, Copy)]
pub struct ApprovalRules<'a> {
    /// The authors that may approve, compared exactly. Empty refuses every approval.
    pub approvers: &'a [&'a str],
    /// The name the refusal message gives the approver.
    pub approver_name: &'a str,
    /// Days a collected proof may wait for approval.
    pub collected_expiry_days: i64,
}

/// One approval asked for. `valid_until` is the date the approving write sets; when absent the stored one
/// counts. `now` is a UTC instant (the clock when absent).
#[derive(Debug, Clone, Copy)]
pub struct ApprovalRequest<'a> {
    pub scope: &'a Scope,
    pub proof_id: &'a str,
    pub author: &'a str,
    pub valid_until: Option<&'a str>,
    pub now: Option<&'a str>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExpireCollectedOutput {
    pub scope: Scope,
    pub expired: Vec<String>,
    pub expired_total: u64,
}

/// True when the record was last updated more than `days` before `now_secs`.
fn past_expiry(record: &Value, now_secs: i64, days: i64) -> Result<bool, ReviewError> {
    let updated = zones::parse_instant(text_at(record, "/updatedAt"), "proof updatedAt")
        .map_err(|(code, message)| ReviewError::new(code, message))?;
    Ok(now_secs.saturating_sub(updated) > days.saturating_mul(DAY_SECS))
}

/// Refuses an approval the policy does not allow. Call it before writing an approval; it writes nothing and
/// does not itself check that the scope is a stored channel (see [`approval_check`]).
pub fn approval_policy<S: ProofStore + ?Sized>(
    store: &S,
    rules: &ApprovalRules<'_>,
    request: &ApprovalRequest<'_>,
) -> Result<(), ReviewError> {
    let ApprovalRequest {
        scope,
        proof_id,
        author,
        valid_until,
        now,
    } = *request;
    if !rules.approvers.contains(&author) {
        return Err(ReviewError::new(
            ReasonCode::AuthorForbidden.as_str(),
            format!(
                "only {} approves a proof; `{author}` may not",
                rules.approver_name
            ),
        ));
    }
    let raw = store.proof_record(scope, proof_id)?.ok_or_else(|| {
        ReviewError::new(
            ReasonCode::UnknownProof.as_str(),
            format!("`{proof_id}` is not stored for this scope"),
        )
    })?;
    let record: Value = serde_json::from_str(&raw).map_err(db_err)?;
    match text_at(&record, "/status") {
        "collected" => {}
        "withdrawn" => {
            return Err(ReviewError::new(
                ReasonCode::ProofWithdrawn.as_str(),
                format!("`{proof_id}` was withdrawn; a corrected fact is a new proof id"),
            ))
        }
        other => {
            return Err(ReviewError::new(
                ReasonCode::IllegalTransition.as_str(),
                format!("`{proof_id}` is {other}; only a collected proof is approved"),
            ))
        }
    }
    let now_secs = instant(now)?;
    let late = past_expiry(&record, now_secs, rules.collected_expiry_days)?;
    if store.is_marked_expired(scope, proof_id)? || late {
        return Err(ReviewError::new(
            "E_COLLECTED_EXPIRED",
            format!(
                "`{proof_id}` was collected over {} days ago and cannot be approved; collect it again",
                rules.collected_expiry_days
            ),
        ));
    }
    let until = valid_until.or_else(|| record.get("validUntil").and_then(Value::as_str));
    if until.is_none_or(|u| u.trim().is_empty()) {
        return Err(ReviewError::new(
            "E_VALID_UNTIL_REQUIRED",
            format!("approving `{proof_id}` needs an explicit validUntil date"),
        ));
    }
    Ok(())
}

/// Would this approval be allowed now? [`approval_policy`] for a stored channel; writes nothing.
pub fn approval_check<S: ProofStore + ?Sized>(
    store: &S,
    rules: &ApprovalRules<'_>,
    request: &ApprovalRequest<'_>,
) -> Result<(), ReviewError> {
    store.require_scope(request.scope)?;
    approval_policy(store, rules, request)
}

/// Marks every collected proof of the scope that waited past the expiry.
pub fn expire_collected<S: ProofStore + ?Sized>(
    store: &S,
    rules: &ApprovalRules<'_>,
    scope: &Scope,
    now: Option<&str>,
) -> Result<ExpireCollectedOutput, ReviewError> {
    store.require_scope(scope)?;
    let now_secs = instant(now)?;
    let stamp = zones::format_instant(now_secs);
    let mut expired = Vec::new();
    for ProofRow {
        proof_id,
        status,
        record_json,
    } in store.proof_rows(scope)?
    {
        if status != "collected" {
            continue;
        }
        let record: Value = serde_json::from_str(&record_json).map_err(db_err)?;
        if past_expiry(&record, now_secs, rules.collected_expiry_days)?
            && !store.is_marked_expired(scope, &proof_id)?
        {
            store.mark_expired(scope, &proof_id, &stamp)?;
            expired.push(proof_id);
        }
    }
    Ok(ExpireCollectedOutput {
        scope: scope.clone(),
        expired,
        expired_total: store.expired_count(scope)?,
    })
}
