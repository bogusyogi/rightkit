//! One check: the text, the scope's policy and the cited proofs in; findings and a disposition out.

use std::collections::{BTreeMap, BTreeSet};

use rightkit_content_proof::numbers::styled_as;
use rightkit_db::rusqlite::{params, Connection};
use rightkit_review::{
    disposition, ApprovedProof, Attempt, ClaimAnnotation, Disposition, Finding, RuleSet,
    StopReason, Verdict, VerdictRecord, VERDICT_RECORD_SCHEMA, VERDICT_RECORD_VERSION,
};
use rightkit_social_publish::protocol::Scope;
use serde_json::{json, Value};

use crate::error::{GateError, GatePass, Refusal};
use crate::policy::{load_policy, policy_missing};
use crate::rules::{build_rules, registry, text_subject};
use crate::types::{GateCheckOutput, GateClaim, GateHost, GateNames, GatePolicy, GateRuleResult};

/// The refusal code for a text the gate held or blocked.
pub const REFUSED: &str = "text_gate_refused";

/// Most claims one check accepts.
const CLAIMS_MAX: usize = 500;
/// Largest text one check accepts, in bytes.
const TEXT_MAX_BYTES: usize = 200_000;
/// Longest subject id.
const SUBJECT_MAX: usize = 200;

/// What to check. `subject_id` is the artifact the text belongs to and keys the stored records.
#[derive(Debug, Clone, Copy)]
pub struct CheckRequest<'a> {
    pub scope: &'a Scope,
    pub subject_id: &'a str,
    pub text: &'a str,
    pub claims: &'a [GateClaim],
    /// Check against this policy revision instead of the latest.
    pub policy_revision: Option<i64>,
}

/// The publisher's gate. `Ok` only when `text` passes every rule under the scope's latest policy; a hold, a
/// block and every error are a [`Refusal`]. Nothing is stored. A text with numbers needs a claim for each.
///
/// The pass holds for exactly this text at this moment: call it on the text that goes out, inside the
/// transaction that queues it, so that policy and proofs cannot change in between.
pub fn require_pass<H: GateHost + ?Sized>(
    conn: &Connection,
    host: &H,
    names: &GateNames,
    scope: &Scope,
    subject_id: &str,
    text: &str,
    claims: &[GateClaim],
) -> Result<GatePass, Refusal> {
    let request = CheckRequest {
        scope,
        subject_id,
        text,
        claims,
        policy_revision: None,
    };
    check_text(&request)?;
    let output = evaluate(conn, host, names, &request, None)?;
    if output.disposition != disposition_name(Disposition::Pass) {
        return Err(Refusal {
            code: REFUSED,
            message: format!(
                "the text gate returned {} for the text of {subject_id} (blocking rules: {})",
                output.disposition,
                output.blocking_rules.join(", ")
            ),
            blocking_rules: output.blocking_rules,
        });
    }
    Ok(GatePass {
        policy_revision: output.policy_revision,
        text_hash: output.text_hash,
        proof_ids_used: output.proof_ids_used,
    })
}

/// Evaluates the text against the scope's policy revision and approved proofs. Stores a verdict record only
/// when `record_stamp` (the host's formatted current instant) is given. A returned disposition other than
/// `pass` is not an error here: a publisher uses [`require_pass`].
pub fn check<H: GateHost + ?Sized>(
    conn: &mut Connection,
    host: &H,
    names: &GateNames,
    request: &CheckRequest<'_>,
    record_stamp: Option<&str>,
) -> Result<GateCheckOutput, GateError> {
    check_text(request)?;
    match record_stamp {
        Some(stamp) => {
            let tx = rightkit_db::write_txn(conn).map_err(GateError::db)?;
            let output = evaluate(&tx, host, names, request, Some(stamp))?;
            tx.commit().map_err(GateError::db)?;
            Ok(output)
        }
        None => evaluate(conn, host, names, request, None),
    }
}

