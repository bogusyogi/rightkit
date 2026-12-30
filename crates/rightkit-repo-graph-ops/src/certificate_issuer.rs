//! Certificate issuance under the 02.11 contract, backed by rank 5 evidence (Blueprint work
//! order 07.2).
//!
//! [`crate::certificate`] defines what a certificate binds and when it is void; this module is
//! its only issuer ([`ISSUER`], the one entry in `certificate::TRUSTED_ISSUERS`). It issues a
//! certificate only when every condition of the contract's per-operation table holds, and it
//! never issues on a language server's say-so alone: the basis must name a rank 5 provider, and
//! every reference site known to name the symbol must be confirmed by rank 5 evidence. When any
//! condition fails it withholds the certificate and names each cause, and the answer stays
//! `lower_bound`.
//!
//! The functions are pure. The caller supplies the current [`Basis`], the scope facts and the
//! per-symbol site sets.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::certificate::{admit_exact, Basis, Certificate, CERTIFICATE_SCHEMA, TRUSTED_ISSUERS};
use crate::identity::content_digest;

/// The issuer id certificates carry.
pub const ISSUER: &str = "blueprint-rank5-issuer-v1";

/// Prefixes of a provider-version key that names rank 5 evidence.
pub const RANK5_PROVIDER_PREFIXES: &[&str] = &["scip", "lsp"];

/// A certified operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertOperation {
    Callers,
    Impact,
    Changes,
    Resolve,
    Outline,
}

impl CertOperation {
    pub fn name(self) -> &'static str {
        match self {
            Self::Callers => "callers",
            Self::Impact => "impact",
            Self::Changes => "changes",
            Self::Resolve => "resolve",
            Self::Outline => "outline",
        }
    }
}

/// A reference site, by file and one-based line.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SiteKey {
    pub path: String,
    pub line: u32,
}

/// What is known about one symbol's callers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SymbolFacts {
    pub symbol: String,
    /// Every site known to reference the symbol, from any source: the graph's raw references,
    /// unresolved ones included, and any independent oracle.
    pub reference_sites: BTreeSet<SiteKey>,
    /// The sites rank 5 evidence confirms.
    pub rank5_sites: BTreeSet<SiteKey>,
    /// Reachable through dynamic dispatch, reflection or by taking its address.
    pub dynamic_reach: bool,
}

/// The analysis scope the certificate covers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopeFacts {
    /// Files in scope that parsed with errors.
    pub parse_error_files: Vec<String>,
    /// Generated files in scope.
    pub generated_files: Vec<String>,
    /// Excluded files that the answer's scope still reaches.
    pub excluded_files: Vec<String>,
}

/// A request to issue.
#[derive(Debug, Clone)]
pub struct IssueRequest<'a> {
    pub operation: CertOperation,
    /// A symbol id, the digest of a changed set, or a path.
    pub subject: &'a str,
    /// The current snapshot: the generation, inventory, configuration, scope, versions, pending
    /// events and unresolved reference count.
    pub basis: &'a Basis,
    pub scope: &'a ScopeFacts,
    /// Callers: the symbol. Impact: every symbol at every level. Changes: every changed symbol.
    /// Resolve and outline: none.
    pub symbols: &'a [SymbolFacts],
    /// Impact: the traversal reached the asked depth with nothing truncated.
    pub depth_complete: bool,
    /// Changes: the base is a pinned Git tree (see `base_snapshot`).
    pub base_pinned: bool,
    /// Resolve and outline: the index is current and the subject's file parsed without errors.
    pub index_current: bool,
    pub subject_file_parsed: bool,
}

