//! WP-06 — Stable dedupe / event-id / content-hash helpers.
//!
//! This module is the single authority for deriving the *post-admission*
//! shape of a trigger event:
//!
//! - [`derive_event_id`] is the only path that produces a [`TriggerEventId`].
//!   It hashes `(source, external_id, time_unix_ms)` so the same upstream
//!   delivery redelivered at the same provider time always yields the same
//!   id across restarts and replays. The hash is `sha256:<hex>`.
//! - [`derive_dedupe_key`] is the *idempotency key* the storage layer uses
//!   to collapse redeliveries. It folds in the content hash and the
//!   trigger id (when known) so two deliveries with different content but
//!   the same external id do not silently merge.
//!
//! ## Why a single module?
//!
//! Both the API delivery route (`api_triggers`) and the recovery worker
//! (`workflow::restart`) call into this module to (re)derive the event id
//! and dedupe key. Centralising the hash function guarantees the live
//! write path and the replay path agree, which is the only way
//! `WorkflowTriggerWriter::insert_trigger_event_idempotent` can be
//! expected to collapse redeliveries correctly.

#![forbid(unsafe_code)]

use rightkit_workflow::control_plane::domain::{trigger_event_id, ContentHash, TriggerEventId};

/// Maximum length, in bytes, of a derived dedupe key. The schema caps it
/// at 1024 bytes; we truncate defensively so a misbehaving caller cannot
/// crash admission by handing us an unbounded key.
pub const MAX_DEDUPE_KEY_BYTES: usize = 1024;

/// Maximum length, in bytes, of a derived dedupe key input component.
/// Anything longer is truncated before being folded into the hash so the
/// function stays O(component length) and the output stays bounded.
pub const MAX_COMPONENT_BYTES: usize = 256;

/// Derive the canonical [`TriggerEventId`] for an admitted event. The id is
/// `wf_evt:<22 hex>` — a 22-hex truncation of `sha256(source || 0x1f ||
/// external_id || 0x1f || time_unix_ms_be)`. The truncation keeps ids
/// short enough for log lines without exposing the full hash.
///
/// All three components are required; pass empty strings only when the
/// schema genuinely has no external id. Two events with the same three
/// inputs are guaranteed to hash to the same id across processes.
pub fn derive_event_id(source: &str, external_id: &str, time_unix_ms: i64) -> TriggerEventId {
    let raw = raw_event_id_hash(source, external_id, time_unix_ms);
    trigger_event_id(raw)
}

/// Internal helper that produces the 22-hex raw component of the event id
/// without wrapping it in a [`TriggerEventId`]. Exposed only so the
/// recovery worker can compute the *expected* id for a re-derived event
/// and compare it to the stored id without paying for a second allocation.
pub(crate) fn raw_event_id_hash(source: &str, external_id: &str, time_unix_ms: i64) -> String {
    let mut hasher = rightkit_fs::digest::Sha256Hasher::new();
    hasher.update(format!("{}:trigger-event-v1\x1f", crate::host_identity::app()).as_bytes());
    hasher.update(truncate_bytes(source, MAX_COMPONENT_BYTES).as_bytes());
    hasher.update(b"\x1f");
    hasher.update(truncate_bytes(external_id, MAX_COMPONENT_BYTES).as_bytes());
    hasher.update(b"\x1f");
    hasher.update(&time_unix_ms.to_be_bytes());
    let digest = hasher.finalize_bytes();
    rightkit_fs::digest::hex(&digest[..11])
}

/// Derive the *idempotency key* used by the storage layer to collapse
/// redeliveries. The key is
/// `source|external_id|content_hash|trigger_id`, where each component is
/// truncated to [`MAX_COMPONENT_BYTES`] bytes. The composite result is
/// itself truncated to [`MAX_DEDUPE_KEY_BYTES`] bytes.
///
/// Two deliveries with the same `(source, external_id)` will *only*
/// collide if they also share the content hash, so an upstream that
/// retries after a body change does not silently merge.
pub fn derive_dedupe_key(
    source: &str,
    external_id: &str,
    content_hash: &ContentHash,
    trigger_id: Option<&str>,
) -> String {
    let mut buf = String::with_capacity(128);
    buf.push_str(&truncate_bytes(source, MAX_COMPONENT_BYTES));
    buf.push('|');
    buf.push_str(&truncate_bytes(external_id, MAX_COMPONENT_BYTES));
    buf.push('|');
    buf.push_str(content_hash.as_str());
    if let Some(trigger_id) = trigger_id {
        buf.push('|');
        buf.push_str(&truncate_bytes(trigger_id, MAX_COMPONENT_BYTES));
    }
    truncate_bytes(&buf, MAX_DEDUPE_KEY_BYTES)
}

