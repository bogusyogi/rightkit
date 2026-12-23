//! The stored licence record as text, read without any client machinery.
//!
//! The M12 native client stores the licence as an envelope in one credential item:
//! `{"rkv":1,"revision":"<random 128-bit>","state":"active"|"tombstone","record":{...}}`. A
//! tombstone is a deactivated licence and means no licence at all. Before M12 an app stored the
//! bare `@rightkit/license` record (`{"status":"active","signedToken":"...",...}`); a bare record
//! has no `rkv` key and is read as active with no revision. This module reads either form and is
//! always compiled, so an engine that keeps its own reader closure (see
//! [`crate::CredentialTokenSource`]) understands both without enabling the `client` feature.
//!
//! It extracts the signed token and the end of the device lease. The token is still authenticated by
//! the verifier after it is loaded; nothing here grants anything.

use serde_json::{Map, Value};

use crate::time::parse_rfc3339;

/// The top-level key that marks an envelope.
pub(crate) const ENVELOPE_KEY: &str = "rkv";
/// The envelope version this crate writes and reads.
pub(crate) const ENVELOPE_VERSION: u64 = 1;

const UNREADABLE: &str = "stored licence record is unreadable";

/// A record whose status is one of these holds no licence, whatever token it still carries.
fn status_denies(status: &str) -> bool {
    matches!(
        status,
        "invalid" | "revoked" | "removed" | "failed" | "none"
    )
}