/// Characters that can hide a banned phrase or split a number without showing: the default-ignorable code
/// points (soft hyphen, joiners, directional marks, variation selectors, fillers, tags), interlinear
/// annotation marks and control characters other than line breaks and tabs. U+FE0F passes only directly
/// after an emoji.
fn hidden(previous: Option<char>, c: char) -> bool {
    if c == '\u{FE0F}' {
        return !previous.is_some_and(emoji);
    }
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFFB}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}'
    ) || (c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

/// A symbol that U+FE0F may follow to show it as an emoji. No letter or digit of a word is one.
fn emoji(c: char) -> bool {
    matches!(
        c,
        '\u{00A9}'
            | '\u{00AE}'
            | '\u{203C}'
            | '\u{2049}'
            | '\u{2122}'
            | '\u{2139}'
            | '\u{2194}'..='\u{21AA}'
            | '\u{231A}'..='\u{23FF}'
            | '\u{24C2}'
            | '\u{25AA}'..='\u{25FE}'
            | '\u{2600}'..='\u{27BF}'
            | '\u{2934}'..='\u{2935}'
            | '\u{2B05}'..='\u{2B55}'
            | '\u{3030}'
            | '\u{303D}'
            | '\u{3297}'
            | '\u{3299}'
            | '\u{1F000}'..='\u{1FAFF}'
    )
}

/// The first styled letter or digit (bold, fullwidth and the rest), which the word rules would not read as
/// the plain one. U+2139 shown as an emoji is not one.
fn styled(text: &str) -> Option<(usize, char)> {
    let mut chars = text.chars().enumerate().peekable();
    while let Some((offset, c)) = chars.next() {
        let information_emoji =
            c == '\u{2139}' && chars.peek().is_some_and(|&(_, next)| next == '\u{FE0F}');
        if styled_as(c).is_some() && !information_emoji {
            return Some((offset, c));
        }
    }
    None
}

fn check_text(request: &CheckRequest<'_>) -> Result<(), GateError> {
    if request.subject_id.trim().is_empty() || request.subject_id.len() > SUBJECT_MAX {
        return Err(GateError::bad(format!(
            "subject_id must be 1 to {SUBJECT_MAX} characters"
        )));
    }
    if request.text.trim().is_empty() {
        return Err(GateError::bad("text must not be empty"));
    }
    if request.text.len() > TEXT_MAX_BYTES {
        return Err(GateError::bad(format!(
            "text is over {TEXT_MAX_BYTES} bytes"
        )));
    }
    if request.claims.len() > CLAIMS_MAX {
        return Err(GateError::bad(format!(
            "a check takes at most {CLAIMS_MAX} claims"
        )));
    }
    let mut previous = None;
    let unseen = request
        .text
        .chars()
        .enumerate()
        .find(|&(_, c)| hidden(previous.replace(c), c));
    if let Some((offset, c)) = unseen {
        return Err(GateError::new(
            "text_invalid",
            format!(
                "the text holds the hidden character U+{:04X} at offset {offset}; remove it before checking",
                u32::from(c)
            ),
        ));
    }
    if let Some((offset, c)) = styled(request.text) {
        return Err(GateError::new(
            "text_invalid",
            format!(
                "the text holds the styled letter or digit U+{:04X} at offset {offset}; write it as a plain character",
                u32::from(c)
            ),
        ));
    }
    Ok(())
}

fn proof_id_of(claim: &GateClaim) -> Option<&str> {
    claim
        .proof_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
}

fn result_of(finding: &Finding) -> GateRuleResult {
    let (verdict, reason) = match &finding.verdict {
        Verdict::Verified => ("pass", "no finding".to_string()),
        Verdict::NotApplicable { reason } => ("not_applicable", reason.clone()),
        Verdict::Failed { reason } => ("fail", reason.clone()),
        Verdict::Unverified { reason } => ("unverified", reason.clone()),
        Verdict::Inconclusive { reason } => ("inconclusive", reason.clone()),
        Verdict::Held { reason } => ("hold", reason.clone()),
    };
    GateRuleResult {
        rule_id: finding.rule_id.clone(),
        required: finding.required,
        verdict: verdict.to_string(),
        blocks: disposition(std::slice::from_ref(finding)) == Disposition::Block,
        reason,
    }
}

fn disposition_name(d: Disposition) -> &'static str {
    match d {
        Disposition::Pass => "pass",
        Disposition::Hold => "hold",
        Disposition::Block => "block",
    }
}

