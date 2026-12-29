//! The completeness certificate contract and fail-closed admission (Blueprint work order 02.11).
//!
//! `exact` is allowed only with a certificate, a record bound to the snapshot it was issued on.
//! This module defines the bound fields, what voids a certificate, and the admission rule for a
//! consumer that needs `exact`. It issues nothing: certificates are issued under this contract by
//! work order 07.2, in `certificate_issuer`, the one trusted issuer ([`TRUSTED_ISSUERS`]), and
//! only on rank 5 evidence. Any other issuer is refused. Nothing is admitted as complete on trust.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::identity::content_digest;

/// Schema of the certificate record.
pub const CERTIFICATE_SCHEMA: &str = "BlueprintCompletenessCertificateV1";

/// Issuers whose certificates admission accepts: only the rank 5 issuer of work order 07.2, which
/// issues a certificate only on rank 5 evidence. Any other issuer is refused.
pub const TRUSTED_ISSUERS: &[&str] = &[crate::certificate_issuer::ISSUER];

/// The snapshot facts a certificate binds. The same struct describes the current snapshot, so
/// validity is a field-by-field comparison.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Basis {
    /// Source generation: a newer generation voids the certificate.
    pub generation_id: String,
    /// Digest over every path in scope and its content hash.
    pub inventory_digest: String,
    /// Digest over `Cargo.lock`, `package.json` and its lockfile, `tsconfig.json`, `Package.swift`.
    pub dependency_config_digest: String,
    /// Digest over the roots, the exclude list and how generated code is treated.
    pub analysis_scope_digest: String,
    /// Provider and extractor versions by id; any upgrade voids the certificate.
    pub provider_versions: BTreeMap<String, String>,
    /// Pending events; must be 0.
    pub pending_events: u64,
    /// Unresolved references that could name the symbol; must be 0.
    pub unresolved_references: u64,
}

/// A completeness certificate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Certificate {
    pub schema: String,
    pub issuer: String,
    /// The operation certified: `callers`, `impact`, `changes`, `resolve` or `outline`.
    pub operation: String,
    /// The subject the answer is about (a symbol id, a changed-set digest, a path).
    pub subject: String,
    pub basis: Basis,
    /// Digest over every field above; a changed field breaks the seal.
    pub seal: String,
}

/// The bound fields that no longer hold, named as the contract's table names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Voided {
    SourceGeneration,
    InventoryDigest,
    DependencyConfiguration,
    AnalysisScope,
    ProviderVersions,
    PendingEvents,
    UnresolvedReferences,
}

impl Voided {
    pub fn name(self) -> &'static str {
        match self {
            Self::SourceGeneration => "source_generation",
            Self::InventoryDigest => "inventory_digest",
            Self::DependencyConfiguration => "dependency_configuration",
            Self::AnalysisScope => "analysis_scope",
            Self::ProviderVersions => "provider_versions",
            Self::PendingEvents => "pending_events",
            Self::UnresolvedReferences => "unresolved_references",
        }
    }
}

/// Why admission refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The answer carries no certificate. The state of every answer until 07.2.
    NoCertificate,
    /// The certificate's issuer is not trusted.
    UntrustedIssuer(String),
    /// The seal does not match the bound fields: the record was altered.
    BrokenSeal,
    /// The certificate certifies another operation or subject.
    WrongScope,
    /// One or more bound fields no longer hold.
    Voided(Vec<Voided>),
}

impl Refusal {
    /// Stable code for the refusal, for the caller's error and for the label's cause list.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoCertificate => "no_certificate",
            Self::UntrustedIssuer(_) => "untrusted_issuer",
            Self::BrokenSeal => "certificate_seal_broken",
            Self::WrongScope => "certificate_wrong_scope",
            Self::Voided(_) => "certificate_voided",
        }
    }
}

impl Basis {
    fn canonical(&self) -> String {
        // BTreeMap and struct field order are fixed, so the serialization is canonical.
        serde_json::to_string(self).unwrap_or_default()
    }

