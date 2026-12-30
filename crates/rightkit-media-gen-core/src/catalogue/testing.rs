use super::*;

/// ISO date `n` days before today.
pub fn days_ago(n: i64) -> String {
    let d = Date::from_julian_day(today().to_julian_day() - n as i32).unwrap();
    format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
}

/// A valid entry for `provider` exercising every input type and a tiered per-second price.
pub fn sample(provider: &str, model: &str) -> Value {
    json!({
        "provider": provider, "model": model, "kind": "motion_control", "label": "Declared test model",
        "endpoint": format!("{model}/v1"),
        "inputs": [
            {"param": "prompt", "json_key": "prompt", "type": "string"},
            {"param": "video_url", "json_key": "video_url", "type": "url", "role": "video", "required": true},
            {"param": "image_urls", "json_key": "image_urls", "type": "url_list", "role": "reference", "required": true, "max_items": 2},
            {"param": "duration", "json_key": "duration", "type": "integer", "default": 5, "min": 3, "max": 15},
            {"param": "resolution", "json_key": "resolution", "type": "string", "enum": ["720p", "1080p"], "default": "720p"},
            {"param": "keep_audio", "json_key": "keep_original_sound", "type": "boolean", "default": true},
            {"param": "strength", "json_key": "strength", "type": "number", "min": 0, "max": 1, "aliases": ["intensity"]}
        ],
        "constants": {"mode": "std"},
        "pricing": {"kind": "per_second", "usd": 0.1, "seconds_param": "duration",
            "by": {"param": "resolution", "values": {"720p": 0.1, "1080p": 0.2}}},
        "priced_at": days_ago(1),
        "price_source": "https://example.com/pricing",
        "durations": {"min_duration_s": 3, "max_duration_s": 15, "default_duration_s": 5}
    })
}
