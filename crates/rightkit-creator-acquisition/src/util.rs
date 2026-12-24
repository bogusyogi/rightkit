//! Shared input readers and checks. The error constructors and the input parser are the social-publish ones, so the
//! error codes and message shapes match every other RightKit store-bound crate.

use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::Fail;
use serde_json::Value;

use crate::protocol::{AcqCreator, AcqWindow};
use crate::vocab::{ACQ_METHOD_EXPORT, ACQ_METHOD_OFFICIAL, ACQ_METHOD_PUBLIC, ACQ_PLATFORMS};

pub use rightkit_social_publish::util::{bad, db_err, internal, parse_input};

/// Tolerance on float comparisons, in seconds or counts.
pub const EPS: f64 = 1e-6;

/// A string field of an object, if present and a string.
pub fn field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// A non-empty string field, else `bad_input` naming the field and `what`.
pub fn need<'a>(v: &'a Value, key: &str, what: &str) -> Result<&'a str, Fail> {
    field(v, key)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad(format!("{what}: {key} must be a non-empty string")))
}

/// A finite number >= 0 field, else `bad_input`.
pub fn need_f64(v: &Value, key: &str, what: &str) -> Result<f64, Fail> {
    v.get(key)
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite() && *n >= 0.0)
        .ok_or_else(|| bad(format!("{what}: {key} must be a number >= 0")))
}

/// A `YYYY-MM-DD` date as the UTC second of its midnight.
pub fn date_secs(date: &str, what: &str) -> Result<i64, Fail> {
    if date.len() != 10 {
        return Err(bad(format!("{what} must be YYYY-MM-DD, got {date}")));
    }
    time::parse_instant(&format!("{date}T00:00:00Z"), what)
}

/// `blake3:` followed by 64 lower-case hex digits.
pub fn blake3_ok(text: &str) -> bool {
    text.strip_prefix("blake3:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// The stored media id of a content hash: `media.` plus 16 hex digits.
pub fn media_id_of(blake3: &str) -> String {
    format!("media.{}", &blake3["blake3:".len().."blake3:".len() + 16])
}

/// Whether a counter's provenance method may be correlated with plays.
pub fn is_permitted_correlation(method: &str) -> bool {
    method == ACQ_METHOD_OFFICIAL || method == ACQ_METHOD_EXPORT
}

/// Whether a counter's provenance method may feed medians.
pub fn is_permitted_median(method: &str) -> bool {
    is_permitted_correlation(method) || method == ACQ_METHOD_PUBLIC
}

/// The approval checks shared by approve and request: platform, handle, https profile, window order, window not in
/// the future, and an item count of 1 to 200.
pub fn validate_run(
    creator: &AcqCreator,
    window: &AcqWindow,
    max_items: i64,
    now: i64,
) -> Result<(), Fail> {
    if !ACQ_PLATFORMS.contains(&creator.platform.as_str()) {
        return Err(bad(format!(
            "creator.platform must be one of {ACQ_PLATFORMS:?}"
        )));
    }
    if creator.handle.is_empty() || creator.handle.len() > 100 {
        return Err(bad("creator.handle must be 1 to 100 characters"));
    }
    if !creator.profile_url.starts_with("https://") {
        return Err(bad("creator.profileUrl must be https"));
    }
    let from = date_secs(&window.from, "window.from")?;
    let to = date_secs(&window.to, "window.to")?;
    if from > to {
        return Err(bad("window.from is after window.to"));
    }
    if to > now {
        return Err(bad("window.to may not be in the future"));
    }
    if !(1..=200).contains(&max_items) {
        return Err(bad("maxItems must be 1 to 200"));
    }
    Ok(())
}