    /// The fields of `self` (the certificate's) that differ from `current`, or that violate the
    /// zero-count rules.
    pub fn voided_by(&self, current: &Basis) -> Vec<Voided> {
        let mut voided = Vec::new();
        if self.generation_id != current.generation_id {
            voided.push(Voided::SourceGeneration);
        }
        if self.inventory_digest != current.inventory_digest {
            voided.push(Voided::InventoryDigest);
        }
        if self.dependency_config_digest != current.dependency_config_digest {
            voided.push(Voided::DependencyConfiguration);
        }
        if self.analysis_scope_digest != current.analysis_scope_digest {
            voided.push(Voided::AnalysisScope);
        }
        if self.provider_versions != current.provider_versions {
            voided.push(Voided::ProviderVersions);
        }
        if self.pending_events != 0 || current.pending_events != 0 {
            voided.push(Voided::PendingEvents);
        }
        if self.unresolved_references != 0 || current.unresolved_references != 0 {
            voided.push(Voided::UnresolvedReferences);
        }
        voided
    }
}

impl Certificate {
    /// The seal a certificate with these fields must carry.
    pub fn compute_seal(issuer: &str, operation: &str, subject: &str, basis: &Basis) -> String {
        content_digest(
            format!(
                "{CERTIFICATE_SCHEMA}\n{issuer}\n{operation}\n{subject}\n{}",
                basis.canonical()
            )
            .as_bytes(),
        )
    }

    /// Parse a certificate from an answer label's `completeness.certificate`.
    pub fn from_value(value: &Value) -> Option<Self> {
        serde_json::from_value(value.clone()).ok()
    }
}

/// Fail-closed admission for a consumer that needs `exact`. Admits only a certificate from a
/// trusted issuer whose seal holds, that certifies this operation and subject, and whose every
/// bound field still holds on `current`. Pass [`TRUSTED_ISSUERS`] as `trusted`.
pub fn admit_exact(
    certificate: Option<&Certificate>,
    operation: &str,
    subject: &str,
    current: &Basis,
    trusted: &[&str],
) -> Result<(), Refusal> {
    let Some(certificate) = certificate else {
        return Err(Refusal::NoCertificate);
    };
    if !trusted.contains(&certificate.issuer.as_str()) {
        return Err(Refusal::UntrustedIssuer(certificate.issuer.clone()));
    }
    let seal = Certificate::compute_seal(
        &certificate.issuer,
        &certificate.operation,
        &certificate.subject,
        &certificate.basis,
    );
    if certificate.schema != CERTIFICATE_SCHEMA || seal != certificate.seal {
        return Err(Refusal::BrokenSeal);
    }
    if certificate.operation != operation || certificate.subject != subject {
        return Err(Refusal::WrongScope);
    }
    let voided = certificate.basis.voided_by(current);
    if voided.is_empty() {
        Ok(())
    } else {
        Err(Refusal::Voided(voided))
    }
}

/// Admission over an answer: reads `answerLabel.completeness` and refuses unless it says `exact`
/// with a certificate that [`admit_exact`] accepts. Any lesser level (`lower_bound`, `ranked`,
/// `not_applicable`) is refused, and an empty result is never proof of absence.
pub fn admit_answer(
    answer: &Value,
    operation: &str,
    subject: &str,
    current: &Basis,
) -> Result<(), Refusal> {
    let completeness = answer.pointer("/answerLabel/completeness");
    let level = completeness
        .and_then(|value| value.get("level"))
        .and_then(Value::as_str);
    if level != Some("exact") {
        return Err(Refusal::NoCertificate);
    }
    let certificate = completeness
        .and_then(|value| value.get("certificate"))
        .and_then(Certificate::from_value);
    admit_exact(
        certificate.as_ref(),
        operation,
        subject,
        current,
        TRUSTED_ISSUERS,
    )
}