/// A reason a certificate was withheld.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Withheld {
    /// A bound field is empty, so there is nothing to bind to.
    BasisIncomplete(&'static str),
    NoRank5Provider,
    PendingEvents,
    UnresolvedReferences,
    ParseErrors(usize),
    GeneratedCodeInScope(usize),
    ExcludedCodeInScope(usize),
    /// Reference sites no rank 5 evidence confirms.
    Rank5Gap {
        symbol: String,
        missing: usize,
    },
    DynamicReach(String),
    NoSymbols,
    DepthIncomplete,
    BaseNotPinned,
    IndexNotCurrent,
    SubjectFileHasErrors,
    /// The issued certificate failed admission on re-check (a defect, not a condition).
    SelfCheckFailed(&'static str),
}

impl Withheld {
    /// Stable cause for the answer label.
    pub fn code(&self) -> &'static str {
        match self {
            Self::BasisIncomplete(_) => "basis_incomplete",
            Self::NoRank5Provider => "no_rank5_provider",
            Self::PendingEvents => "pending_events",
            Self::UnresolvedReferences => "unresolved_references",
            Self::ParseErrors(_) => "parse_errors",
            Self::GeneratedCodeInScope(_) => "generated_code_in_scope",
            Self::ExcludedCodeInScope(_) => "excluded_code_in_scope",
            Self::Rank5Gap { .. } => "rank5_gap",
            Self::DynamicReach(_) => "dynamic_reach",
            Self::NoSymbols => "no_symbols",
            Self::DepthIncomplete => "depth_incomplete",
            Self::BaseNotPinned => "base_not_pinned",
            Self::IndexNotCurrent => "index_not_current",
            Self::SubjectFileHasErrors => "subject_file_has_errors",
            Self::SelfCheckFailed(_) => "self_check_failed",
        }
    }
}

/// The result of an issuance attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Issued(Box<Certificate>),
    Withheld(Vec<Withheld>),
}

impl Outcome {
    pub fn certificate(&self) -> Option<&Certificate> {
        match self {
            Self::Issued(certificate) => Some(certificate),
            Self::Withheld(_) => None,
        }
    }

    /// The `completeness` part of an answer label: `exact` with the certificate, or
    /// `lower_bound` naming each cause.
    pub fn completeness(&self) -> Value {
        match self {
            Self::Issued(certificate) => json!({
                "level": "exact",
                "causes": [],
                "certificate": serde_json::to_value(certificate.as_ref()).unwrap_or(Value::Null),
            }),
            Self::Withheld(causes) => {
                let codes: Vec<&'static str> = causes.iter().map(Withheld::code).collect();
                json!({"level": "lower_bound", "causes": codes, "certificate": Value::Null})
            }
        }
    }
}

/// Digest of a changed set, the subject of a `changes` certificate.
pub fn changed_set_digest(symbols: &[String]) -> String {
    let sorted: BTreeSet<&str> = symbols.iter().map(String::as_str).collect();
    let joined = sorted.into_iter().collect::<Vec<_>>().join("\n");
    content_digest(joined.as_bytes())
}

fn check_basis(basis: &Basis, causes: &mut Vec<Withheld>) {
    for (name, empty) in [
        ("generation_id", basis.generation_id.is_empty()),
        ("inventory_digest", basis.inventory_digest.is_empty()),
        (
            "dependency_config_digest",
            basis.dependency_config_digest.is_empty(),
        ),
        (
            "analysis_scope_digest",
            basis.analysis_scope_digest.is_empty(),
        ),
    ] {
        if empty {
            causes.push(Withheld::BasisIncomplete(name));
        }
    }
    if basis.pending_events != 0 {
        causes.push(Withheld::PendingEvents);
    }
    if basis.unresolved_references != 0 {
        causes.push(Withheld::UnresolvedReferences);
    }
}

fn check_rank5_provider(basis: &Basis, causes: &mut Vec<Withheld>) {
    let named = basis.provider_versions.keys().any(|key| {
        RANK5_PROVIDER_PREFIXES
            .iter()
            .any(|prefix| key.starts_with(prefix))
    });
    if !named {
        causes.push(Withheld::NoRank5Provider);
    }
}

fn check_scope(scope: &ScopeFacts, causes: &mut Vec<Withheld>) {
    if !scope.parse_error_files.is_empty() {
        causes.push(Withheld::ParseErrors(scope.parse_error_files.len()));
    }
    if !scope.generated_files.is_empty() {
        causes.push(Withheld::GeneratedCodeInScope(scope.generated_files.len()));
    }
    if !scope.excluded_files.is_empty() {
        causes.push(Withheld::ExcludedCodeInScope(scope.excluded_files.len()));
    }
}

fn check_symbol(facts: &SymbolFacts, causes: &mut Vec<Withheld>) {
    let missing = facts.reference_sites.difference(&facts.rank5_sites).count();
    if missing > 0 {
        causes.push(Withheld::Rank5Gap {
            symbol: facts.symbol.clone(),
            missing,
        });
    }
    if facts.dynamic_reach {
        causes.push(Withheld::DynamicReach(facts.symbol.clone()));
    }
}

