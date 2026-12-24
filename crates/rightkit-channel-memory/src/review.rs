//! Claim review (contract §5): the 13-step match for every claim annotation, the unbound-number scan, the
//! review epoch and the retired-claim-text rule. A review is recorded.
//!
//! A span states a number only when it holds the whole number as the text writes it, and a number is bound
//! only when a span holds all of it: a claim for `1,240` does not cover `21,240`. Numbers are read by
//! `rightkit-content-proof`. This review does not look for hidden characters; a publisher also runs the text
//! gate.

use std::collections::BTreeSet;

use rightkit_content_proof::claims::{span_states_number, unbound_numbers};
use rightkit_content_proof::numbers::canonical;
use rightkit_time::zones;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{DateWindow, Proof, Scope};
use crate::proof::{check_citable, check_claim};
use crate::store::{NewReview, ProofStore, ReviewError};
use crate::{Decimal, MemoryError, ReasonCode};

/// Character range in the text, as Unicode scalar offsets, end exclusive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextSpan {
    pub start: usize,
    pub end: usize,
}

/// One claim annotation (§5.2). `value` is as it reads in the text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProofAnnotation {
    pub claim_id: String,
    pub proof_id: String,
    pub proof_revision: u32,
    pub value: String,
    pub units: String,
    pub subject: String,
    pub period: DateWindow,
    pub span: TextSpan,
    /// The claim wording the copy relies on. When present it must equal (trim, lowercase) the text of one of
    /// the proof's `permittedClaims`, else `E_CLAIM_NOT_PERMITTED`.
    #[serde(default)]
    pub claim_text: Option<String>,
}

/// What to review. `epoch` is the brief's review epoch the caller read; `now` is a UTC instant (the clock
/// when absent) and today is its date.
#[derive(Debug, Clone, Copy)]
pub struct ClaimReviewRequest<'a> {
    pub scope: &'a Scope,
    pub brief_id: &'a str,
    pub epoch: u32,
    pub text: &'a str,
    pub annotations: &'a [ProofAnnotation],
    pub now: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewFinding {
    pub step: u8,
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claim_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub found: Option<String>,
    pub detail: String,
}

/// `disposition` is `pass` or `blocked`; only `pass` makes a brief ready.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimReviewOutput {
    pub scope: Scope,
    pub brief_id: String,
    pub epoch: u32,
    pub current_epoch: u32,
    pub text_hash: String,
    pub disposition: String,
    pub findings: Vec<ReviewFinding>,
    pub review_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EpochOutput {
    pub scope: Scope,
    pub brief_id: String,
    pub epoch: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewRecord {
    pub review_id: i64,
    pub epoch: i64,
    pub text_hash: String,
    pub disposition: String,
    pub findings: Value,
    pub reviewed_at: String,
}

/// The stored reviews of one brief, newest first.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewRecords {
    pub scope: Scope,
    pub brief_id: String,
    pub reviews: Vec<ReviewRecord>,
}

pub(crate) fn db_err(error: impl std::fmt::Display) -> ReviewError {
    ReviewError::new("db_error", error.to_string())
}

fn bad(message: impl Into<String>) -> ReviewError {
    ReviewError::new("bad_input", message)
}

/// A string at a JSON pointer, empty when absent.
pub(crate) fn text_at<'a>(value: &'a Value, pointer: &str) -> &'a str {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The UTC instant for `now` (the clock when absent) in seconds.
pub(crate) fn instant(now: Option<&str>) -> Result<i64, ReviewError> {
    zones::now_secs(now).map_err(|(code, message)| ReviewError::new(code, message))
}

fn finding(
    step: u8,
    code: &str,
    claim: Option<&str>,
    expected: Option<String>,
    found: Option<String>,
    detail: String,
) -> ReviewFinding {
    ReviewFinding {
        step,
        code: code.to_string(),
        claim_id: claim.map(str::to_string),
        expected,
        found,
        detail,
    }
}

fn reason(result: Result<(), MemoryError>) -> Result<Option<ReasonCode>, ReviewError> {
    match result {
        Ok(()) => Ok(None),
        Err(MemoryError::Refused { code, .. }) => Ok(Some(code)),
        Err(other) => Err(ReviewError::new("internal", other.to_string())),
    }
}

fn is_observation<S: ProofStore + ?Sized>(
    store: &S,
    scope: &Scope,
    id: &str,
) -> Result<bool, ReviewError> {
    let Some(document) = store.latest_memory_document(scope)? else {
        return Ok(false);
    };
    let document: Value = serde_json::from_str(&document).map_err(db_err)?;
    Ok(document
        .get("observations")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items
                .iter()
                .any(|o| o.get("id").and_then(Value::as_str) == Some(id))
        }))
}

