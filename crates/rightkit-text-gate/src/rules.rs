//! The ordered rule set and the two extension rules: claim citation and unannotated number.

use rightkit_content_proof::claims::{number_problems, NumberClaim};
use rightkit_review::{
    rule_ids, ApprovedProof, ArtifactDescription, ArtifactKind, ClaimAnnotation, Declarations,
    Rule, RuleKind, RuleRegistry, RuleSet, Subject, TextBody, Verdict,
};
use serde_json::Value;

use crate::error::GateError;
use crate::types::{GateNames, GatePolicyBody};

/// Most findings an extension rule spells out before it counts the rest.
const LIST_REASON_MAX: usize = 20;

fn milli(value: i64) -> f64 {
    value as f64 / 1000.0
}

/// The ordered rule list. `approved` is the cited approved proofs; the two params carry the per-claim data
/// the extension rules read. Used with empty claim data to validate a policy at put time.
pub(crate) fn build_rules(
    names: &GateNames,
    body: &GatePolicyBody,
    approved: Vec<ApprovedProof>,
    citation_params: Value,
    cover_params: Value,
) -> Vec<Rule> {
    let rule = |id: &str, required: bool, kind: RuleKind| Rule {
        id: id.to_string(),
        required,
        kind,
    };
    let required = &body.required;
    vec![
        rule(
            rule_ids::TEXT_BANNED_PHRASE,
            required.banned_phrase,
            RuleKind::BannedPhrase {
                phrases: body.banned_phrases.clone(),
                min_words: body.min_words,
            },
        ),
        rule(
            rule_ids::TEXT_DASH_DENSITY,
            required.dash_density,
            RuleKind::DashDensity {
                max_per_100_words: milli(body.dash_max_per_100_words_milli),
                min_words: body.min_words,
            },
        ),
        rule(
            rule_ids::TEXT_SEMICOLON_DENSITY,
            required.semicolon_density,
            RuleKind::SemicolonDensity {
                max_per_100_words: milli(body.semicolon_max_per_100_words_milli),
                min_words: body.min_words,
            },
        ),
        rule(
            rule_ids::TEXT_SENTENCE_LENGTH_VARIANCE,
            required.sentence_length_variance,
            RuleKind::SentenceLengthVariance {
                min_variance: milli(body.variance_min_milli),
                min_sentences: body.variance_min_sentences,
                min_words: body.min_words,
            },
        ),
        rule(
            rule_ids::TEXT_TRICOLON_FREQUENCY,
            required.tricolon_frequency,
            RuleKind::TricolonFrequency {
                max_per_100_sentences: milli(body.tricolon_max_per_100_sentences_milli),
                min_sentences: body.tricolon_min_sentences,
                min_words: body.min_words,
            },
        ),
        rule(
            rule_ids::TEXT_STOCK_OPENER,
            required.stock_opener,
            RuleKind::StockOpener {
                openers: body.stock_openers.clone(),
                min_words: body.min_words,
            },
        ),
        // The claim rules are always required and need one word at least: a fabricated claim in a short
        // text must fail on its own reason, not hide behind a short-text inconclusive.
        rule(
            rule_ids::TEXT_CLAIM_PROOF,
            true,
            RuleKind::ClaimProof {
                approved_proofs: approved,
                min_words: 1,
            },
        ),
        rule(
            names.citation_rule,
            true,
            RuleKind::Extension {
                kind: names.citation_rule.to_string(),
                params: citation_params,
            },
        ),
        rule(
            names.number_rule,
            true,
            RuleKind::Extension {
                kind: names.number_rule.to_string(),
                params: cover_params,
            },
        ),
    ]
}

pub(crate) fn registry(names: &GateNames) -> Result<RuleRegistry, GateError> {
    let names = *names;
    let mut registry = RuleRegistry::new();
    registry
        .register(names.citation_rule, move |s: &Subject, p: &Value| {
            claim_citation(&names, s, p)
        })
        .map_err(GateError::invalid)?;
    registry
        .register(names.number_rule, move |s: &Subject, p: &Value| {
            unannotated_number(&names, s, p)
        })
        .map_err(GateError::invalid)?;
    Ok(registry)
}

/// A text subject with no media fields. `rightkit-review` reads only `text`.
pub(crate) fn text_subject(artifact_id: &str, body: &str, claims: Vec<ClaimAnnotation>) -> Subject {
    Subject {
        artifact: ArtifactDescription {
            artifact_id: artifact_id.to_string(),
            kind: ArtifactKind::Text,
            width: None,
            height: None,
            duration_ms: None,
            frames: None,
            max_flashes_per_second: None,
            text_regions: None,
            determinism: None,
            licence: None,
            text: Some(TextBody {
                body: body.to_string(),
                claims,
            }),
        },
        declarations: Declarations::default(),
    }
}

fn list_reason(problems: &[String]) -> String {
    if problems.len() <= LIST_REASON_MAX {
        return problems.join("; ");
    }
    format!(
        "{}; and {} more",
        problems[..LIST_REASON_MAX].join("; "),
        problems.len() - LIST_REASON_MAX
    )
}

fn verdict_of(problems: Vec<String>) -> Verdict {
    if problems.is_empty() {
        Verdict::Verified
    } else {
        Verdict::Failed {
            reason: list_reason(&problems),
        }
    }
}

fn no_text() -> Verdict {
    Verdict::Inconclusive {
        reason: "no text body was supplied".to_string(),
    }
}

fn malformed(rule: &str) -> Verdict {
    Verdict::Failed {
        reason: format!("{rule} was given claim data that does not match the text's claims"),
    }
}