/// `sha256:` plus the 64 hex digits over the text bytes.
fn text_hash(text: &str) -> String {
    format!(
        "sha256:{}",
        rightkit_fs::digest::sha256_bytes(text.as_bytes())
    )
}

fn evaluate<H: GateHost + ?Sized>(
    conn: &Connection,
    host: &H,
    names: &GateNames,
    request: &CheckRequest<'_>,
    stamp: Option<&str>,
) -> Result<GateCheckOutput, GateError> {
    let scope = request.scope;
    host.require_scope(conn, scope)?;
    let policy = load_policy(conn, scope, request.policy_revision)?
        .ok_or_else(|| policy_missing(names, scope, request.policy_revision))?;

    let cited_ids: BTreeSet<String> = request
        .claims
        .iter()
        .filter_map(proof_id_of)
        .map(str::to_string)
        .collect();
    let cited = host.cited_proofs(conn, scope, &cited_ids)?;

    let mut annotations = Vec::new();
    let mut citations = Vec::new();
    let mut coverage = Vec::new();
    let mut approved: BTreeMap<String, ApprovedProof> = BTreeMap::new();
    for claim in request.claims {
        annotations.push(ClaimAnnotation {
            value: claim.value.clone(),
            unit: claim.unit.clone(),
            subject: claim.subject.clone(),
            date: claim.date.clone(),
        });
        let id = proof_id_of(claim);
        let (state, proof) = match id.and_then(|id| cited.get(id)) {
            None if id.is_some() => ("unknown".to_string(), Value::Null),
            None => ("missing".to_string(), Value::Null),
            Some(stored) if stored.status == "approved" => {
                approved.insert(stored.approved.id.clone(), stored.approved.clone());
                let proof = serde_json::to_value(&stored.approved).map_err(GateError::internal)?;
                (stored.status.clone(), proof)
            }
            Some(stored) => (stored.status.clone(), Value::Null),
        };
        citations.push(json!({ "proof_id": id, "state": state, "proof": proof }));
        coverage.push(json!({
            "literal": claim.literal,
            "start": claim.start,
            "end": claim.end,
        }));
    }

    let revision = u32::try_from(policy.revision)
        .map_err(|_| GateError::internal("policy revision is out of range"))?;
    let rule_set_id = format!(
        "{}/{}/{}/{}",
        names.rule_set_prefix, scope.venture, scope.channel, scope.account
    );
    let proof_ids_used: Vec<String> = approved.keys().cloned().collect();
    let rules = build_rules(
        names,
        &policy.policy,
        approved.into_values().collect(),
        json!({ "claims": citations }),
        json!({ "claims": coverage }),
    );
    let rule_set = RuleSet::new(&rule_set_id, revision, rules).map_err(GateError::invalid)?;
    let subject = text_subject(request.subject_id, request.text, annotations);
    let findings = rule_set
        .evaluate_with(&subject, &registry(names)?)
        .map_err(GateError::invalid)?;
    let overall = disposition(&findings);

    let results: Vec<GateRuleResult> = findings.iter().map(result_of).collect();
    let blocking_rules = results
        .iter()
        .filter(|r| r.blocks)
        .map(|r| r.rule_id.clone())
        .collect();
    let hash = text_hash(request.text);
    let record_seq = match stamp {
        Some(stamp) => Some(store_record(
            conn,
            request,
            &rule_set_id,
            &policy,
            &hash,
            &findings,
            overall,
            stamp,
        )?),
        None => None,
    };
    Ok(GateCheckOutput {
        scope: scope.clone(),
        subject_id: request.subject_id.to_string(),
        disposition: disposition_name(overall).to_string(),
        policy_revision: policy.revision,
        text_hash: hash,
        rules: results,
        blocking_rules,
        proof_ids_used,
        recorded: record_seq.is_some(),
        record_seq,
    })
}