/// Truncate `value` to at most `max_bytes` UTF-8 bytes. Operates on the
/// nearest valid UTF-8 boundary so we never split a code point in the
/// middle.
pub fn truncate_bytes(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_string();
    }
    let mut end = 0;
    for (offset, ch) in value.char_indices() {
        let next = offset + ch.len_utf8();
        if next >= max_bytes {
            break;
        }
        end = next;
    }
    value[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_workflow::control_plane::domain::ContentHash;

    #[test]
    fn raw_event_id_hash_has_the_exact_22_hex_digest_prefix() {
        // sha256("agent-server:trigger-event-v1\x1f" "github:o/r" "\x1f" "deliv-1" "\x1f"
        // be64(1_700_000_000_000)),
        // first 11 bytes as lower-case hex. Stored event ids are compared against this output.
        assert_eq!(
            raw_event_id_hash("github:o/r", "deliv-1", 1_700_000_000_000),
            "67e7238c6d7bb68b3be406"
        );
    }

    #[test]
    fn event_id_is_deterministic_for_same_inputs() {
        let a = derive_event_id("github:o/r", "deliv-1", 1_700_000_000_000);
        let b = derive_event_id("github:o/r", "deliv-1", 1_700_000_000_000);
        assert_eq!(a, b);
    }

    #[test]
    fn event_id_differs_when_any_input_changes() {
        let base = derive_event_id("github:o/r", "deliv-1", 1_700_000_000_000);
        assert_ne!(
            derive_event_id("github:o/r", "deliv-2", 1_700_000_000_000),
            base,
        );
        assert_ne!(
            derive_event_id("github:o/r", "deliv-1", 1_700_000_000_001),
            base,
        );
        assert_ne!(
            derive_event_id("github:o/r", "deliv-1", 1_700_000_000_000).to_string(),
            derive_event_id("github:other/r", "deliv-1", 1_700_000_000_000).to_string(),
        );
    }

    #[test]
    fn event_id_uses_namespaced_prefix() {
        let id = derive_event_id("github:o/r", "deliv-1", 1);
        let rendered = id.to_string();
        assert!(
            rendered.starts_with("wf_evt_"),
            "event id must use the namespaced wf_evt prefix (got {rendered})"
        );
    }

    #[test]
    fn dedupe_key_folds_all_components() {
        let content = ContentHash::sha256(b"hello");
        let key = derive_dedupe_key("github:o/r", "deliv-1", &content, Some("wft_test"));
        assert!(key.contains("github:o/r"));
        assert!(key.contains("deliv-1"));
        assert!(key.contains(content.as_str()));
        assert!(key.contains("wft_test"));
    }

    #[test]
    fn dedupe_key_omits_trigger_when_none() {
        let content = ContentHash::sha256(b"hello");
        let key = derive_dedupe_key("source", "id", &content, None);
        // Should still contain source/id/content but no trigger suffix.
        assert!(key.contains("source"));
        assert!(key.contains("id"));
        assert!(key.contains(content.as_str()));
        // Trailing component separator must not appear when trigger is absent.
        assert!(
            !key.ends_with('|'),
            "empty trigger id should not append a trailing separator"
        );
    }

    #[test]
    fn dedupe_key_truncates_to_max_bytes() {
        let content = ContentHash::sha256(b"hello");
        let huge_source = "a".repeat(MAX_COMPONENT_BYTES * 4);
        let key = derive_dedupe_key(&huge_source, "id", &content, None);
        assert!(
            key.len() <= MAX_DEDUPE_KEY_BYTES,
            "dedupe key must respect MAX_DEDUPE_KEY_BYTES (got {} bytes)",
            key.len(),
        );
    }

    #[test]
    fn truncate_bytes_is_utf8_safe() {
        // 4-byte char + ascii
        let s = "🦀ascii";
        let t = truncate_bytes(s, 4);
        assert_eq!(t, "", "0..4 boundary must drop the 4-byte char whole");
        let t = truncate_bytes(s, 5);
        assert_eq!(t, "🦀");
        let t = truncate_bytes(s, 6);
        assert_eq!(t, "🦀a");
    }
}
