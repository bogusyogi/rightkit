use super::*;
use rightkit_ingest_protocol::{CloudSyncControlOp, EngineRequest};

#[test]
fn playlist_request_decodes_with_default_limit_and_media() {
    let parsed: EngineRequest =
        serde_json::from_str(r#"{"method":"submit_playlist","url":"https://www.youtube.com/@x"}"#)
            .unwrap();
    match parsed {
        EngineRequest::SubmitPlaylist { url, limit, media } => {
            assert_eq!(url, "https://www.youtube.com/@x");
            assert!(limit.is_none() && media.is_none());
        }
        other => panic!("wrong variant: {other:?}"),
    }
}

#[test]
fn cloud_transport_requests_decode_from_their_wire_form() {
    let poll: EngineRequest =
        serde_json::from_str(r#"{"method":"cloud_sync_transport_poll"}"#).unwrap();
    assert!(matches!(
        poll,
        EngineRequest::CloudSyncTransportPoll { wait_ms: 0 }
    ));
    let control: EngineRequest = serde_json::from_str(
        r#"{"method":"cloud_sync_control","dir":"d","op":{"op":"set_enabled","enabled":true}}"#,
    )
    .unwrap();
    assert!(matches!(
        control,
        EngineRequest::CloudSyncControl {
            op: CloudSyncControlOp::SetEnabled { enabled: true },
            ..
        }
    ));
    let reply: EngineRequest = serde_json::from_str(
        r#"{"method":"cloud_sync_transport_reply","call_id":4,"reply":{"generation":2,"result":{"Ok":{"reply":"done"}}}}"#,
    )
    .unwrap();
    assert!(matches!(
        reply,
        EngineRequest::CloudSyncTransportReply { call_id: 4, .. }
    ));
}

#[test]
fn clear_logs_is_a_named_inline_request_on_the_wire() {
    let clear: EngineRequest = serde_json::from_str(r#"{"method":"clear_logs"}"#).unwrap();
    assert!(matches!(clear, EngineRequest::ClearLogs));
    assert_eq!(clear.name(), "ClearLogs");
    assert!(!is_probe_request(&clear));
}

#[test]
fn profile_request_is_dispatched_off_the_request_loop() {
    let profile = EngineRequest::SubmitProfileImages {
        url: "https://www.instagram.com/some.user/".into(),
        limit: None,
    };
    assert!(is_profile_request(&profile));
    // Everything else stays on the loop (and model requests keep their own path).
    for other in [
        EngineRequest::Health,
        EngineRequest::GetSnapshot,
        EngineRequest::CancelJob { id: "j".into() },
        EngineRequest::Shutdown,
        EngineRequest::CancelPlayback {
            request_id: "r".into(),
        },
    ] {
        assert!(!is_profile_request(&other));
    }
    let prepare = EngineRequest::PreparePlayback {
        id: "t".into(),
        request_id: "r".into(),
        cache_root: "c".into(),
    };
    assert!(is_profile_request(&prepare));
    assert_eq!(long_failure_code(&prepare), "playback");
    assert!(!is_model_request(&prepare));
    assert!(!is_model_request(&profile));
}

#[test]
fn cloud_transport_poll_runs_off_the_request_loop_and_the_rest_stay_inline() {
    let poll = EngineRequest::CloudSyncTransportPoll { wait_ms: 5_000 };
    assert!(is_profile_request(&poll));
    assert_eq!(long_failure_code(&poll), "cloud_sync");
    assert_eq!(poll.name(), "CloudSyncTransportPoll");
    assert!(!is_model_request(&poll));
    let control = EngineRequest::CloudSyncControl {
        dir: "d".into(),
        op: CloudSyncControlOp::Status,
    };
    assert!(!is_profile_request(&control));
    assert_eq!(control.name(), "CloudSyncControl");
}

#[test]
fn doctor_request_is_dispatched_off_the_request_loop() {
    assert!(is_probe_request(&EngineRequest::Doctor));
    assert_eq!(EngineRequest::Doctor.name(), "Doctor");
    for other in [
        EngineRequest::Health,
        EngineRequest::GetSnapshot,
        EngineRequest::CancelJob { id: "j".into() },
    ] {
        assert!(!is_probe_request(&other));
    }
}