/// Steps 1 to 13 of §5.3 for one annotation. The first failing step is the finding; `None` is a resolved
/// claim.
fn review_annotation<S: ProofStore + ?Sized>(
    store: &S,
    percent_units: &[&str],
    scope: &Scope,
    today: &str,
    text: &str,
    a: &ProofAnnotation,
) -> Result<Option<ReviewFinding>, ReviewError> {
    let cid = Some(a.claim_id.as_str());
    let pid = a.proof_id.as_str();
    let refused =
        |step: u8, code: &str, expected: Option<String>, found: Option<String>, detail: String| {
            Ok(Some(finding(step, code, cid, expected, found, detail)))
        };
    // Steps 1 to 3. An observation id never reaches the proof bank.
    if is_observation(store, scope, pid)? {
        return refused(
            3,
            ReasonCode::ObservationAsFact.as_str(),
            None,
            Some(pid.into()),
            format!("`{pid}` is an observation, not a proof"),
        );
    }
    let Some(raw) = store.proof_record(scope, pid)? else {
        return if store.exists_in_other_scope(scope, pid)? {
            refused(
                2,
                ReasonCode::ForeignScope.as_str(),
                None,
                Some(pid.into()),
                format!("`{pid}` belongs to another venture, channel or account"),
            )
        } else {
            refused(
                1,
                ReasonCode::UnknownProof.as_str(),
                None,
                Some(pid.into()),
                format!("`{pid}` is not in this scope's proof bank"),
            )
        };
    };
    let proof: Proof = serde_json::from_str(&raw).map_err(db_err)?;
    // Steps 4 to 6. An open `validUntil` (null) never expires; approval requires one.
    if let Some(code) = reason(check_citable(&proof, a.proof_revision, today))? {
        return match code {
            ReasonCode::ProofNotApproved => {
                let (code, why) = if store.is_marked_expired(scope, pid)? {
                    (
                        "E_COLLECTED_EXPIRED",
                        "was collected and expired before approval",
                    )
                } else {
                    (code.as_str(), "is collected, not approved")
                };
                refused(
                    4,
                    code,
                    None,
                    Some("collected".into()),
                    format!("`{pid}` {why}"),
                )
            }
            ReasonCode::ProofWithdrawn => refused(
                4,
                code.as_str(),
                None,
                Some("withdrawn".into()),
                format!("`{pid}` was withdrawn"),
            ),
            ReasonCode::ProofSuperseded => {
                let by = proof.superseded_by.clone().unwrap_or_default();
                let detail = format!(
                    "`{pid}` was superseded by `{by}`; its value and claim text are retired"
                );
                refused(4, code.as_str(), Some(by), Some(pid.into()), detail)
            }
            ReasonCode::ProofRevisionStale => refused(
                5,
                code.as_str(),
                Some(proof.revision.to_string()),
                Some(a.proof_revision.to_string()),
                format!(
                    "annotation names revision {} of `{pid}`, current is {}",
                    a.proof_revision, proof.revision
                ),
            ),
            ReasonCode::ProofNotYetValid => refused(
                6,
                code.as_str(),
                Some(proof.valid_from.clone()),
                Some(today.into()),
                format!("`{pid}` is valid from {}", proof.valid_from),
            ),
            _ => {
                let until = proof.valid_until.clone().unwrap_or_default();
                let detail = format!("`{pid}` was valid until {until}");
                refused(6, code.as_str(), Some(until), Some(today.into()), detail)
            }
        };
    }
    // Step 7.
    if let Some(cited) = a.claim_text.as_deref() {
        let want = cited.trim().to_lowercase();
        if !proof
            .permitted_claims
            .iter()
            .any(|c| c.text.trim().to_lowercase() == want)
        {
            return refused(
                7,
                ReasonCode::ClaimNotPermitted.as_str(),
                None,
                Some(cited.into()),
                format!("claim text `{cited}` is not one of the texts `{pid}` permits"),
            );
        }
    }
    let Some(claim) = proof
        .permitted_claims
        .iter()
        .find(|c| c.claim_id == a.claim_id)
    else {
        return refused(
            7,
            ReasonCode::ClaimNotPermitted.as_str(),
            None,
            Some(a.claim_id.clone()),
            format!("claim `{}` is not permitted for `{pid}`", a.claim_id),
        );
    };
    // Steps 8 to 11. An annotation that is not a number equals none. Periods match exactly on both dates.
    let annotated = canonical(&a.value).and_then(|value| Decimal::parse(&value));
    let code = reason(check_claim(
        &proof,
        &a.claim_id,
        annotated.as_ref(),
        &a.units,
        &a.subject,
        &a.period,
    ))?;
    match code {
        Some(code @ ReasonCode::NumberMismatch) => {
            return refused(
                8,
                code.as_str(),
                Some(claim.value.as_str().into()),
                Some(a.value.clone()),
                format!(
                    "claim permits {}, annotation states {}",
                    claim.value, a.value
                ),
            );
        }
        Some(code @ ReasonCode::UnitMismatch) => {
            return refused(
                9,
                code.as_str(),
                Some(claim.units.as_str().into()),
                Some(a.units.clone()),
                "units differ".into(),
            );
        }
        _ => {}
    }
    if code == Some(ReasonCode::SubjectMismatch)
        || (!proof.subject.is_empty() && a.subject != proof.subject)
    {
        return refused(
            10,
            ReasonCode::SubjectMismatch.as_str(),
            Some(claim.subject.clone()),
            Some(a.subject.clone()),
            "subject differs".into(),
        );
    }
    if code.is_some() || (!proof.period.from.is_empty() && a.period != proof.period) {
        return refused(
            11,
            ReasonCode::PeriodMismatch.as_str(),
            Some(format!("{}..{}", claim.period.from, claim.period.to)),
            Some(format!("{}..{}", a.period.from, a.period.to)),
            "period differs; periods match exactly, never by overlap".into(),
        );
    }
    // Step 12. The span holds one whole number of the text, and that number is the annotated one.
    let chars: Vec<char> = text.chars().collect();
    let (start, end) = (a.span.start, a.span.end);
    if start >= end || end > chars.len() {
        return refused(
            12,
            "E_TEXT_ANNOTATION_MISMATCH",
            Some(a.value.clone()),
            None,
            "the span is empty or outside the text".into(),
        );
    }
    let percent = percent_units.contains(&a.units.as_str());
    if !span_states_number(text, start, end, &a.value, percent) {
        return refused(
            12,
            "E_TEXT_ANNOTATION_MISMATCH",
            Some(a.value.clone()),
            Some(chars[start..end].iter().collect()),
            "the span does not hold the whole annotated number, or its percent unit disagrees with the text"
                .into(),
        );
    }
    // Step 13.
    if store.has_open_conflict(scope, pid)? {
        return refused(
            13,
            ReasonCode::ProofConflict.as_str(),
            None,
            Some(pid.into()),
            format!("`{pid}` is in an open conflict"),
        );
    }
    Ok(None)
}

