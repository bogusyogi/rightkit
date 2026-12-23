//! Search ranking (rightkit#2170 gap table, "Ranking in budget"; Aider's personalized PageRank).
//!
//! The graph is built from a real scratch repository by the production operation: one
//! `handler_zcore.ts` that forty files import and call, so it is last in graph order, and forty
//! leaf files that match the query just as well. A search for `handler` must put the central file
//! first, keep it under a small byte bound, and page the same ranked order whatever the page size.

use std::fs;
use std::path::{Path, PathBuf};

use rightkit_repo_graph::api::{BlueprintApi, BlueprintRequest, BlueprintResponse};
use rightkit_repo_graph::{cli, model::Operation, native_blueprint_operation, CancellationToken};
use serde_json::{json, Value};

const LEAVES: usize = 40;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-ranking-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "user.name=ranking",
            "-c",
            "user.email=ranking@example.invalid",
        ])
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn repository(root: &Path) {
    fs::write(
        root.join("handler_zcore.ts"),
        "export function handlerShared(): number {\n  return 1;\n}\n",
    )
    .expect("write core");
    for index in 0..LEAVES {
        fs::write(
            root.join(format!("handler_{index:03}.ts")),
            format!(
                "import {{ handlerShared }} from \"./handler_zcore\";\nexport function handle{index:03}(): number {{\n  return handlerShared() + {index};\n}}\n"
            ),
        )
        .expect("write leaf");
    }
    git(root, &["init", "-q"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "repository"]);
}

fn ask(root: &Path, id: &str, input: Value) -> BlueprintResponse {
    let mut request =
        BlueprintRequest::new(id, Operation::Search, root.to_string_lossy().into_owned());
    request.deadline_ms = 30_000;
    for (key, value) in input.as_object().expect("input object") {
        request.input[key] = value.clone();
    }
    native_blueprint_operation().dispatch(request, CancellationToken::new())
}

fn page_through(root: &Path, input: Value) -> (Vec<Value>, usize) {
    let mut seen: Vec<Value> = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let mut request = input.clone();
        if let Some(cursor) = &cursor {
            request["cursor"] = json!(cursor);
        }
        let response = ask(root, "ranking-page", request);
        assert!(response.ok, "page {pages} refused: {:?}", response.error);
        let result = response.result.expect("page result");
        assert_eq!(result["ranking"], json!("personalized_pagerank"));
        let candidates = result["candidates"].as_array().expect("candidates");
        seen.extend(candidates.iter().cloned());
        pages += 1;
        match result["nextCursor"].as_str() {
            Some(next) => {
                assert!(!candidates.is_empty(), "page {pages} made no progress");
                cursor = Some(next.to_owned());
            }
            None => break,
        }
        assert!(pages < 500, "paging does not end");
    }
    (seen, pages)
}

