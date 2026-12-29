use rightkit_pipeline::journal::import_key;
use rightkit_pipeline::{
    new_request_id, parse_label_durations, DurationRule, JournalData, MAX_INPUT_ARG_BYTES,
    REQUIRED_CAPABILITIES, REQUIRED_CONTRACT_VERSION,
};

#[test]
fn reexported_duration_rule_and_label_parsing_work_through_pipeline_shim() {
    let set = parse_label_durations("Model X (5 or 8 s, 1080p)");
    assert_eq!(set, DurationRule::Set { secs: vec![5, 8] });
    assert_eq!(set.allows(5), Some(true));
    assert_eq!(set.allows(8), Some(true));
    assert_eq!(set.allows(6), Some(false));
    assert_eq!(set.describe(), "5 or 8");

    let range = parse_label_durations("Model Y (3-15 s, fast)");
    assert_eq!(range, DurationRule::Range { min: 3, max: 15 });
    assert_eq!(range.allows(3), Some(true));
    assert_eq!(range.allows(15), Some(true));
    assert_eq!(range.allows(16), Some(false));
    assert_eq!(range.describe(), "3-15");

    let single = parse_label_durations("Model Z (4 s)");
    assert_eq!(single, DurationRule::Default { secs: 4 });
    assert_eq!(single.allows(10), None);
    assert_eq!(single.describe(), "");

    let none = parse_label_durations("Model W (portrait)");
    assert_eq!(none, DurationRule::Unspecified);
    assert_eq!(none.allows(5), None);
}

#[test]
fn reexported_journal_helpers_and_contract_constants_match_client() {
    assert_eq!(import_key("job-12", "asset-3"), "job-12:asset-3");
    assert_eq!(REQUIRED_CONTRACT_VERSION, 2);
    assert!(REQUIRED_CAPABILITIES.contains(&("generate", 1)));
    assert!(REQUIRED_CAPABILITIES.contains(&("job.ack", 1)));
    assert_ne!(MAX_INPUT_ARG_BYTES, 0);

    // The same salt twice: an id must be fresh on its own.
    let id_a = new_request_id("salt");
    let id_b = new_request_id("salt");
    assert!(!id_a.is_empty());
    assert_ne!(id_a, id_b);

    let data = JournalData::default();
    assert!(!data.imported(&id_a));
    assert!(!data.holds(&id_a));
}

#[cfg(feature = "channel-recipe")]
#[test]
fn channel_recipe_feature_reexports_finishing_keys_and_validate() {
    // Regression for 8bdf450232: CutRight enables `channel-recipe` and expects the 0.1.x path.
    let keys = rightkit_pipeline::channel_recipe::FINISHING_KEYS;
    assert!(keys.contains(&"caption_style"));
    assert!(keys.contains(&"color_preset"));
    assert!(keys.contains(&"audio_preset"));
    assert!(keys.contains(&"lut_path"));
    let _validate_symbol = rightkit_pipeline::channel_recipe::validate;
}
