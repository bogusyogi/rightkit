//! The rules of an engine's `settings.set` request over a flat, open-key settings file: the
//! revision the caller sends back, and a top-level patch in which `null` removes a key.

use serde_json::{Map, Value};

/// `expected_revision` from a request's params: a decimal string (a revision can exceed 2^53, so
/// it is reported as text) or a number. `expectedRevision` is the older spelling of the same
/// field. Absent or `null` asks for no revision check; the error is the message for the caller.
pub fn expected_revision(params: &Value) -> Result<Option<u64>, &'static str> {
    match params
        .get("expected_revision")
        .or_else(|| params.get("expectedRevision"))
    {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => s
            .parse()
            .map(Some)
            .map_err(|_| "expected_revision must be the revision settings.get reported"),
        Some(Value::Number(n)) => n
            .as_u64()
            .map(Some)
            .ok_or("expected_revision must be a non-negative integer"),
        Some(_) => Err("expected_revision must be a string or a number"),
    }
}

/// Applies a top-level patch: a value replaces the key; `null` removes a key `settings` holds and
/// is stored as JSON null for one it does not.
///
/// This is not [`Store::patch`](crate::Store::patch) under
/// [`NullMeans::SetNull`](crate::NullMeans::SetNull), which stores `null` for a held open key and
/// keeps it. Run it inside [`Store::update`](crate::Store::update) or
/// [`Store::update_at`](crate::Store::update_at).
pub fn patch_removing_held_nulls(settings: &mut Map<String, Value>, patch: &Map<String, Value>) {
    for (key, value) in patch {
        if value.is_null() && settings.remove(key).is_some() {
            continue;
        }
        settings.insert(key.clone(), value.clone());
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{expected_revision, patch_removing_held_nulls};

    #[test]
    fn a_revision_is_read_from_text_or_number_and_never_guessed() {
        let big = json!({"expected_revision": "18446744073709551615"});
        assert_eq!(expected_revision(&big), Ok(Some(u64::MAX)));
        assert_eq!(
            expected_revision(&json!({"expectedRevision": 7})),
            Ok(Some(7))
        );
        assert_eq!(
            expected_revision(&json!({"expected_revision": null})),
            Ok(None)
        );
        assert_eq!(expected_revision(&json!({})), Ok(None));
        for bad in [json!("x"), json!(-1), json!(1.5), json!(true)] {
            assert!(expected_revision(&json!({"expected_revision": bad})).is_err());
        }
    }

    #[test]
    fn null_removes_a_held_key_and_is_stored_for_one_not_held() {
        let mut settings = json!({"a": 1, "b": 2}).as_object().unwrap().clone();
        let patch = json!({"a": null, "b": 3, "c": null});
        patch_removing_held_nulls(&mut settings, patch.as_object().unwrap());
        assert_eq!(json!(settings), json!({"b": 3, "c": null}));
    }
}
