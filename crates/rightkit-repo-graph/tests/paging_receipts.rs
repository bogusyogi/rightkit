//! Paging loses nothing when the receipts on a page outgrow their reserve (heardright#349). After
//! a build every importer is edited, so each answer carries long stale-path receipts; the pages of
//! a small byte bound must still hold, in order, exactly what a large bound holds.
//!
//! Only the public operation is used, on a real scratch repository.

use std::fs;
use std::path::{Path, PathBuf};

use rightkit_repo_graph::api::{BlueprintApi, BlueprintRequest, BlueprintResponse};
use rightkit_repo_graph::{cli, model::Operation, native_blueprint_operation, CancellationToken};
use serde_json::{json, Value};

const IMPORTERS: usize = 60;
const PAGE_BYTES: u64 = 8_192;
const LARGE_BYTES: u64 = 262_144;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-receipts-{}-{name}", std::process::id()));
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
            "user.name=receipts",
            "-c",
            "user.email=receipts@example.invalid",
        ])
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

/// Long file names make every cited path a large receipt entry.
fn importer(root: &Path, index: usize) -> PathBuf {
    root.join(format!("importer_{index:03}_{}.ts", "x".repeat(90)))
}

fn repository(root: &Path) {
    fs::write(
        root.join("core.ts"),
        "export function shared(): number {\n  return 1;\n}\n",
    )
    .expect("write core");
    for index in 0..IMPORTERS {
        fs::write(
            importer(root, index),
            format!(
                "import {{ shared }} from \"./core\";\nexport function caller{index:03}(): number {{\n  return shared() + {index};\n}}\n"
            ),
        )
        .expect("write importer");
    }
    git(root, &["init", "-q"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "repository"]);
}

fn ask(root: &Path, method: Operation, input: &Value) -> BlueprintResponse {
    let mut request =
        BlueprintRequest::new("receipts", method, root.to_string_lossy().into_owned());
    request.deadline_ms = 30_000;
    for (key, value) in input.as_object().expect("input object") {
        request.input[key] = value.clone();
    }
    native_blueprint_operation().dispatch(request, CancellationToken::new())
}

/// Every id of `list` over all pages, in order. The walk ends only on a page without a cursor.
fn walk(root: &Path, method: Operation, input: &Value, list: &str, max_bytes: u64) -> Vec<String> {
    let mut input = input.clone();
    input["maxBytes"] = json!(max_bytes);
    let mut ids = Vec::new();
    for _ in 0..1_000 {
        let response = ask(root, method, &input);
        assert!(response.ok, "page refused: {:?}", response.error);
        let size = serde_json::to_vec(&response).expect("encode").len();
        assert!(size <= max_bytes as usize, "page of {size} bytes");
        let result = response.result.as_ref().expect("result");
        ids.extend(
            result[list]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| item["id"].as_str().map(str::to_owned)),
        );
        match result["nextCursor"].as_str() {
            Some(cursor) => input["cursor"] = json!(cursor),
            None => return ids,
        }
    }
    panic!("paging does not end");
}

#[test]
fn receipts_over_their_reserve_lose_no_search_candidate_or_impact_edge() {
    let root = scratch("repository");
    let state = scratch("state");
    repository(&root);
    assert!(rightkit_repo_graph::graph_dir::set_state_root(state));
    let built = cli::run_one_shot(
        "receipts-build",
        Operation::Build,
        root.to_string_lossy().into_owned(),
        Some(300_000),
    );
    assert!(built.ok, "build failed: {:?}", built.error);
    for index in 0..IMPORTERS {
        let path = importer(&root, index);
        let mut source = fs::read_to_string(&path).expect("read importer");
        source.push_str("// edited after the build\n");
        fs::write(path, source).expect("edit importer");
    }

    let cases = [
        (
            Operation::Search,
            json!({"query": "caller", "overlay": false}),
            "candidates",
        ),
        (
            Operation::Impact,
            json!({
                "seed": "core.ts", "maxDepth": 1, "maxFanout": 5_000, "maxNodes": 5_000,
                "maxEdges": 5_000,
            }),
            "edges",
        ),
    ];
    for (method, input, list) in cases {
        let whole = walk(&root, method, &input, list, LARGE_BYTES);
        assert!(whole.len() >= IMPORTERS, "{list}: {} found", whole.len());
        let paged = walk(&root, method, &input, list, PAGE_BYTES);
        assert_eq!(paged, whole, "{list}: every item once, in order");
    }
}
