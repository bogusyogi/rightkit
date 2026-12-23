//! The simulated negative reviewer of a fixture: a scoped clean or unresolved verdict over the
//! supplied frozen packet only.

use rightkit_code_audit_engine::native_providers::reasoning::ReasoningInvocation;
use rightkit_evidence_contracts::canonical_digest;
use serde_json::{json, Value};
use std::path::Path;

/// Simulated host observations only: no actual model/process assurance. Source
/// anchors come from fixture bytes within this exact frozen packet's excerpts.
pub fn negative_review(request: &ReasoningInvocation, author_result: &Value, root: &Path) -> Value {
    let anchor = request.packet["excerpts"].as_array().into_iter().flatten().find_map(|excerpt| {
        let path = excerpt["path"].as_str()?;
        let bytes = rightkit_code_audit_engine::snapshot::FrozenSnapshot::source_for_root(root,path,32*1024*1024)
            .map(|(bytes,_)| bytes).or_else(|_| std::fs::read(root.join(path)).map_err(|error| rightkit_code_audit_engine::AuditError::Invalid(error.to_string()))).ok()?;
        let source = String::from_utf8(bytes).ok()?;
        let content = excerpt["content"].as_str()?;
        let start = excerpt["startLine"].as_u64().unwrap_or(1).max(1);
        let end = excerpt["endLine"].as_u64().unwrap_or(u64::MAX);
        source.lines().enumerate().find_map(|(index,text)| {
            let line = index as u64 + 1;
            (line >= start && line <= end && !text.trim().is_empty() && content.lines().any(|candidate| candidate == text))
                .then(|| json!({"path":path,"line":line,"text":text,"sourceSide":excerpt["sourceSide"].as_str().unwrap_or("selected")}))
        })
    });
    let anchored = anchor.is_some();
    json!({
        "scope":"supplied-frozen-packet","contextComplete":anchored,
        "authorResult":author_result,"authorResultDigest":canonical_digest(author_result).unwrap(),
        "author":{"contextId":format!("simulated-fixture-author:{}",request.request_id),"processId":20000,"processCreated":true,"responseDigest":canonical_digest(author_result).unwrap(),"fixtureSimulation":true},
        "reviewer":{"contextId":format!("simulated-fixture-negative-reviewer:{}",request.request_id),"processId":20001,"processCreated":true,"responseDigest":canonical_digest(&json!({"requestId":request.request_id,"anchor":anchor,"scope":"supplied-frozen-packet"})).unwrap(),"fixtureSimulation":true},
        "verdict":if anchored {"scoped_clean"} else {"unresolved"},
        "reason":if anchored {"explicit simulated independent fixture challenge of supplied packet source, contracts & coverage exclusions only"} else {"fixture packet has no usable frozen source anchor; negative claim unresolved"},
        "concreteCase":"simulated fixture contract trace over exact supplied source; no execution or whole repository assurance",
        "evidence":anchor.into_iter().collect::<Vec<_>>(),"anchorsVerified":anchored
    })
}
