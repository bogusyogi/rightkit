//! Wire and catalog rules of the generation engine client, checked without an engine: the
//! duration rules read from a catalog, the probe flag, the result descriptor, progress events and
//! the truncation of a job page.

use rightkit_engine_host::call::CallError;
use rightkit_media_gen_client::{
    media_needs_probe, parse_label_durations, progress_event, DurationRule, Error, GenerateSpec,
    GenerationClient, JobListQuery, MediaKind, ModelCatalog, RawOutput, Runner,
};
use serde_json::{json, Value};

/// Answers every call with the same stdout.
struct Canned(String);

impl Runner for Canned {
    fn run(&self, _words: &[&str], _input: Option<&str>) -> Result<RawOutput, CallError> {
        Ok(RawOutput {
            stdout: self.0.clone(),
            stderr: String::new(),
            code: Some(0),
        })
    }
}

fn video(provider: &str, model: &str, duration: Value) -> GenerateSpec {
    GenerateSpec {
        kind: MediaKind::Video,
        provider: provider.into(),
        model: model.into(),
        prompt: "a clip".into(),
        params: json!({ "duration": duration }),
    }
}

#[test]
fn durations_read_from_a_label_are_a_closed_set_a_range_or_only_a_default() {
    assert_eq!(
        parse_label_durations("Wan 2.2 480p ultra-fast (5 or 8 s, $0.01/s)"),
        DurationRule::Set { secs: vec![5, 8] }
    );
    assert_eq!(
        parse_label_durations("Kling 3.0 Pro (3-15 s, first+last frame, $0.112/s)"),
        DurationRule::Range { min: 3, max: 15 }
    );
    assert_eq!(
        parse_label_durations("Veo 3.1 Fast text-to-video (4 s, no audio, $0.10/s)"),
        DurationRule::Default { secs: 4 }
    );
    assert_eq!(
        parse_label_durations("FLUX.2 klein 9B (image, ~$0.006/MP)"),
        DurationRule::Unspecified
    );
}

#[test]
fn a_media_probe_null_in_a_required_field_asks_for_a_probe() {
    assert!(media_needs_probe(
        &json!({"kind": "voice", "duration_s": null}),
        "audio/wav"
    ));
    assert!(!media_needs_probe(
        &json!({"kind": "voice", "duration_s": 2.0}),
        "audio/wav"
    ));
    assert!(media_needs_probe(
        &json!({"kind": "video", "width": 1, "height": 1, "duration_s": null}),
        "video/mp4"
    ));
    assert!(!media_needs_probe(
        &json!({"kind": "image", "width": 1, "height": 1}),
        "image/png"
    ));
}

#[test]
fn a_result_descriptor_reads_its_assets_and_ignores_flattened_fields() {
    let v = json!({
        "job_id": "j1", "provider": "top", "model": "top-model",
        "asset_id": "FLAT", "path": "/nope", "sha256": "0",
        "assets": [{"asset_id": "a1", "path": "/p/a1.png", "sha256": "ab",
            "bytes": 3, "mime": "image/png",
            "media": {"kind": "image", "width": 2, "height": 3, "duration_s": null}}],
    });
    let client = GenerationClient::new(Canned(v.to_string()));
    let d = client.job_result("j1").unwrap();
    assert_eq!(d.assets.len(), 1);
    assert_eq!(d.assets[0].asset_id, "a1");
    assert_eq!(d.assets[0].provider, None);
    assert_eq!(
        (d.provider.as_str(), d.model.as_str()),
        ("top", "top-model")
    );

    let without_assets =
        json!({"job_id": "j1", "asset_id": "FLAT", "path": "/nope", "sha256": "0"});
    let client = GenerationClient::new(Canned(without_assets.to_string()));
    assert!(matches!(
        client.job_result("j1"),
        Err(Error::BadOutput { .. })
    ));
}

