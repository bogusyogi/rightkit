//! Port of `blueprint/src/graph/portable-identity.mjs`: compact, deterministic interchange
//! identities (`bp:scip`, `bp:domain`, `bp:symbol`, `bp:relation`) for facts whose provider
//! already resolved an exact identity. A fact with no such identity gets none.
//!
//! Node facts live in `evidence[0]` in this crate, so a node's `portableId` is written there and
//! read back at the top level by [`crate::graph::node_store_value`].

use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

use crate::graph::GraphGeneration;

/// What `attach_portable_identities` did, shaped as the legacy return value.
#[derive(Debug, Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortableIdentitySummary {
    pub schema_version: u32,
    pub attached: usize,
}

fn stable(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(stable).collect()),
        Value::Object(object) => {
            let mut keys: Vec<&String> = object.keys().collect();
            keys.sort();
            let mut sorted = Map::new();
            for key in keys {
                sorted.insert(key.clone(), stable(&object[key]));
            }
            Value::Object(sorted)
        }
        other => other.clone(),
    }
}

fn digest(prefix: &str, value: &Value) -> String {
    let body = serde_json::to_string(&stable(value)).unwrap_or_default();
    format!(
        "{prefix}:sha256:{}",
        rightkit_fs::digest::sha256_bytes(body.as_bytes())
    )
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0),
        Some(_) => true,
    }
}

/// Port of `portableSemanticIdentity` for a fact's properties (`evidence[0]` of a node). `context`
/// supplies the `packageIdentity` and `language` a fact does not carry itself.
pub fn portable_semantic_identity(
    fact: &Map<String, Value>,
    context: Option<&Map<String, Value>>,
) -> Option<String> {
    if let Some(existing) = fact.get("portableId").and_then(Value::as_str) {
        if existing.starts_with("bp:") {
            return Some(existing.to_owned());
        }
    }
    if let Some(symbol) = fact.get("symbol").and_then(Value::as_str) {
        let symbol = symbol.trim();
        if !symbol.is_empty() {
            return Some(digest("bp:scip", &json!({"symbol": symbol})));
        }
    }
    if let Some(identity) = fact.get("domainIdentity").filter(|value| value.is_object()) {
        return Some(digest("bp:domain", identity));
    }
    let pick = |key: &str| {
        let own = fact.get(key);
        if truthy(own) {
            own
        } else {
            context.and_then(|context| context.get(key))
        }
    };
    let package_identity = pick("packageIdentity");
    let language = pick("language");
    let signature = if truthy(fact.get("semanticSignature")) {
        fact.get("semanticSignature")
    } else {
        fact.get("signatureIdentity")
    };
    if truthy(package_identity) && truthy(language) && truthy(signature) {
        return Some(digest(
            "bp:symbol",
            &json!({
                "packageIdentity": package_identity,
                "language": language,
                "signature": signature,
            }),
        ));
    }
    None
}

/// Port of `attachPortableIdentities`: a `portableId` on every node that has an identity, then on
/// every edge whose two ends both have one.
pub fn attach_portable_identities(
    generation: &mut GraphGeneration,
    context: Option<&Map<String, Value>>,
) -> PortableIdentitySummary {
    let mut attached = 0;
    let mut by_node: HashMap<String, Option<String>> = HashMap::new();
    for node in &mut generation.nodes {
        let Some(object) = node.evidence.first_mut().and_then(Value::as_object_mut) else {
            by_node.entry(node.id.clone()).or_insert(None);
            continue;
        };
        let portable = portable_semantic_identity(object, context);
        if let Some(portable) = &portable {
            if object.get("portableId").and_then(Value::as_str) != Some(portable.as_str()) {
                object.insert("portableId".to_owned(), json!(portable));
                attached += 1;
            }
        }
        let known = object
            .get("portableId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        by_node.entry(node.id.clone()).or_insert(known);
    }
    for edge in &mut generation.edges {
        let Some(target) = edge.target.as_deref() else {
            continue;
        };
        let source = by_node.get(&edge.source).cloned().flatten();
        let target = by_node.get(target).cloned().flatten();
        let (Some(source), Some(target)) = (source, target) else {
            continue;
        };
        let Some(object) = edge.evidence.first_mut().and_then(Value::as_object_mut) else {
            continue;
        };
        if truthy(object.get("portableId")) {
            continue;
        }
        let relation = digest(
            "bp:relation",
            &json!({"kind": edge.kind, "source": source, "target": target}),
        );
        object.insert("portableId".to_owned(), json!(relation));
        attached += 1;
    }
    PortableIdentitySummary {
        schema_version: 1,
        attached,
    }
}

/// Port of `portableIdentityKey`: the value when it has the canonical `bp:` shape, else `None`.
pub fn portable_identity_key(value: &str) -> Option<&str> {
    let mut parts = value.splitn(4, ':');
    let (Some("bp"), Some(kind), Some("sha256"), Some(hex)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let kind_ok = matches!(kind, "scip" | "domain" | "symbol" | "relation");
    let hex_ok = hex.len() == 64
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    (kind_ok && hex_ok).then_some(value)
}