/// The claim texts of a record as stored (trim, lowercase), empty ones left out.
fn claim_texts(record: &Value) -> impl Iterator<Item = String> + '_ {
    record
        .get("permittedClaims")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|claim| text_at(claim, "/text").trim().to_lowercase())
        .filter(|text| !text.is_empty())
}

/// Claim text that a superseded or withdrawn proof permitted and no approved proof permits any more.
fn retired_texts<S: ProofStore + ?Sized>(
    store: &S,
    scope: &Scope,
) -> Result<Vec<(String, String)>, ReviewError> {
    let mut live = BTreeSet::new();
    let mut dead = Vec::new();
    for row in store.proof_rows(scope)? {
        let record: Value = serde_json::from_str(&row.record_json).map_err(db_err)?;
        for text in claim_texts(&record) {
            match row.status.as_str() {
                "approved" => {
                    live.insert(text);
                }
                "superseded" | "withdrawn" => dead.push((row.proof_id.clone(), text)),
                _ => {}
            }
        }
    }
    // A superseded or withdrawn record carries no `permittedClaims`; see `retire_claims`.
    dead.extend(store.retired_claims(scope)?);
    dead.retain(|(_, text)| !live.contains(text));
    Ok(dead)
}

/// Keeps the claim texts of an approved record that is about to become superseded or withdrawn. Call it with
/// the approved record before the status change drops its `permittedClaims`. Idempotent.
pub fn retire_claims<S: ProofStore + ?Sized>(
    store: &S,
    scope: &Scope,
    proof_id: &str,
    approved: &Proof,
) -> Result<(), ReviewError> {
    for claim in &approved.permitted_claims {
        let text = claim.text.trim().to_lowercase();
        if !text.is_empty() {
            store.keep_retired_claim(scope, proof_id, &text)?;
        }
    }
    Ok(())
}