/// Fails for every number `rightkit_content_proof::claims::number_problems` reports.
/// `params.claims[i]` is `{ literal, start, end }` for the text's claim `i`.
fn unannotated_number(names: &GateNames, subject: &Subject, params: &Value) -> Verdict {
    let rule = names.number_rule;
    let Some(text) = subject.artifact.text.as_ref() else {
        return no_text();
    };
    let Some(entries) = params.get("claims").and_then(Value::as_array) else {
        return malformed(rule);
    };
    if entries.len() != text.claims.len() {
        return malformed(rule);
    }
    let claims: Vec<NumberClaim<'_>> = text
        .claims
        .iter()
        .zip(entries)
        .map(|(claim, entry)| {
            let index = |key: &str| {
                entry
                    .get(key)
                    .and_then(Value::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
            };
            NumberClaim {
                literal: entry
                    .get("literal")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                value: &claim.value,
                start: index("start"),
                end: index("end"),
                percent: names.percent_units.contains(&claim.unit.as_str()),
            }
        })
        .collect();
    verdict_of(number_problems(&text.body, &claims))
}

/// Runs `det.text.claim_proof` for one claim against the one proof it cites. `None` when the claim matches;
/// otherwise what the proof states and the rule's reason.
fn proof_mismatch(
    names: &GateNames,
    subject: &Subject,
    body: &str,
    claim: &ClaimAnnotation,
    proof: &ApprovedProof,
) -> Option<String> {
    let single = text_subject(&subject.artifact.artifact_id, body, vec![claim.clone()]);
    let rule = Rule {
        id: rule_ids::TEXT_CLAIM_PROOF.to_string(),
        required: true,
        kind: RuleKind::ClaimProof {
            approved_proofs: vec![proof.clone()],
            min_words: 1,
        },
    };
    let set = match RuleSet::new(&format!("{}.claim", names.rule_set_prefix), 1, vec![rule]) {
        Ok(set) => set,
        Err(e) => return Some(format!("the proof is not usable: {e}")),
    };
    let stated = format!(
        "the proof states {} {} for `{}` from {} to {}",
        proof.value, proof.unit, proof.subject, proof.valid_from, proof.valid_until
    );
    match set.evaluate(&single) {
        Ok(findings) => match findings.first().map(|f| &f.verdict) {
            Some(Verdict::Verified) => None,
            Some(Verdict::Failed { reason }) => Some(format!("{stated}; {reason}")),
            Some(other) => Some(format!(
                "{stated}; the claim could not be checked: {other:?}"
            )),
            None => Some(format!("{stated}; the claim check returned no finding")),
        },
        Err(e) => Some(format!("{stated}; the claim could not be checked: {e}")),
    }
}

/// Fails when a claim cites no proof, cites a proof id that is not in the scope's store, cites a proof that
/// is not `approved`, or does not match the one proof it cites. `params.claims[i]` is
/// `{ proof_id, state, proof }`, where `state` is `missing`, `unknown` or the stored status and `proof` is
/// the approved proof for state `approved`.
fn claim_citation(names: &GateNames, subject: &Subject, params: &Value) -> Verdict {
    let Some(text) = subject.artifact.text.as_ref() else {
        return no_text();
    };
    let Some(entries) = params.get("claims").and_then(Value::as_array) else {
        return malformed(names.citation_rule);
    };
    if entries.len() != text.claims.len() {
        return malformed(names.citation_rule);
    }
    let mut problems = Vec::new();
    for (index, (claim, entry)) in text.claims.iter().zip(entries).enumerate() {
        let who = format!(
            "claim {index} (`{}` {} for `{}` on {})",
            claim.value, claim.unit, claim.subject, claim.date
        );
        let state = entry
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("missing");
        let Some(id) = entry.get("proof_id").and_then(Value::as_str) else {
            problems.push(format!("{who} cites no proof"));
            continue;
        };
        match state {
            "approved" => {
                let proof = entry
                    .get("proof")
                    .and_then(|p| serde_json::from_value::<ApprovedProof>(p.clone()).ok());
                match proof {
                    None => problems.push(format!(
                        "{who} cites proof `{id}` whose stored data cannot be read"
                    )),
                    Some(proof) => {
                        if let Some(why) = proof_mismatch(names, subject, &text.body, claim, &proof)
                        {
                            problems.push(format!("{who} cites proof `{id}` but {why}"));
                        }
                    }
                }
            }
            "missing" => problems.push(format!("{who} cites no proof")),
            "unknown" => problems.push(format!(
                "{who} cites proof `{id}`, which is not in this channel's proof store"
            )),
            other => problems.push(format!(
                "{who} cites proof `{id}`, which is {other}, not approved"
            )),
        }
    }
    verdict_of(problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: GateNames = GateNames {
        rule_set_prefix: "t",
        citation_rule: "t.citation",
        number_rule: "t.number",
        percent_units: &["percent"],
        put_policy_command: "put",
    };

    #[test]
    fn a_percent_sign_is_compared_with_the_claim_unit() {
        let params = serde_json::json!({ "claims": [{ "literal": "96%" }] });
        for (unit, passes) in [("percent", true), ("users", false)] {
            let claim = ClaimAnnotation {
                value: "96".to_string(),
                unit: unit.to_string(),
                subject: "s".to_string(),
                date: "2026-01-01".to_string(),
            };
            let subject = text_subject("a", "up 96%", vec![claim]);
            let verdict = unannotated_number(&NAMES, &subject, &params);
            assert_eq!(matches!(verdict, Verdict::Verified), passes, "{unit}");
        }
    }
}
