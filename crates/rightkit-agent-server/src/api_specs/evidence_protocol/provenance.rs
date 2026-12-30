use super::*;

pub(in super::super) struct ProtocolProvenanceEvidence {
    pub(in super::super) seq: i64,
    pub(in super::super) created_at: String,
    pub(in super::super) path: String,
    pub(in super::super) kind: String,
    pub(in super::super) producer: String,
    pub(in super::super) shippable: bool,
    pub(in super::super) verdict_passed: Option<bool>,
    pub(in super::super) verdict_summary: String,
    pub(in super::super) payload: serde_json::Value,
}

pub(in super::super) fn session_protocol_provenance_spec_evidence(
    session: &crate::api::LiveSession,
    session_bound_to_spec: bool,
) -> Vec<SpecEvidence> {
    if !session_bound_to_spec {
        return Vec::new();
    }

    let mut evidence = Vec::new();
    for event in session.conduit.events_after(0) {
        let row = protocol_provenance_evidence_row(session, event);

        if let Some(row) = row {
            evidence.push(SpecEvidence {
                id: format!("protocol:{}:{}", row.kind, row.seq),
                session_id: session.id.clone(),
                task_id: None,
                evidence_id: None,
                path: row.path,
                kind: row.kind,
                content_hash: rightkit_fs::digest::sha256_bytes(row.payload.to_string().as_bytes()),
                shippable: row.shippable,
                producer: row.producer,
                provenance: "bound-session-protocol-event".to_string(),
                verdict_passed: row.verdict_passed,
                verdict_summary: Some(row.verdict_summary),
                created_at: row.created_at,
            });
        }
    }
    evidence
}