/// Issue a certificate when every condition for the operation holds, else withhold it with every
/// cause named. Never issues without a rank 5 provider in the basis.
pub fn issue(request: &IssueRequest<'_>) -> Outcome {
    let mut causes = Vec::new();
    check_basis(request.basis, &mut causes);
    match request.operation {
        CertOperation::Callers | CertOperation::Impact | CertOperation::Changes => {
            check_rank5_provider(request.basis, &mut causes);
            check_scope(request.scope, &mut causes);
            let wrong_count = match request.operation {
                CertOperation::Callers => request.symbols.len() != 1,
                CertOperation::Impact => request.symbols.is_empty(),
                _ => false,
            };
            if wrong_count {
                causes.push(Withheld::NoSymbols);
            }
            for facts in request.symbols {
                check_symbol(facts, &mut causes);
            }
            if request.operation == CertOperation::Impact && !request.depth_complete {
                causes.push(Withheld::DepthIncomplete);
            }
            if request.operation == CertOperation::Changes && !request.base_pinned {
                causes.push(Withheld::BaseNotPinned);
            }
        }
        CertOperation::Resolve | CertOperation::Outline => {
            if !request.index_current {
                causes.push(Withheld::IndexNotCurrent);
            }
            if !request.subject_file_parsed {
                causes.push(Withheld::SubjectFileHasErrors);
            }
        }
    }
    if !causes.is_empty() {
        return Outcome::Withheld(causes);
    }
    let operation = request.operation.name();
    let certificate = Certificate {
        schema: CERTIFICATE_SCHEMA.to_owned(),
        issuer: ISSUER.to_owned(),
        operation: operation.to_owned(),
        subject: request.subject.to_owned(),
        basis: request.basis.clone(),
        seal: Certificate::compute_seal(ISSUER, operation, request.subject, request.basis),
    };
    // The same admission a consumer runs: a certificate this issuer cannot get admitted is a
    // defect, so it is withheld instead of handed out.
    if let Err(refusal) = admit_exact(
        Some(&certificate),
        operation,
        request.subject,
        request.basis,
        TRUSTED_ISSUERS,
    ) {
        return Outcome::Withheld(vec![Withheld::SelfCheckFailed(refusal.code())]);
    }
    Outcome::Issued(Box::new(certificate))
}

