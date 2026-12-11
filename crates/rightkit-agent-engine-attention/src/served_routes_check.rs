//! `ATTENTION_ROUTES` is the list of routes `attention_routes` mounts (rightkit#2201, proposal 111).
//!
//! This test reads the router's own `.route("<path>", <method>(…)…)` calls in `src/server.rs`,
//! outside `#[cfg(test)]` items, with each method of the chain, and fails when they and
//! `ATTENTION_ROUTES` differ. The scanner is the one agent-server's served-routes check uses
//! (`rightkit-agent-server/src/api_contract/served_routes_check.rs`).

use std::collections::BTreeSet;

const METHODS: [&str; 7] = ["get", "post", "put", "delete", "patch", "head", "options"];

/// The source with every `#[cfg(test)]` item removed: a `mod x;` up to its `;`, a block item up
/// to the brace that closes it.
fn without_test_items(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(at) = rest.find("#[cfg(test)]") {
        out.push_str(&rest[..at]);
        let item = &rest[at..];
        let brace = item.find('{');
        let semi = item.find(';');
        let end = match (brace, semi) {
            (Some(b), Some(s)) if s < b => s + 1,
            (None, Some(s)) => s + 1,
            (Some(b), _) => {
                let mut depth = 0usize;
                let mut close = item.len();
                for (offset, ch) in item[b..].char_indices() {
                    match ch {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                close = b + offset + 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                close
            }
            (None, None) => item.len(),
        };
        rest = &item[end..];
    }
    out.push_str(rest);
    out
}

/// The methods named at the top level of a route's method chain: `get(a).post(b)` gives GET and
/// POST; a `get(` inside a handler expression is not counted.
fn chain_methods(chain: &str) -> Vec<String> {
    let bytes = chain.as_bytes();
    let mut depth = 0usize;
    let mut found = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ if depth == 0 => {
                let boundary =
                    i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                if boundary {
                    if let Some(method) = METHODS
                        .iter()
                        .find(|m| bytes[i..].starts_with(format!("{m}(").as_bytes()))
                    {
                        found.push(method.to_ascii_uppercase());
                        i += method.len();
                        continue;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    found
}

/// (METHOD, path) for every literal `.route(` call in `text`.
fn routes_in(text: &str) -> BTreeSet<(String, String)> {
    let text = without_test_items(text);
    let mut found = BTreeSet::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find(".route(") {
        rest = &rest[at + ".route(".len()..];
        let Some(literal) = rest.trim_start().strip_prefix('"') else {
            continue;
        };
        let Some(close) = literal.find('"') else {
            continue;
        };
        let path = &literal[..close];
        let Some(after) = literal[close + 1..].trim_start().strip_prefix(',') else {
            continue;
        };
        let mut depth = 1usize;
        let mut end = after.len();
        for (offset, ch) in after.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = offset;
                        break;
                    }
                }
                _ => {}
            }
        }
        for method in chain_methods(&after[..end]) {
            found.insert((method, path.to_string()));
        }
    }
    found
}

#[test]
fn attention_routes_lists_every_route_the_router_mounts() {
    let server = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/server.rs");
    let mounted = routes_in(&std::fs::read_to_string(server).expect("src/server.rs is readable"));
    assert!(
        mounted.len() >= 9,
        "the scan found only {} routes",
        mounted.len()
    );
    let listed: BTreeSet<(String, String)> = crate::ATTENTION_ROUTES
        .iter()
        .map(|(method, path)| (method.to_string(), path.to_string()))
        .collect();
    assert_eq!(
        listed.len(),
        crate::ATTENTION_ROUTES.len(),
        "ATTENTION_ROUTES lists a route twice"
    );
    let unlisted: Vec<_> = mounted.difference(&listed).collect();
    let unmounted: Vec<_> = listed.difference(&mounted).collect();
    assert!(
        unlisted.is_empty() && unmounted.is_empty(),
        "mounted but not in ATTENTION_ROUTES: {unlisted:?}; in ATTENTION_ROUTES but not mounted: {unmounted:?}"
    );
}

#[test]
fn the_scan_reads_method_chains() {
    let text = ".route(\"/a\", get(h).patch(k))\n#[cfg(test)]\nmod t { .route(\"/b\", get(x)) }";
    let found = routes_in(text);
    assert_eq!(
        found.into_iter().collect::<Vec<_>>(),
        [
            ("GET".to_string(), "/a".to_string()),
            ("PATCH".to_string(), "/a".to_string())
        ]
    );
}
