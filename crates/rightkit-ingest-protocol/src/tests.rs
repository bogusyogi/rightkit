//! Crate-level tests: the wire types' compatibility and the error and frame
//! conversions. The module also holds the made-up host names and the isolated
//! folders that the other test modules of this crate share.

use std::sync::Once;

use crate::host::{install, CloudNames, IngestHostConfig, IngestText, LicenceNames};

/// Made-up names for a test process: nothing here is a real app's name or host.
pub(crate) fn test_host() -> IngestHostConfig {
    IngestHostConfig {
        product: "Ingest Test",
        data_folder: "ingest-test",
        engine_name: "ingest-test-engine",
        engine_version: "0.0.0-test",
        app_version: "0.0.0-test",
        app_binary: "ingest-test",
        browser_marker: "ingest-test-profile",
        user_agent: "ingest-test/0",
        tls_client_env: "INGEST_TEST_TLS",
        licence: LicenceNames {
            app_key: "ingest-test-key",
            host: "licence.ingest-test.invalid",
            credential_service: "ingest-test-licence",
            device_account: "ingest-test-device",
            entitlements_arg: "--ingest-test-entitlements",
        },
        cloud: CloudNames {
            container: "iCloud.ingest-test",
            zone: "IngestTestZone",
            subscription: "ingest-test-subscription",
            settings_file: "icloud-sync.json",
            requests_extras_key: "ingestTestExtras",
            default_device_name: "Test Mac",
        },
        text: IngestText::FIELD_NAMES,
    }
}

/// Isolates this test process's user folders under a temporary root and installs the
/// made-up host names. A test that resolves a folder or reads a name calls this first;
/// the first call does the work and the rest see it done.
pub(crate) fn install_for_tests() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // Not removed afterwards: no safe end-of-process hook exists, so the folder stays under temp.
        let root =
            std::env::temp_dir().join(format!("ingest-protocol-test-{}", std::process::id()));
        crate::isolate_user_folders(&root);
        install(test_host()).expect("the test host config installs");
    });
}

#[test]
fn images_action_is_free_and_wire_tag_is_images() {
    use crate::{
        entitlements_snapshot_for_tier, validate_media_spec, LicenseTier, MediaAction, MediaSpec,
    };
    install_for_tests();
    let free = entitlements_snapshot_for_tier(LicenseTier::Free);
    let spec = MediaSpec {
        action: MediaAction::Images,
        ..MediaSpec::default()
    };
    assert!(validate_media_spec(Some(&spec), &free).is_ok());
    assert_eq!(
        serde_json::to_string(&MediaAction::Images).unwrap(),
        "\"images\""
    );
    let both = MediaSpec {
        action: MediaAction::Both,
        ..MediaSpec::default()
    };
    assert!(validate_media_spec(Some(&both), &free).is_err());
}

#[test]
fn image_download_meta_round_trips_and_rejects_partial() {
    use crate::{ImageDownloadMeta, MEDIA_ACTION_DOWNLOAD_IMAGES};
    let meta = ImageDownloadMeta {
        kind: "images".into(),
        count: 2,
        bytes: 30,
        files: vec!["a/1.png".into(), "a/2.png".into()],
        fallback: vec![1],
    };
    let json = serde_json::to_string(&meta).unwrap();
    let parsed =
        ImageDownloadMeta::from_row_meta(Some(MEDIA_ACTION_DOWNLOAD_IMAGES), Some(&json)).unwrap();
    assert_eq!(parsed, meta);
    // Other rows never parse as image outputs; incomplete JSON is rejected, not defaulted.
    assert!(ImageDownloadMeta::from_row_meta(Some("download_video"), Some(&json)).is_none());
    assert!(
        ImageDownloadMeta::from_row_meta(Some(MEDIA_ACTION_DOWNLOAD_IMAGES), Some("{}")).is_none()
    );
}

#[test]
fn duplicate_rejection_round_trips_through_the_engine_string() {
    use crate::{duplicate_rejection_text, parse_duplicate_rejection, DuplicateSubmission};
    let duplicate = DuplicateSubmission {
        input: "https://example.com/a?x=1".into(),
        existing_job_id: "job-1700-0".into(),
    };
    let text = duplicate_rejection_text(&duplicate);
    assert!(text.starts_with("duplicate_submission:"), "{text}");
    assert_eq!(parse_duplicate_rejection(&text), Some(duplicate));
}