/// Reviews `request.text` against its annotations and records the result. `percent_units` are the host's
/// claim units that mean a percentage. A finding is data in the output, never an `Err`.
pub fn claim_review<S: ProofStore + ?Sized>(
    store: &S,
    percent_units: &[&str],
    request: &ClaimReviewRequest<'_>,
) -> Result<ClaimReviewOutput, ReviewError> {
    let ClaimReviewRequest {
        scope,
        brief_id,
        epoch,
        text,
        annotations,
        now,
    } = *request;
    if brief_id.trim().is_empty() {
        return Err(bad("brief_id must not be empty"));
    }
    if text.trim().is_empty() {
        return Err(bad("text must not be empty"));
    }
    store.require_scope(scope)?;
    let stamp = zones::format_instant(instant(now)?);
    let today = stamp.get(..10).unwrap_or(&stamp);
    let current = store.review_epoch(scope, brief_id)?;
    if epoch > current {
        return Err(bad(format!(
            "epoch {epoch} is ahead of the stored epoch {current} for `{brief_id}`; only an epoch bump moves it"
        )));
    }
    let mut findings = Vec::new();
    if epoch < current {
        findings.push(finding(
            0,
            "E_STALE_REVIEW",
            None,
            Some(current.to_string()),
            Some(epoch.to_string()),
            format!("review ran in epoch {epoch}, the brief is at epoch {current}; run it again"),
        ));
    }
    for a in annotations {
        if let Some(f) = review_annotation(store, percent_units, scope, today, text, a)? {
            findings.push(f);
        }
    }
    // Every number of the text sits whole inside an annotation span.
    let spans: Vec<(usize, usize)> = annotations
        .iter()
        .map(|a| (a.span.start, a.span.end))
        .collect();
    for t in unbound_numbers(text, &spans) {
        findings.push(finding(
            0,
            "E_UNBOUND_NUMBER",
            None,
            None,
            Some(t.text.clone()),
            format!(
                "`{}` at {}..{} has no claim annotation",
                t.text, t.start, t.end
            ),
        ));
    }
    // A retired claim text must not survive in copy.
    let lower = text.to_lowercase();
    for (proof_id, retired) in retired_texts(store, scope)? {
        if lower.contains(&retired) {
            findings.push(finding(4, "E_RETIRED_CLAIM_TEXT", None, None, Some(retired), format!("`{proof_id}` is superseded or withdrawn; its claim text is retired until a current proof permits it again")));
        }
    }
    let disposition = if findings.is_empty() {
        "pass"
    } else {
        "blocked"
    };
    let text_hash = format!(
        "sha256:{}",
        rightkit_fs::digest::sha256_bytes(text.as_bytes())
    );
    let findings_json = serde_json::to_string(&findings).map_err(db_err)?;
    let review_id = store.insert_review(
        scope,
        &NewReview {
            brief_id,
            epoch,
            text_hash: &text_hash,
            disposition,
            findings_json: &findings_json,
            reviewed_at: &stamp,
        },
    )?;
    Ok(ClaimReviewOutput {
        scope: scope.clone(),
        brief_id: brief_id.to_string(),
        epoch,
        current_epoch: current,
        text_hash,
        disposition: disposition.to_string(),
        findings,
        review_id,
    })
}

/// Moves the review epoch of a brief on: a retrieval, script change or claim change.
pub fn bump_review_epoch<S: ProofStore + ?Sized>(
    store: &S,
    scope: &Scope,
    brief_id: &str,
) -> Result<EpochOutput, ReviewError> {
    if brief_id.trim().is_empty() {
        return Err(bad("brief_id must not be empty"));
    }
    store.require_scope(scope)?;
    let next = store.review_epoch(scope, brief_id)?.saturating_add(1);
    store.set_review_epoch(scope, brief_id, next)?;
    Ok(EpochOutput {
        scope: scope.clone(),
        brief_id: brief_id.to_string(),
        epoch: next,
    })
}

/// The review history of one brief.
pub fn review_records<S: ProofStore + ?Sized>(
    store: &S,
    scope: &Scope,
    brief_id: &str,
) -> Result<ReviewRecords, ReviewError> {
    store.require_scope(scope)?;
    let mut reviews = Vec::new();
    for row in store.reviews(scope, brief_id)? {
        reviews.push(ReviewRecord {
            review_id: row.review_id,
            epoch: row.epoch,
            text_hash: row.text_hash,
            disposition: row.disposition,
            findings: serde_json::from_str(&row.findings_json).map_err(db_err)?,
            reviewed_at: row.reviewed_at,
        });
    }
    Ok(ReviewRecords {
        scope: scope.clone(),
        brief_id: brief_id.to_string(),
        reviews,
    })
}
