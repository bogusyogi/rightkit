//! A user's "why did you miss" question is a postmortem ask. The detector must emit the family the
//! frozen catalog names, or the whole mine run is refused with a contract error.
use rightkit_adapt::detector_contract::run_versioned_detectors;
use rightkit_adapt::insights::{EventKind, TranscriptEventV1};

#[test]
fn a_postmortem_question_mines_without_a_family_mismatch() {
    let event = TranscriptEventV1 {
        event_id: "e1".into(),
        session_id: "s1".into(),
        host: "test".into(),
        provenance: "test".into(),
        kind: EventKind::UserMessage,
        text: "why did you miss the migration?".into(),
        timestamp: None,
        byte_start: 0,
        byte_end: 33,
        call_id: None,
        occurrence: 0,
        evidence_eligible: true,
    };
    let result = run_versioned_detectors(&[event]);
    assert!(result.is_ok(), "{result:?}");
}