#[test]
fn ordinary_rejections_are_not_read_as_duplicates() {
    use crate::parse_duplicate_rejection;
    assert_eq!(
        parse_duplicate_rejection("queue worker is not running"),
        None
    );
    assert_eq!(
        parse_duplicate_rejection("duplicate_submission:{not json"),
        None
    );
}

#[test]
fn entitlements_snapshot_has_no_batch_accepted_field() {
    use crate::{entitlements_snapshot_for_tier, LicenseTier};
    let free = entitlements_snapshot_for_tier(LicenseTier::Free);
    let json = serde_json::to_value(&free).unwrap();
    assert!(json.get("batch_accepted").is_none(), "{json}");
    assert_eq!(json["scanned_pdf_ocr"], false);
}

/// `snake_case` wire tag back to the PascalCase variant name.
fn pascal(tag: &str) -> String {
    tag.split('_')
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|first| first.to_ascii_uppercase().to_string() + chars.as_str())
                .unwrap_or_default()
        })
        .collect()
}

#[test]
fn request_name_matches_the_wire_tag() {
    use crate::EngineRequest;
    for request in [
        EngineRequest::Health,
        EngineRequest::GetSnapshot,
        EngineRequest::Doctor,
        EngineRequest::Shutdown,
        EngineRequest::WhisperRuntimeStatus,
        EngineRequest::CancelJob { id: "j".into() },
    ] {
        let json = serde_json::to_value(&request).unwrap();
        let tag = json["method"].as_str().unwrap();
        assert_eq!(request.name(), pascal(tag), "{json}");
    }
}

#[test]
fn request_name_never_carries_payload() {
    let request = crate::EngineRequest::CancelJob {
        id: "secret-job-id".into(),
    };
    assert!(!request.name().contains("secret"));
}

#[test]
fn snapshots_are_requests_that_round_trip_through_a_wire_call() {
    use crate::{EngineRequest, Settings};
    let request = EngineRequest::SetSettings(Settings::default());
    let (method, params) = request.to_call().unwrap();
    assert_eq!(method, "set_settings");
    assert!(
        params.get("method").is_none(),
        "method is not part of params"
    );
    let back = EngineRequest::from_call(&method, params).unwrap();
    assert_eq!(back.name(), "SetSettings");
    let (method, params) = EngineRequest::Shutdown.to_call().unwrap();
    assert_eq!(method, "shutdown");
    assert!(matches!(
        EngineRequest::from_call(&method, params),
        Ok(EngineRequest::Shutdown)
    ));
    let call = EngineRequest::SubmitProfileImages {
        url: "u".into(),
        limit: Some(3),
    };
    let (method, params) = call.to_call().unwrap();
    assert_eq!(params["limit"], 3);
    assert!(EngineRequest::from_call(&method, params).is_ok());
}

/// Adapted: the wire error is a free pair of functions here, not methods.
#[test]
fn needs_auth_platform_survives_the_wire_error() {
    use crate::{engine_error_from_wire, engine_error_into_wire, EngineError};
    let error = EngineError::new("needs_auth", "Sign in to Instagram to list this profile.")
        .with_details(serde_json::json!({ "platform": "Instagram" }));
    let wire = engine_error_into_wire(error);
    assert_eq!(wire.code, "needs_auth");
    let back = engine_error_from_wire(wire);
    assert_eq!(back.details.unwrap()["platform"], "Instagram");
    let plain = engine_error_from_wire(engine_error_into_wire(EngineError::new("history", "bad")));
    assert_eq!(
        (plain.code.as_str(), plain.message.as_str()),
        ("history", "bad")
    );
    assert!(plain.details.is_none());
}

#[test]
fn events_ride_event_frames_and_decode_back() {
    use crate::{event_frame, parse_event, EngineEvent, Frame};
    let event = EngineEvent::ModelStoreError {
        model_id: "m".into(),
    };
    let Frame::Event {
        id, event: value, ..
    } = event_frame(Some(4), &event)
    else {
        panic!("not an event frame");
    };
    assert_eq!(id, Some(4));
    assert!(matches!(
        parse_event(&value),
        Some(EngineEvent::ModelStoreError { model_id }) if model_id == "m"
    ));
}

/// The request shape of a profile-images submit, as the shell sends it: the `limit` key is optional.
#[test]
fn submit_profile_images_request_shape_is_stable() {
    use crate::EngineRequest;
    let request: EngineRequest = serde_json::from_value(serde_json::json!({
        "method": "submit_profile_images",
        "url": "https://profiles.ingest-test.invalid/someone",
    }))
    .unwrap();
    assert!(matches!(
        request,
        EngineRequest::SubmitProfileImages { limit: None, .. }
    ));
}