/// The request-level rule: a request whose input sets `requireExact: true` is refused unless its
/// answer carries an admissible certificate. No issuer is trusted until work order 07.2, so every
/// such request is refused now. The current basis comes from 07.2's issuer; until then the empty
/// basis voids any certificate, which keeps the rule closed.
pub fn require_exact(input: &Value, answer: &Value) -> Result<(), crate::api::BlueprintError> {
    if input.get("requireExact").and_then(Value::as_bool) != Some(true) {
        return Ok(());
    }
    let subject = input
        .get("subject")
        .or_else(|| input.get("symbol"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let operation = answer
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match admit_answer(answer, operation, subject, &Basis::default()) {
        Ok(()) => Ok(()),
        Err(refusal) => {
            let mut error = crate::api::BlueprintError::new(
                "blueprint_exact_refused",
                format!("exact was required and was refused: {}", refusal.code()),
            );
            error.details = Some(Box::new(refusal_value(&refusal)));
            Err(error)
        }
    }
}

/// JSON form of a refusal, for a consumer's error details.
pub fn refusal_value(refusal: &Refusal) -> Value {
    let voided: Vec<&'static str> = match refusal {
        Refusal::Voided(fields) => fields.iter().map(|field| field.name()).collect(),
        _ => Vec::new(),
    };
    json!({"admitted": false, "code": refusal.code(), "voided": voided})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn basis() -> Basis {
        Basis {
            generation_id: "gen-1".into(),
            inventory_digest: "inv".into(),
            dependency_config_digest: "cfg".into(),
            analysis_scope_digest: "scope".into(),
            provider_versions: [("tree-sitter".to_owned(), "1".to_owned())].into(),
            pending_events: 0,
            unresolved_references: 0,
        }
    }

    fn sealed(issuer: &str, basis: Basis) -> Certificate {
        Certificate {
            schema: CERTIFICATE_SCHEMA.into(),
            issuer: issuer.into(),
            operation: "callers".into(),
            subject: "sym:a".into(),
            seal: Certificate::compute_seal(issuer, "callers", "sym:a", &basis),
            basis,
        }
    }

    #[test]
    fn every_request_is_refused_while_no_issuer_is_trusted() {
        let certificate = sealed("future-issuer", basis());
        assert_eq!(
            admit_exact(None, "callers", "sym:a", &basis(), TRUSTED_ISSUERS),
            Err(Refusal::NoCertificate)
        );
        assert_eq!(
            admit_exact(
                Some(&certificate),
                "callers",
                "sym:a",
                &basis(),
                TRUSTED_ISSUERS
            ),
            Err(Refusal::UntrustedIssuer("future-issuer".into()))
        );
    }

    #[test]
    fn a_trusted_certificate_is_voided_by_any_bound_field() {
        let trusted = ["issuer-07-2"];
        let certificate = sealed("issuer-07-2", basis());
        assert_eq!(
            admit_exact(Some(&certificate), "callers", "sym:a", &basis(), &trusted),
            Ok(())
        );
        for index in 0..7 {
            let mut current = basis();
            let expected = match index {
                0 => {
                    current.generation_id = "gen-2".into();
                    Voided::SourceGeneration
                }
                1 => {
                    current.inventory_digest = "x".into();
                    Voided::InventoryDigest
                }
                2 => {
                    current.dependency_config_digest = "x".into();
                    Voided::DependencyConfiguration
                }
                3 => {
                    current.analysis_scope_digest = "x".into();
                    Voided::AnalysisScope
                }
                4 => {
                    current
                        .provider_versions
                        .insert("tree-sitter".into(), "2".into());
                    Voided::ProviderVersions
                }
                5 => {
                    current.pending_events = 1;
                    Voided::PendingEvents
                }
                _ => {
                    current.unresolved_references = 1;
                    Voided::UnresolvedReferences
                }
            };
            let outcome = admit_exact(Some(&certificate), "callers", "sym:a", &current, &trusted);
            assert_eq!(outcome, Err(Refusal::Voided(vec![expected])));
        }
    }

    #[test]
    fn an_altered_certificate_breaks_its_seal() {
        let trusted = ["issuer-07-2"];
        let mut certificate = sealed("issuer-07-2", basis());
        certificate.basis.inventory_digest = "forged".into();
        assert_eq!(
            admit_exact(Some(&certificate), "callers", "sym:a", &basis(), &trusted),
            Err(Refusal::BrokenSeal)
        );
    }

    #[test]
    fn a_lower_bound_answer_is_refused() {
        let answer =
            json!({"answerLabel": {"completeness": {"level": "lower_bound", "certificate": null}}});
        assert_eq!(
            admit_answer(&answer, "callers", "sym:a", &basis()),
            Err(Refusal::NoCertificate)
        );
    }
}