/// The request-level rule with a real basis: refuse unless the answer carries a certificate
/// admission accepts against `current`. [`crate::certificate::require_exact`] compares against an
/// empty basis and so stays closed until a caller supplies the snapshot; this is the entry a
/// caller with the snapshot uses.
pub fn require_exact_on(
    input: &Value,
    answer: &Value,
    current: &Basis,
) -> Result<(), crate::api::BlueprintError> {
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
    match crate::certificate::admit_answer(answer, operation, subject, current) {
        Ok(()) => Ok(()),
        Err(refusal) => {
            let mut error = crate::api::BlueprintError::new(
                "blueprint_exact_refused",
                format!("exact was required and was refused: {}", refusal.code()),
            );
            error.details = Some(Box::new(crate::certificate::refusal_value(&refusal)));
            Err(error)
        }
    }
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
            provider_versions: [("scip-python".to_owned(), "1".to_owned())].into(),
            pending_events: 0,
            unresolved_references: 0,
        }
    }

    fn site(line: u32) -> SiteKey {
        SiteKey {
            path: "a.py".into(),
            line,
        }
    }

    fn covered() -> SymbolFacts {
        SymbolFacts {
            symbol: "sym:f".into(),
            reference_sites: [site(1), site(2)].into(),
            rank5_sites: [site(1), site(2)].into(),
            dynamic_reach: false,
        }
    }

    fn outcome(
        basis: &Basis,
        scope: &ScopeFacts,
        symbols: &[SymbolFacts],
        operation: CertOperation,
    ) -> Outcome {
        issue(&IssueRequest {
            operation,
            subject: "sym:f",
            basis,
            scope,
            symbols,
            depth_complete: true,
            base_pinned: true,
            index_current: true,
            subject_file_parsed: true,
        })
    }

    fn causes(outcome: Outcome) -> Vec<&'static str> {
        match outcome {
            Outcome::Withheld(list) => list.iter().map(Withheld::code).collect(),
            Outcome::Issued(_) => Vec::new(),
        }
    }

    #[test]
    fn every_condition_holding_issues_an_admissible_certificate() {
        let result = outcome(
            &basis(),
            &ScopeFacts::default(),
            &[covered()],
            CertOperation::Callers,
        );
        let certificate = result.certificate().expect("issued").clone();
        assert_eq!(
            admit_exact(
                Some(&certificate),
                "callers",
                "sym:f",
                &basis(),
                TRUSTED_ISSUERS
            ),
            Ok(())
        );
        assert_eq!(result.completeness()["level"], "exact");
    }

    #[test]
    fn each_condition_withholds_alone() {
        let scope = ScopeFacts::default();
        let mut pending = basis();
        pending.pending_events = 1;
        assert_eq!(
            causes(outcome(
                &pending,
                &scope,
                &[covered()],
                CertOperation::Callers
            )),
            ["pending_events"]
        );
        let mut unresolved = basis();
        unresolved.unresolved_references = 2;
        assert_eq!(
            causes(outcome(
                &unresolved,
                &scope,
                &[covered()],
                CertOperation::Callers
            )),
            ["unresolved_references"]
        );
        let mut no_provider = basis();
        no_provider.provider_versions.clear();
        no_provider
            .provider_versions
            .insert("tree-sitter".into(), "1".into());
        assert_eq!(
            causes(outcome(
                &no_provider,
                &scope,
                &[covered()],
                CertOperation::Callers
            )),
            ["no_rank5_provider"]
        );
        let parse = ScopeFacts {
            parse_error_files: vec!["x.py".into()],
            ..ScopeFacts::default()
        };
        assert_eq!(
            causes(outcome(
                &basis(),
                &parse,
                &[covered()],
                CertOperation::Callers
            )),
            ["parse_errors"]
        );
        let generated = ScopeFacts {
            generated_files: vec!["g.py".into()],
            ..ScopeFacts::default()
        };
        assert_eq!(
            causes(outcome(
                &basis(),
                &generated,
                &[covered()],
                CertOperation::Callers
            )),
            ["generated_code_in_scope"]
        );
        let mut dynamic = covered();
        dynamic.dynamic_reach = true;
        assert_eq!(
            causes(outcome(
                &basis(),
                &scope,
                &[dynamic],
                CertOperation::Callers
            )),
            ["dynamic_reach"]
        );
    }

    #[test]
    fn a_caller_the_oracle_finds_and_rank_5_missed_withholds() {
        let mut facts = covered();
        facts.reference_sites.insert(site(9));
        let result = outcome(
            &basis(),
            &ScopeFacts::default(),
            &[facts],
            CertOperation::Callers,
        );
        assert_eq!(causes(result.clone()), ["rank5_gap"]);
        assert_eq!(result.completeness()["level"], "lower_bound");
    }

    #[test]
    fn changes_need_a_pinned_base_and_impact_needs_its_depth() {
        let scope = ScopeFacts::default();
        let unpinned = issue(&IssueRequest {
            operation: CertOperation::Changes,
            subject: "set",
            basis: &basis(),
            scope: &scope,
            symbols: &[covered()],
            depth_complete: true,
            base_pinned: false,
            index_current: true,
            subject_file_parsed: true,
        });
        assert_eq!(causes(unpinned), ["base_not_pinned"]);
        let shallow = issue(&IssueRequest {
            operation: CertOperation::Impact,
            subject: "sym:f",
            basis: &basis(),
            scope: &scope,
            symbols: &[covered()],
            depth_complete: false,
            base_pinned: true,
            index_current: true,
            subject_file_parsed: true,
        });
        assert_eq!(causes(shallow), ["depth_incomplete"]);
    }

    #[test]
    fn a_later_generation_voids_an_issued_certificate() {
        let result = outcome(
            &basis(),
            &ScopeFacts::default(),
            &[covered()],
            CertOperation::Callers,
        );
        let certificate = result.certificate().expect("issued").clone();
        let mut later = basis();
        later.generation_id = "gen-2".into();
        assert!(admit_exact(
            Some(&certificate),
            "callers",
            "sym:f",
            &later,
            TRUSTED_ISSUERS
        )
        .is_err());
    }
}