/// Stores the `VerdictRecord` for this check: rule set id and version are the scope and the policy
/// revision, the artifact id is the subject id, there is one attempt (no repair loop runs), and a block
/// carries `repair_cap_reached` because `rightkit-review` has no other stop reason for a candidate that
/// still blocks.
#[allow(clippy::too_many_arguments)]
fn store_record(
    conn: &Connection,
    request: &CheckRequest<'_>,
    rule_set_id: &str,
    policy: &GatePolicy,
    hash: &str,
    findings: &[Finding],
    overall: Disposition,
    stamp: &str,
) -> Result<i64, GateError> {
    let stop = match overall {
        Disposition::Pass => StopReason::Passed,
        Disposition::Hold => StopReason::Held,
        Disposition::Block => StopReason::RepairCapReached,
    };
    let record = VerdictRecord {
        schema: VERDICT_RECORD_SCHEMA.to_string(),
        version: VERDICT_RECORD_VERSION.to_string(),
        rule_set_id: rule_set_id.to_string(),
        rule_set_version: u32::try_from(policy.revision)
            .map_err(|_| GateError::internal("policy revision is out of range"))?,
        artifact_id: request.subject_id.to_string(),
        attempts: vec![Attempt {
            attempt: 0,
            findings: findings.to_vec(),
            disposition: overall,
        }],
        disposition: overall,
        stop,
        advisory: Vec::new(),
        binding: None,
    };
    let json = record.to_json().map_err(GateError::invalid)?;
    let scope = request.scope;
    let seq: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(record_seq), 0) + 1 FROM gate_records
             WHERE venture = ?1 AND channel = ?2 AND account = ?3",
            params![scope.venture, scope.channel, scope.account],
            |r| r.get(0),
        )
        .map_err(GateError::db)?;
    conn.execute(
        "INSERT INTO gate_records (venture, channel, account, record_seq, subject_id, text_hash,
            policy_revision, disposition, record_json, checked_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            scope.venture,
            scope.channel,
            scope.account,
            seq,
            request.subject_id,
            hash,
            policy.revision,
            disposition_name(overall),
            json,
            stamp
        ],
    )
    .map_err(GateError::db)?;
    Ok(seq)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(text: &str) -> Option<&'static str> {
        let scope = Scope {
            venture: "v".to_string(),
            channel: "c".to_string(),
            account: "a".to_string(),
        };
        let request = CheckRequest {
            scope: &scope,
            subject_id: "s",
            text,
            claims: &[],
            policy_revision: None,
        };
        check_text(&request).err().map(|e| e.code)
    }

    #[test]
    fn hidden_characters_are_refused() {
        for c in [
            '\u{00AD}',
            '\u{034F}',
            '\u{061C}',
            '\u{180E}',
            '\u{200B}',
            '\u{206A}',
            '\u{206F}',
            '\u{FE00}',
            '\u{FE0F}',
            '\u{E0001}',
            '\u{E007F}',
        ] {
            let code = u32::from(c);
            assert_eq!(
                refusal(&format!("del{c}ve")),
                Some("text_invalid"),
                "{code:X}"
            );
            assert_eq!(refusal(&format!("5{c}M")), Some("text_invalid"), "{code:X}");
        }
    }

    #[test]
    fn an_emoji_may_carry_its_presentation_selector() {
        assert_eq!(refusal("love it \u{2764}\u{FE0F}"), None);
        assert_eq!(refusal("\u{2139}\u{FE0F} more"), None);
        assert_eq!(refusal("\u{2764}\u{FE0F}\u{FE0F}"), Some("text_invalid"));
    }

    #[test]
    fn styled_letters_and_digits_are_refused() {
        for text in [
            "\u{1D41D}elve",
            "\u{FF44}elve",
            "\u{24D3}elve",
            "\u{FF15} wins",
            "\u{1D7D3} wins",
        ] {
            assert_eq!(refusal(text), Some("text_invalid"), "{text}");
        }
        assert_eq!(refusal("plain text, 5 wins"), None);
    }
}
