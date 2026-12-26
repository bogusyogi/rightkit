//! Stored ids and the analysis-media path. The ids are stored in the host database and are compared on replay, so the
//! canonical text below must stay byte for byte what PostRight wrote: sorted object keys, no whitespace, and the
//! first 16 hex digits of the BLAKE3 digest of that text.
//!
//! This is not swapped for `rightkit-evidence-contracts` canonical JSON: the two differ on float formatting, and a
//! swap needs a golden test on stored ids first.

use std::path::{Path, PathBuf};

use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::Fail;
use serde_json::{json, Value};

use crate::protocol::{AcqCreator, AcqWindow};
use crate::util::bad;

/// Raw reference media root, under the store root: `<store root>/analysis-media/<venture>/<channel>/<account>`.
pub const ANALYSIS_DIR: &str = "analysis-media";

/// Appends the canonical text of `v` to `out`: sorted object keys, compact form.
pub fn canon(v: &Value, out: &mut String) {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).unwrap_or_default());
                out.push(':');
                canon(&map[k], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canon(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// 16 lower-case hex digits: the first 64 bits of the BLAKE3 digest of the canonical text.
pub fn hash16(v: &Value) -> String {
    let mut text = String::new();
    canon(v, &mut text);
    rightkit_fs::digest::blake3_bytes(text.as_bytes())[..16].to_string()
}

/// The scope as a JSON object.
pub fn scope_json(s: &Scope) -> Value {
    json!({ "venture": s.venture, "channel": s.channel, "account": s.account })
}

/// The input of an approval or request id: scope, creator, window and item count.
pub fn run_json(scope: &Scope, creator: &AcqCreator, window: &AcqWindow, max_items: i64) -> Value {
    json!({
        "scope": scope_json(scope),
        "creator": { "platform": creator.platform, "handle": creator.handle, "profileUrl": creator.profile_url },
        "window": { "from": window.from, "to": window.to },
        "maxItems": max_items,
    })
}

/// A scope name is a safe path segment: non-empty, no leading dot, no control character, no separator.
fn segment_ok(raw: &str) -> bool {
    !raw.is_empty()
        && !raw.starts_with('.')
        && !raw
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
}

/// `<store root>/analysis-media/<venture>/<channel>/<account>`. A scope name that is not a safe segment is
/// `bad_input` before anything is read or written.
pub fn analysis_root(store_root: &Path, scope: &Scope) -> Result<PathBuf, Fail> {
    if ![&scope.venture, &scope.channel, &scope.account]
        .into_iter()
        .all(|s| segment_ok(s))
    {
        return Err(bad("scope names are not safe path segments"));
    }
    Ok(store_root
        .join(ANALYSIS_DIR)
        .join(&scope.venture)
        .join(&scope.channel)
        .join(&scope.account))
}