fn ids(candidates: &[Value]) -> Vec<String> {
    candidates
        .iter()
        .filter_map(|candidate| candidate["id"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn a_central_file_outranks_leaves_and_survives_a_small_byte_bound() {
    let root = scratch("repository");
    let state = scratch("state");
    repository(&root);
    assert!(rightkit_repo_graph::graph_dir::set_state_root(state));
    let built = cli::run_one_shot(
        "ranking-build",
        Operation::Build,
        root.to_string_lossy().into_owned(),
        None,
    );
    assert!(built.ok, "build failed: {:?}", built.error);

    let tight = ask(
        &root,
        "ranking-tight",
        json!({"query": "handler", "limit": 1, "maxBytes": 1_048_576}),
    );
    assert!(tight.ok, "search refused: {:?}", tight.error);
    let result = tight.result.expect("search result");
    assert_eq!(result["ranking"], json!("personalized_pagerank"));
    let first = &result["candidates"][0];
    assert!(
        first["path"]
            .as_str()
            .is_some_and(|path| path.ends_with("handler_zcore.ts")),
        "the central file must be the single kept candidate, got {first}"
    );
    assert!(
        result["nextCursor"].is_string(),
        "the leaves are left to later pages"
    );

    let (whole, whole_pages) = page_through(
        &root,
        json!({"query": "handler", "limit": 7, "maxBytes": 1_048_576}),
    );
    assert!(whole_pages > 1, "a limit of seven needs several pages");
    let (bounded, bounded_pages) = page_through(
        &root,
        json!({"query": "handler", "limit": 1000, "maxBytes": 6_000}),
    );
    assert!(bounded_pages > 1, "a 6 KB bound needs several pages");
    assert_eq!(
        ids(&whole),
        ids(&bounded),
        "the ranked order does not depend on the page size"
    );
    let unique: std::collections::BTreeSet<String> = ids(&whole).into_iter().collect();
    assert_eq!(unique.len(), whole.len(), "no candidate appears twice");
    assert!(
        whole.len() > 2 * LEAVES,
        "every leaf file and function is paged: {}",
        whole.len()
    );
    stale_overlay_pages_lose_and_repeat_nothing(&root, &whole);
}

fn stale_overlay_pages_lose_and_repeat_nothing(root: &Path, whole: &[Value]) {
    fs::write(
        root.join("handler_000.ts"),
        "import { handlerShared } from \"./handler_zcore\";\nexport function handle000(): number {\n  return handlerShared() + 1000;\n}\n",
    )
    .expect("dirty a leaf after the build");
    let probe = ask(
        root,
        "ranking-stale-probe",
        json!({"query": "handler", "limit": 1, "maxBytes": 1_048_576}),
    );
    assert!(probe.ok, "probe refused: {:?}", probe.error);
    let probe = probe.result.expect("probe result");
    assert!(
        probe["overlay"].is_object(),
        "the dirtied worktree must attach a live overlay"
    );
    let largest = whole
        .iter()
        .map(|candidate| serde_json::to_vec(candidate).expect("candidate").len() + 1)
        .max()
        .expect("candidates");
    let candidate_bytes = serde_json::to_vec(&probe["candidates"][0])
        .expect("candidate")
        .len();
    let envelope = serde_json::to_vec(&probe).expect("probe").len() - candidate_bytes;
    let bound = envelope + 512 + 3 * largest;

    let mut seen: Vec<Value> = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let mut request = json!({"query": "handler", "limit": 1000, "maxBytes": bound});
        if let Some(cursor) = &cursor {
            request["cursor"] = json!(cursor);
        }
        let response = ask(root, "ranking-stale-page", request);
        assert!(response.ok, "page {pages} refused: {:?}", response.error);
        let result = response.result.expect("page result");
        assert!(
            result["overlay"].is_object(),
            "page {pages} lost its overlay"
        );
        assert!(
            serde_json::to_vec(&result).expect("page").len() <= bound,
            "page {pages} exceeds the byte bound"
        );
        assert!(
            result["omissions"]
                .as_array()
                .is_some_and(|omissions| omissions.iter().all(|omission| {
                    omission["reason"] != json!("candidate_byte_ceiling")
                        && omission["reason"] != json!("byte_bound_too_small")
                })),
            "page {pages} skipped a candidate: {}",
            result["omissions"]
        );
        let candidates = result["candidates"].as_array().expect("candidates");
        seen.extend(candidates.iter().cloned());
        pages += 1;
        match result["nextCursor"].as_str() {
            Some(next) => {
                assert!(!candidates.is_empty(), "page {pages} made no progress");
                cursor = Some(next.to_owned());
            }
            None => break,
        }
        assert!(pages < 500, "paging does not end");
    }
    assert!(pages > 1, "a tight bound needs several pages");
    let unique: std::collections::BTreeSet<String> = ids(&seen).into_iter().collect();
    assert_eq!(unique.len(), seen.len(), "no candidate appears twice");
    assert_eq!(
        ids(whole),
        ids(&seen),
        "the stale pages carry every match once, in ranked order"
    );

    let mut unfit = 0;
    // A bound no candidate fits still ends: each page passes a candidate, or there is no cursor.
    for bound in [
        envelope / 2,
        envelope,
        envelope + largest / 2,
        envelope + largest,
    ] {
        let mut cursor: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut request = json!({"query": "handler", "limit": 1000, "maxBytes": bound});
            if let Some(cursor) = &cursor {
                request["cursor"] = json!(cursor);
            }
            let response = ask(root, "ranking-tiny-page", request);
            if !response.ok {
                break;
            }
            let result = response.result.expect("tiny page result");
            pages += 1;
            unfit += result["omissions"]
                .as_array()
                .expect("omissions")
                .iter()
                .filter(|omission| {
                    omission["reason"] == json!("candidate_byte_ceiling")
                        || omission["reason"] == json!("byte_bound_too_small")
                })
                .count();
            let next = result["nextCursor"].as_str().map(str::to_owned);
            assert!(
                next.is_none() || next != cursor,
                "a {bound}-byte bound gives the same page again"
            );
            assert!(
                pages <= whole.len() + 1,
                "a {bound}-byte bound does not end"
            );
            let Some(next) = next else { break };
            cursor = Some(next);
        }
    }
    assert!(unfit > 0, "no bound was too small for a match");
}
