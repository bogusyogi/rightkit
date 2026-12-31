//! Every route the router mounts is in the contract (rightkit#2201).
//!
//! axum cannot list a built router's routes, so this check reads the router's own source: every
//! `.route("<path>", <method>(…)…)` call in each route crate, outside `#[cfg(test)]` items, with each method
//! of its chain. That is the list `api_router::build_router` mounts; nothing here is typed by hand.
//! A route a host option mounts with `contract: false` in `data/option-gated-routes.json` is the
//! one sanctioned exception. Path parameter names are compared as `{}`. An external router a separate crate
//! provides and `build_router` merges adds its routes through that crate's own list, which that
//! crate's test checks against its source (`rightkit_agent_engine_attention::ATTENTION_ROUTES`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const METHODS: [&str; 7] = ["get", "post", "put", "delete", "patch", "head", "options"];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("src/ is readable") {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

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

fn normalised(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut in_param = false;
    for ch in path.chars() {
        match ch {
            '{' => {
                in_param = true;
                out.push_str("{}");
            }
            '}' => in_param = false,
            _ if in_param => {}
            _ => out.push(ch),
        }
    }
    out
}

/// (METHOD, path) → the file that mounts it, for every literal `.route(` call outside test items.
fn served_routes() -> BTreeMap<(String, String), String> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    rust_files(
        Path::new(rightkit_agent_server_commands::ROUTE_SOURCE_DIR),
        &mut files,
    );
    rust_files(
        Path::new(rightkit_agent_server_session_routes::ROUTE_SOURCE_DIR),
        &mut files,
    );
    rust_files(
        Path::new(rightkit_agent_server_collaboration::ROUTE_SOURCE_DIR),
        &mut files,
    );
    rust_files(
        Path::new(rightkit_agent_server_runtime::ROUTE_SOURCE_DIR),
        &mut files,
    );
    rust_files(
        Path::new(rightkit_agent_server_extensions::ROUTE_SOURCE_DIR),
        &mut files,
    );
    rust_files(
        Path::new(rightkit_agent_server_automation::ROUTE_SOURCE_DIR),
        &mut files,
    );
    rust_files(
        Path::new(rightkit_agent_server_projects::ROUTE_SOURCE_DIR),
        &mut files,
    );
    rust_files(
        Path::new(rightkit_agent_server_access::ROUTE_SOURCE_DIR),
        &mut files,
    );
    let mut served = BTreeMap::new();
    for file in files {
        let text = without_test_items(&std::fs::read_to_string(&file).expect("source is UTF-8"));
        let mut rest = text.as_str();
        while let Some(at) = rest.find(".route(") {
            rest = &rest[at + ".route(".len()..];
            let args = rest.trim_start();
            let Some(literal) = args.strip_prefix('"') else {
                continue; // a computed path (the static web files): not an API route
            };
            let Some(close) = literal.find('"') else {
                continue;
            };
            let path = &literal[..close];
            let after = literal[close + 1..].trim_start();
            let Some(after) = after.strip_prefix(',') else {
                continue;
            };
            // The chain runs to the parenthesis that closes `.route(`.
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
            let relative = format!("src/{}", file.strip_prefix(&src).unwrap_or(&file).display());
            for method in chain_methods(&after[..end]) {
                served
                    .entry((method, normalised(path)))
                    .or_insert_with(|| relative.clone());
            }
        }
    }
    // Routers from other crates that `build_router` merges, each with its own checked list.
    for (method, path) in rightkit_agent_engine_attention::ATTENTION_ROUTES {
        served
            .entry((method.to_string(), normalised(path)))
            .or_insert_with(|| "rightkit-agent-engine-attention (ATTENTION_ROUTES)".to_string());
    }
    served
}

#[test]
fn every_served_route_is_in_the_contract() {
    let served = served_routes();
    assert!(
        served.len() > 400,
        "the scan found only {} routes; the scanner is broken",
        served.len()
    );
    let declared: std::collections::BTreeSet<(String, String)> =
        crate::api_contract::declared_endpoints()
            .iter()
            .map(|endpoint| (endpoint.method.to_string(), normalised(endpoint.path)))
            .collect();
    let unlisted: std::collections::BTreeSet<(String, String)> =
        crate::option_gated_routes::routes_outside_the_contract()
            .into_iter()
            .map(|(method, path)| (method.to_ascii_uppercase(), normalised(&path)))
            .collect();
    let missing: Vec<String> = served
        .iter()
        .filter(|(key, _)| !declared.contains(*key) && !unlisted.contains(*key))
        .map(|((method, path), file)| format!("{method} {path} ({file})"))
        .collect();
    assert!(
        missing.is_empty(),
        "{} served routes are not in the contract:\n{}",
        missing.len(),
        missing.join("\n")
    );
}

#[test]
fn the_scan_reads_method_chains_and_skips_test_items() {
    assert_eq!(
        chain_methods(" get(a).post(b).delete(c)"),
        ["GET", "POST", "DELETE"]
    );
    assert_eq!(chain_methods(" get(move || async { forget(x) })"), ["GET"]);
    assert_eq!(normalised("/a/{id}/b/{slug}"), "/a/{}/b/{}");
    let src = "keep\n#[cfg(test)]\nmod tests { fn f() { .route(\"/x\", get(h)) } }\nalso";
    assert_eq!(without_test_items(src), "keep\n\nalso");
    assert_eq!(without_test_items("a #[cfg(test)] mod t; b"), "a  b");
}