#[test]
fn durations_come_from_the_engine_catalog_and_bad_ones_are_refused() {
    let labels = ModelCatalog::from_value(&json!([
        {"provider": "p", "model": "wan", "kind": "video", "label": "Wan (5 or 8 s)"},
        {"provider": "p", "model": "kling", "kind": "video", "label": "Kling (3-15 s)"},
        {"provider": "p", "model": "dear", "kind": "image", "label": "Dear", "est_usd": 0.2},
        {"provider": "p", "model": "cheap", "kind": "image", "label": "Cheap", "est_usd": 0.01},
        {"provider": "p", "model": "unpriced", "kind": "image", "label": "Unpriced"},
        {"provider": "heygen", "model": "avatar-video", "kind": "avatar", "label": "Avatar"},
    ]));
    assert_eq!(labels.cheapest("image").unwrap().model, "cheap");
    assert_eq!(labels.get("heygen", "avatar-video").unwrap().kind, "avatar");
    for (model, value, accepted) in [
        ("wan", json!(5), true),
        ("wan", json!("8s"), true),
        ("wan", json!(6), false),
        ("wan", json!("abc"), false),
        ("kling", json!(3), true),
        ("kling", json!(15), true),
        ("kling", json!(2), false),
        ("kling", json!("16s"), false),
        ("not-listed", json!(7), true),
    ] {
        let checked = labels.validate(&video("p", model, value.clone()));
        assert_eq!(checked.is_ok(), accepted, "{model} {value}");
    }
    let refused = labels.validate(&video("p", "wan", json!(6))).unwrap_err();
    assert_eq!(refused.field, "params.duration");
    assert_eq!(refused.allowed, ["5", "8"]);
    assert!(refused.message.contains("5 or 8"), "{}", refused.message);

    let structured = ModelCatalog::from_value_structured(&json!([
        {"provider": "p", "model": "one", "kind": "video", "label": "One (4 s)",
            "durations_s": [4]},
        {"provider": "p", "model": "talk", "kind": "video", "label": "Talk",
            "min_duration_s": 3, "max_duration_s": 600},
    ]));
    assert_eq!(
        structured.get("p", "one").unwrap().durations,
        DurationRule::Set { secs: vec![4] }
    );
    for (model, value, accepted) in [
        ("one", json!(4), true),
        ("one", json!(6), false),
        ("talk", json!(600), true),
        ("talk", json!(601), false),
    ] {
        let checked = structured.validate(&video("p", model, value.clone()));
        assert_eq!(checked.is_ok(), accepted, "{model} {value}");
    }
}

#[test]
fn a_job_progress_line_becomes_a_host_event_and_other_lines_stay_generic() {
    let line = json!({"event": "job.progress", "job_id": "j", "status": "running",
        "stage": "downloading", "attempt": 2, "at": "t", "message": "m"});
    let ev = progress_event(&line, Some("r"), None);
    assert_eq!(ev["event"], "media_gen.job_progress");
    assert_eq!(
        (ev["stage"].as_str(), ev["message"].as_str()),
        (Some("downloading"), Some("m"))
    );
    assert_eq!(ev["request_id"], "r");

    let other = progress_event(&json!({"event": "x"}), None, Some("cmd"));
    assert_eq!(other["event"], "media_gen.progress");
    assert_eq!(other["data"]["event"], "x");
}

#[test]
fn a_full_job_page_without_the_truncated_flag_reports_truncation() {
    let rows = json!({"jobs": [
        {"job_id": "j1", "status": "complete"},
        {"job_id": "j2", "status": "complete"},
    ]})
    .to_string();
    let client = GenerationClient::new(Canned(rows));
    let query = |limit: u32| JobListQuery {
        limit: Some(limit),
        ..JobListQuery::default()
    };
    assert!(client.job_page(&query(2)).unwrap().truncated);
    assert!(!client.job_page(&query(3)).unwrap().truncated);
}

