//! Engine frames that carry optional detail keep it through the wire validator.

use rightkit_dictation_core::engine::{
    validate_engine_frame, EngineFrame, EngineHealthStatus, EnginePayload, EngineSchemaName,
};

#[test]
fn health_frame_can_carry_l3_cleanup_diagnostics() {
    let frame = EngineFrame::base(
        EngineSchemaName::EngineHealth,
        "r1",
        None,
        "t1",
        Some(EnginePayload::Health {
            status: EngineHealthStatus::Ok,
            diagnostics: Some(serde_json::json!({ "l3_cleanup": { "attempts": 1 } })),
        }),
        None,
    );
    let value = serde_json::to_value(&frame).unwrap();
    let parsed = validate_engine_frame(&value).expect("health frame must validate");
    match parsed.payload {
        Some(EnginePayload::Health {
            diagnostics: Some(diagnostics),
            ..
        }) => assert_eq!(diagnostics["l3_cleanup"]["attempts"], 1),
        other => panic!("expected health diagnostics, got {other:?}"),
    }
}

#[test]
fn transcript_partial_frame_round_trips() {
    let frame = EngineFrame::base(
        EngineSchemaName::TranscriptPartial,
        "r1",
        Some("s1".to_string()),
        "t1",
        Some(EnginePayload::TranscriptPartial {
            text: "hello".to_string(),
            revision: 2,
            audio_secs: Some(4.48),
            diagnostics: None,
        }),
        None,
    );
    let value = serde_json::to_value(&frame).unwrap();
    let parsed = validate_engine_frame(&value).expect("transcript partial must validate");
    match parsed.payload.expect("payload") {
        EnginePayload::TranscriptPartial { text, revision, .. } => {
            assert_eq!(text, "hello");
            assert_eq!(revision, 2);
        }
        other => panic!("expected TranscriptPartial, got {other:?}"),
    }
}
