//! Native port of `blueprint/src/lib/run-ledger.mjs` (D42).
//!
//! A signed run ledger: an HMAC-SHA256 chain over version, commit, generation, provider and rule
//! digests, inputs, outputs and artifact hashes. A missing or tampered link fails verification.
//! A link's digest is the SHA-256 of the payload JSON in the fixed key order of the legacy
//! module, so a link built here and one built there agree when their nested values list their
//! keys in sorted order.

use crate::security::verify_session_token;
use rightkit_fs::digest::{hex, sha256_bytes, Sha256Hasher};
use serde_json::{json, Map, Value};

const PAYLOAD_KEYS: [&str; 9] = [
    "previous",
    "version",
    "commit",
    "generationId",
    "providerDigests",
    "ruleDigests",
    "inputs",
    "outputs",
    "artifactHashes",
];

/// The fields of one ledger link. An absent field is left out of the signed JSON, as an
/// undefined field is in the legacy module; `previous` is `Value::Null` for the first link.
#[derive(Debug, Clone, Default)]
pub struct LedgerPayload {
    pub previous: Option<Value>,
    pub version: Option<Value>,
    pub commit: Option<Value>,
    pub generation_id: Option<Value>,
    pub provider_digests: Option<Value>,
    pub rule_digests: Option<Value>,
    pub inputs: Option<Value>,
    pub outputs: Option<Value>,
    pub artifact_hashes: Option<Value>,
}

impl LedgerPayload {
    fn fields(&self) -> [Option<&Value>; 9] {
        [
            self.previous.as_ref(),
            self.version.as_ref(),
            self.commit.as_ref(),
            self.generation_id.as_ref(),
            self.provider_digests.as_ref(),
            self.rule_digests.as_ref(),
            self.inputs.as_ref(),
            self.outputs.as_ref(),
            self.artifact_hashes.as_ref(),
        ]
    }

    fn json_text(&self) -> String {
        ordered_text(PAYLOAD_KEYS.iter().copied().zip(self.fields()))
    }

    fn value(&self) -> Value {
        let mut object = Map::new();
        for (key, value) in PAYLOAD_KEYS.iter().zip(self.fields()) {
            if let Some(value) = value {
                object.insert((*key).to_owned(), value.clone());
            }
        }
        Value::Object(object)
    }

    fn from_value(value: &Value) -> Self {
        let field = |key: &str| value.get(key).cloned();
        Self {
            previous: field("previous"),
            version: field("version"),
            commit: field("commit"),
            generation_id: field("generationId"),
            provider_digests: field("providerDigests"),
            rule_digests: field("ruleDigests"),
            inputs: field("inputs"),
            outputs: field("outputs"),
            artifact_hashes: field("artifactHashes"),
        }
    }
}

fn ordered_text<'a>(fields: impl Iterator<Item = (&'a str, Option<&'a Value>)>) -> String {
    let parts: Vec<String> = fields
        .filter_map(|(key, value)| {
            value.map(|value| format!("{}:{}", Value::String(key.to_owned()), value))
        })
        .collect();
    format!("{{{}}}", parts.join(","))
}

/// HMAC-SHA256 of `message` under `key`, as lowercase hex.
pub fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> String {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        let mut hasher = Sha256Hasher::new();
        hasher.update(key);
        block[..32].copy_from_slice(&hasher.finalize_bytes());
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256Hasher::new();
    inner.update(&block.map(|byte| byte ^ 0x36));
    inner.update(message);
    let inner_digest = inner.finalize_bytes();
    let mut outer = Sha256Hasher::new();
    outer.update(&block.map(|byte| byte ^ 0x5c));
    outer.update(&inner_digest);
    hex(&outer.finalize_bytes())
}

/// Build one link: `{ schemaVersion, payload, digest, signature }`.
pub fn ledger_link(key: &[u8], payload: &LedgerPayload) -> Value {
    let digest = sha256_bytes(payload.json_text().as_bytes());
    let signature = hmac_sha256_hex(key, digest.as_bytes());
    json!({"schemaVersion": 1, "payload": payload.value(), "digest": digest, "signature": signature})
}

/// Verify one link. `expected_previous` of `None` skips the chain check (the first link). The
/// answer is `{ ok: true }` or `{ ok: false, reason }` with `missing_link_fields`, `broken_chain`,
/// `tampered_payload` or `bad_signature`.
pub fn verify_ledger_link(link: &Value, key: &[u8], expected_previous: Option<&str>) -> Value {
    let digest = link
        .get("digest")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty());
    let signature = link
        .get("signature")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty());
    let (Some(digest), Some(signature)) = (digest, signature) else {
        return json!({"ok": false, "reason": "missing_link_fields"});
    };
    let payload = link
        .get("payload")
        .map(LedgerPayload::from_value)
        .unwrap_or_default();
    if let Some(expected) = expected_previous {
        if payload.previous.as_ref().and_then(Value::as_str) != Some(expected) {
            return json!({"ok": false, "reason": "broken_chain"});
        }
    }
    if sha256_bytes(payload.json_text().as_bytes()) != digest {
        return json!({"ok": false, "reason": "tampered_payload"});
    }
    let expected = hmac_sha256_hex(key, digest.as_bytes());
    if !verify_session_token(expected.as_bytes(), signature.as_bytes()) {
        return json!({"ok": false, "reason": "bad_signature"});
    }
    json!({"ok": true})
}

/// Verify a whole chain: each link's `previous` must be the digest of the one before it.
pub fn verify_ledger_chain(links: &[Value], key: &[u8]) -> Value {
    let mut previous: Option<String> = None;
    for link in links {
        let verdict = verify_ledger_link(link, key, previous.as_deref());
        if verdict["ok"] != json!(true) {
            return json!({
                "ok": false,
                "brokenAt": link.pointer("/payload/version").cloned().unwrap_or_else(|| json!("unknown")),
                "reason": verdict["reason"],
            });
        }
        previous = link
            .get("digest")
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    json!({"ok": true, "links": links.len()})
}