#[test]
fn structured_duration_fields_in_a_catalog_row_are_enforced_on_a_spec() {
    let catalog = ModelCatalog::from_value(&json!([
        {"provider": "p", "model": "a", "kind": "video", "label": "A (4 s)",
            "est_usd": 1.0, "durations": [8, 6]},
        {"provider": "p", "model": "b", "kind": "video", "label": "B",
            "est_usd": 1.0, "min_duration_s": 2, "max_duration_s": 4},
        {"provider": "p", "model": "empty", "kind": "video", "label": "C",
            "est_usd": 1.0, "min_duration_s": 9, "max_duration_s": 4},
    ]));
    assert_eq!(
        catalog.get("p", "a").unwrap().durations,
        DurationRule::Set { secs: vec![6, 8] }
    );
    assert_eq!(
        catalog.get("p", "b").unwrap().durations,
        DurationRule::Range { min: 2, max: 4 }
    );
    assert!(catalog.validate(&video("p", "a", json!(4))).is_err());
    assert!(catalog.validate(&video("p", "b", json!(3))).is_ok());
    let empty = &catalog.get("p", "empty").unwrap().durations;
    assert_eq!(*empty, DurationRule::Unspecified);
    assert!(catalog.validate(&video("p", "empty", json!(6))).is_ok());
}

#[test]
fn a_structured_catalog_reads_the_structured_fields_and_never_the_label() {
    let catalog = ModelCatalog::from_value_structured(&json!([
        {"provider": "wavespeed", "model": "infinitetalk", "kind": "video",
            "label": "InfiniteTalk (5 or 8 s)", "est_usd": 0.3,
            "min_duration_s": 3, "max_duration_s": 600},
        {"provider": "fake", "model": "fake-voice", "kind": "voice",
            "label": "Fake voice (4 s)", "est_usd": 0.001},
        {"provider": "fal", "model": "fal-ai/veo3.1/fast", "kind": "video",
            "label": "Veo (4 s)", "est_usd": 0.4,
            "durations_s": [4, 6, 8], "default_duration_s": 4},
    ]));
    assert!(catalog.structured_durations);
    let it = catalog.get("wavespeed", "infinitetalk").unwrap();
    assert_eq!(it.durations, DurationRule::Range { min: 3, max: 600 });
    assert_eq!(it.default_duration_s, None);
    assert_eq!(
        catalog.get("fake", "fake-voice").unwrap().durations,
        DurationRule::Unspecified
    );
    let veo = catalog.get("fal", "fal-ai/veo3.1/fast").unwrap();
    assert_eq!(
        veo.durations,
        DurationRule::Set {
            secs: vec![4, 6, 8]
        }
    );
    assert_eq!(veo.default_duration_s, Some(4));
}

#[test]
fn a_single_value_label_is_a_default_and_is_not_enforced_without_the_capability() {
    let catalog = ModelCatalog::from_value(&json!([
        {"provider": "fal", "model": "fal-ai/veo3.1/fast", "kind": "video",
            "label": "Veo 3.1 Fast text-to-video (4 s, no audio, $0.10/s)", "est_usd": 0.4},
    ]));
    assert!(!catalog.structured_durations);
    let veo = catalog.get("fal", "fal-ai/veo3.1/fast").unwrap();
    assert_eq!(veo.durations, DurationRule::Default { secs: 4 });
    assert!(catalog
        .validate(&video("fal", "fal-ai/veo3.1/fast", json!(5)))
        .is_ok());
    assert!(catalog
        .validate(&video("fal", "fal-ai/veo3.1/fast", json!(6)))
        .is_ok());
}

#[test]
fn an_asset_the_engine_reports_as_corrupt_is_an_engine_error() {
    let body =
        json!({"error": {"code": "asset_corrupt", "message": "sha256 mismatch"}}).to_string();
    let client = GenerationClient::new(Canned(body));
    assert!(matches!(
        client.asset_resolve("a1"),
        Err(Error::Engine { ref code, .. }) if code == "asset_corrupt"
    ));
}
