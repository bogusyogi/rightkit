//! Event identity contract: ids come from the stored row sequence, whatever the producer wrote.

use rightkit_agent_engine_protocol::{
    tool_call_origin_id, tool_result_id, AssistantMessagePhase, ProtocolEvent, TranscriptMessage,
};

fn assistant_message_with_id(id: &str) -> TranscriptMessage {
    TranscriptMessage::Assistant {
        id: id.into(),
        created_at: "t".into(),
        content: "hi".into(),
        reasoning_content: None,
        tool_calls: vec![],
        pinned: false,
        origin: None,
    }
}

fn tool_message_with_id(call_id: &str, id: &str) -> TranscriptMessage {
    TranscriptMessage::Tool {
        id: id.into(),
        created_at: "t".into(),
        tool_call_id: call_id.into(),
        summary: "ok".into(),
        output: None,
        trust: None,
        is_error: false,
        pinned: false,
        process_id: None,
    }
}

/// Tool result ids encode both call_id and row_seq so a tool
/// result can deterministically find its origin on replay.
#[test]
fn f1_tool_result_origin_id_round_trip() {
    let mut event = ProtocolEvent::ToolResultAdded {
        session_id: "s".into(),
        seq: 0,
        created_at: "t".into(),
        result: tool_message_with_id("tc1", "legacy-tr"),
    };
    event.canonicalize_identity(11);
    match event {
        ProtocolEvent::ToolResultAdded { result, seq, .. } => {
            assert_eq!(seq, 11);
            assert_eq!(result.id(), tool_result_id("tc1", 11));
        }
        _ => panic!("expected ToolResultAdded"),
    }
    // tool_call_origin_id uses the same shape the awaited engine
    // dispatch consult expects.
    assert_eq!(tool_call_origin_id("tc1", 11), "tool_call_origin:tc1:11");
}

/// Producer-selected constant ids ("final", "forced-stop", ...) in a payload survive a
/// canonicalize_identity at the storage boundary. The storage layer
/// does this via decode_event_row; this test asserts the protocol
/// helper set_seq + canonicalize_identity rewrite the id to the
/// row-derived form regardless of what the producer wrote.
#[test]
fn f1_producer_payload_ids_do_not_survive_canonicalize() {
    let legacy_ids = ["final", "forced-stop", "graceful-summary"];
    for legacy in legacy_ids {
        let mut event = ProtocolEvent::AssistantMessageCompleted {
            session_id: "s".into(),
            seq: 42,
            created_at: "t".into(),
            message: assistant_message_with_id(legacy),
            phase: AssistantMessagePhase::Final,
        };
        event.canonicalize_identity(42);
        match event {
            ProtocolEvent::AssistantMessageCompleted { message, .. } => {
                assert_eq!(
                    message.id(),
                    "assistant:42",
                    "legacy id {legacy} must be rewritten"
                );
            }
            _ => panic!("variant"),
        }
    }
}

/// Sequence-race safety. canonicalize_identity is idempotent —
/// calling it twice with the same seq leaves the event unchanged. A
/// racing producer that double-canonicalizes does not produce a
/// different id.
#[test]
fn f1_canonicalize_is_idempotent() {
    let mut event = ProtocolEvent::AssistantMessageCompleted {
        session_id: "s".into(),
        seq: 0,
        created_at: "t".into(),
        message: assistant_message_with_id("legacy"),
        phase: AssistantMessagePhase::Final,
    };
    event.canonicalize_identity(15);
    let first = match &event {
        ProtocolEvent::AssistantMessageCompleted { message, seq, .. } => {
            (*seq, message.id().to_string())
        }
        _ => panic!("variant"),
    };
    event.canonicalize_identity(15);
    let second = match &event {
        ProtocolEvent::AssistantMessageCompleted { message, seq, .. } => {
            (*seq, message.id().to_string())
        }
        _ => panic!("variant"),
    };
    assert_eq!(first, second);
}

/// The visible/model split at the protocol level: a `Fold`
/// message preserves the same id semantics in both surfaces —
/// `set_id` works on a Fold just as on an Assistant.
#[test]
fn f1_fold_message_id_rewrites_consistently() {
    let mut message = TranscriptMessage::Fold {
        id: "legacy-fold".into(),
        created_at: "t".into(),
        subtask_id: "task-1".into(),
        summary: "folded".into(),
        dropped_count: 3,
        archive_ref: "a".repeat(64),
        pinned: false,
    };
    message.set_id("message-9".into());
    assert_eq!(message.id(), "message-9");
    let mut event = ProtocolEvent::SessionContextFolded {
        session_id: "s".into(),
        seq: 9,
        created_at: "t".into(),
        subtask_id: "task-1".into(),
        start_marker: "[start]".into(),
        end_marker: "[end]".into(),
        fold: message,
    };
    event.canonicalize_identity(9);
    match event {
        ProtocolEvent::SessionContextFolded { fold, seq, .. } => {
            assert_eq!(seq, 9);
            assert_eq!(fold.id(), "message-9");
        }
        _ => panic!("variant"),
    }
}