/// The signed token in the stored record text `text` (an envelope or a bare record).
///
/// - `Ok(None)`: no licence. A tombstone, a record whose status is not active, or an active
///   record that holds no signed token.
/// - `Ok(Some(token))`: the stored signed token, unverified.
/// - `Err(_)`: the text is not a readable record. Callers fail closed; this is never "no licence".
///
/// The error text is fixed and never quotes the input.
pub fn stored_signed_token(text: &str) -> Result<Option<String>, String> {
    let value: Value = serde_json::from_str(text).map_err(|_| UNREADABLE.to_string())?;
    let Some(top) = value.as_object() else {
        return Err(UNREADABLE.to_string());
    };
    let record: &Map<String, Value> = if top.contains_key(ENVELOPE_KEY) {
        if top.get(ENVELOPE_KEY).and_then(Value::as_u64) != Some(ENVELOPE_VERSION) {
            return Err("stored licence record has an unsupported version".to_string());
        }
        match top.get("state").and_then(Value::as_str) {
            Some("tombstone") => return Ok(None),
            Some("active") => {}
            _ => return Err(UNREADABLE.to_string()),
        }
        match top.get("record").and_then(Value::as_object) {
            Some(record) => record,
            None => return Err(UNREADABLE.to_string()),
        }
    } else {
        top
    };
    if record
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(status_denies)
    {
        return Ok(None);
    }
    Ok(record
        .get("signedToken")
        .or_else(|| record.get("signed_token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_owned))
}

pub(crate) fn get<'a>(map: &'a Map<String, Value>, names: &[&str]) -> Option<&'a Value> {
    names
        .iter()
        .find_map(|name| map.get(*name))
        .filter(|value| !value.is_null())
}

pub(crate) fn get_str(map: &Map<String, Value>, names: &[&str]) -> Option<String> {
    get(map, names)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// A time as Unix seconds: a number, or an RFC 3339 / digits string.
pub(crate) fn get_time(map: &Map<String, Value>, names: &[&str]) -> Option<i64> {
    match get(map, names)? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => parse_rfc3339(text).or_else(|| text.trim().parse().ok()),
        _ => None,
    }
}

/// `(expires_at, grace_seconds)` of the device lease in a record, in Unix seconds. `None` when the
/// record holds no complete lease (its id, generation and expiry).
pub(crate) fn lease_times(map: &Map<String, Value>) -> Option<(i64, i64)> {
    // The client's form: a nested `lease` object.
    if let Some(inner) = map.get("lease").and_then(Value::as_object) {
        get_str(inner, &["leaseId"])?;
        inner.get("generation").and_then(Value::as_u64)?;
        let expires_at =
            get_time(inner, &["expiresAtUnix"]).or_else(|| get_time(inner, &["expiresAt"]))?;
        let grace = inner.get("graceSeconds").and_then(Value::as_i64);
        return Some((expires_at, grace.unwrap_or(0)));
    }
    // HeardRight's flat form: lease_id, lease_generation, lease_expires_at_unix, ...
    get_str(map, &["lease_id", "leaseId"])?;
    map.get("lease_generation")
        .or_else(|| map.get("leaseGeneration"))
        .and_then(Value::as_u64)?;
    let expires_at = get_time(map, &["lease_expires_at_unix", "leaseExpiresAtUnix"])?;
    let grace = map
        .get("lease_grace_seconds")
        .or_else(|| map.get("leaseGraceSeconds"))
        .and_then(Value::as_i64);
    Some((expires_at, grace.unwrap_or(0)))
}

/// The first second the lease of the stored record text (an envelope or a bare record) no longer
/// covers. `None` when it holds no lease.
pub(crate) fn record_lease_end(text: &str) -> Option<i64> {
    let value: Value = serde_json::from_str(text).ok()?;
    let map = value.as_object()?;
    let record = map.get("record").and_then(Value::as_object).unwrap_or(map);
    lease_times(record).map(|(expires_at, grace)| crate::lifecycle::lease_end(expires_at, grace))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lease_end_is_read_from_every_record_form() {
        let nested = r#"{"rkv":1,"revision":"r","state":"active","record":{"signedToken":"a.b",
            "lease":{"leaseId":"l","generation":2,"expiresAtUnix":1000,"graceSeconds":60}}}"#;
        assert_eq!(record_lease_end(nested), Some(1060));
        let flat = r#"{"signed_token":"a.b","lease_id":"l","lease_generation":2,"lease_expires_at_unix":1000}"#;
        assert_eq!(record_lease_end(flat), Some(1000));
        assert_eq!(record_lease_end(r#"{"signedToken":"a.b"}"#), None);
        assert_eq!(record_lease_end("a.b"), None);
    }

    #[test]
    fn a_bare_record_is_active_with_no_revision() {
        let text = r#"{"status":"active","deviceId":"d","signedToken":"a.b"}"#;
        assert_eq!(stored_signed_token(text), Ok(Some("a.b".to_string())));
        let snake = r#"{"signed_token":"c.d"}"#;
        assert_eq!(stored_signed_token(snake), Ok(Some("c.d".to_string())));
    }

    #[test]
    fn a_bare_record_that_is_not_active_or_holds_no_token_is_no_licence() {
        for status in ["invalid", "revoked", "removed", "failed", "none"] {
            let text = format!(r#"{{"status":"{status}","signedToken":"a.b"}}"#);
            assert_eq!(stored_signed_token(&text), Ok(None), "{status}");
        }
        assert_eq!(stored_signed_token(r#"{"status":"active"}"#), Ok(None));
        assert_eq!(
            stored_signed_token(r#"{"status":"active","signedToken":"  "}"#),
            Ok(None)
        );
    }

    #[test]
    fn an_active_envelope_yields_its_token_and_a_tombstone_yields_none() {
        let active = r#"{"rkv":1,"revision":"r","state":"active","record":{"status":"active","signedToken":"a.b"}}"#;
        assert_eq!(stored_signed_token(active), Ok(Some("a.b".to_string())));
        // A tombstone never yields a token, even one carrying a stale record.
        let tomb = r#"{"rkv":1,"revision":"r","state":"tombstone","record":{"signedToken":"a.b"}}"#;
        assert_eq!(stored_signed_token(tomb), Ok(None));
    }

    #[test]
    fn unreadable_or_unknown_envelopes_fail_closed_with_fixed_text() {
        for text in [
            "",
            "not json",
            "[]",
            r#"{"rkv":2,"state":"active","record":{}}"#,
            r#"{"rkv":1,"state":"weird","record":{}}"#,
            r#"{"rkv":1,"state":"active"}"#,
        ] {
            let error = stored_signed_token(text).unwrap_err();
            assert!(
                error.starts_with("stored licence record"),
                "{text}: {error}"
            );
        }
    }
}
