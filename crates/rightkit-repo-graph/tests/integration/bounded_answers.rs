//! Bounded answers (Pulse#601). `status` is never refused for its size, and an `impact` answer
//! larger than the request's byte bound comes back `truncated` with a `nextCursor` that pages to the
//! end, instead of a `blueprint_oversized` error.
//!
//! The graph is built from a real scratch repository by the production operation: one `core.ts`
//! that three hundred files import and call, so `impact` on it is far larger than the bound.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use rightkit_repo_graph::api::{BlueprintApi, BlueprintRequest, BlueprintResponse};
use rightkit_repo_graph::{cli, model::Operation, native_blueprint_operation, CancellationToken};
use serde_json::{json, Value};

/// Enough importers for the impact answer to take several pages (the test asserts it outgrows one).
const IMPORTERS: usize = 80;
const PAGE_BYTES: u64 = 8_192;
const MINIMAL_BYTES: u64 = 2_048;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-bounded-{}-{name}", std::process::id()));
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
            "user.name=bounded",
            "-c",
            "user.email=bounded@example.invalid",
        ])
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn repository(root: &Path) {
    fs::write(
        root.join("core.ts"),
        "export function shared(): number {\n  return 1;\n}\n",
    )
    .expect("write core");
    for index in 0..IMPORTERS {
        fs::write(
            root.join(format!("m{index}.ts")),
            format!(
                "import {{ shared }} from \"./core\";\nexport function f{index}(): number {{\n  return shared() + {index};\n}}\n"
            ),
        )
        .expect("write importer");
    }
    git(root, &["init", "-q"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "repository"]);
}

fn ask(root: &Path, id: &str, method: Operation, input: Value) -> BlueprintResponse {
    let mut request = BlueprintRequest::new(id, method, root.to_string_lossy().into_owned());
    request.deadline_ms = 30_000;
    for (key, value) in input.as_object().expect("input object") {
        request.input[key] = value.clone();
    }
    native_blueprint_operation().dispatch(request, CancellationToken::new())
}

fn size(response: &BlueprintResponse) -> usize {
    serde_json::to_vec(response).expect("encode").len()
}

fn edge_ids(result: &Value) -> Vec<String> {
    result["edges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|edge| edge["id"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn status_is_never_refused_and_impact_pages_to_the_end() {
    if !crate::alone(concat!(
        module_path!(),
        "::status_is_never_refused_and_impact_pages_to_the_end"
    )) {
        return;
    }
    let root = scratch("repository");
    let state = scratch("state");
    repository(&root);
    assert!(rightkit_repo_graph::graph_dir::set_state_root(state));
    let built = cli::run_one_shot(
        "bounded-build",
        Operation::Build,
        root.to_string_lossy().into_owned(),
        Some(300_000),
    );
    assert!(built.ok, "build failed: {:?}", built.error);

    let tight = ask(
        &root,
        "bounded-status",
        Operation::Status,
        json!({"maxBytes": 1_536}),
    );
    assert!(tight.ok, "status was refused: {:?}", tight.error);
    let status = tight.result.as_ref().expect("status result");
    assert!(status["state"].is_string(), "state survives the bound");
    assert!(status["generationId"].is_string(), "generation survives");
    assert!(size(&tight) <= 1_536, "status is {} bytes", size(&tight));

    let whole = ask(
        &root,
        "bounded-whole",
        Operation::Impact,
        json!({
            "seed": "core.ts", "maxDepth": 1, "maxFanout": 5_000, "maxNodes": 5_000,
            "maxEdges": 5_000,
            "maxBytes": 1_048_576,
        }),
    );
    assert!(whole.ok, "unbounded impact failed: {:?}", whole.error);
    let whole_result = whole.result.as_ref().expect("whole result");
    let expected: BTreeSet<String> = edge_ids(whole_result).into_iter().collect();
    assert!(
        expected.len() >= IMPORTERS,
        "the answer must hold every importer: {}",
        expected.len()
    );
    assert!(
        size(&whole) > PAGE_BYTES as usize,
        "the whole answer must be larger than a page, or this proves nothing: {} bytes",
        size(&whole)
    );

    let mut collected = BTreeSet::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let mut input = json!({
            "seed": "core.ts", "maxDepth": 1, "maxFanout": 5_000, "maxNodes": 5_000,
            "maxEdges": 5_000,
            "maxBytes": PAGE_BYTES,
        });
        if let Some(cursor) = &cursor {
            input["cursor"] = json!(cursor);
        }
        let page = ask(&root, "bounded-page", Operation::Impact, input);
        assert!(page.ok, "page {pages} was refused: {:?}", page.error);
        assert!(
            size(&page) <= PAGE_BYTES as usize,
            "page {pages} is {} bytes",
            size(&page)
        );
        let result = page.result.as_ref().expect("page result");
        let new = edge_ids(result);
        collected.extend(new.iter().cloned());
        pages += 1;
        match result["nextCursor"].as_str() {
            Some(next) => {
                assert_eq!(result["truncated"], json!(true), "a cursor means truncated");
                assert!(!new.is_empty(), "page {pages} made no progress");
                cursor = Some(next.to_owned());
            }
            None => {
                assert_ne!(
                    result["truncated"],
                    json!(true),
                    "the last page has no cursor"
                );
                break;
            }
        }
        assert!(pages < 2_000, "paging does not end");
    }
    assert!(pages > 1, "a 8 KiB bound must need more than one page");
    assert_eq!(
        collected, expected,
        "the pages together are the whole answer"
    );

    let foreign = ask(
        &root,
        "bounded-foreign",
        Operation::Impact,
        json!({
            "seed": "m0.ts", "maxDepth": 1, "maxBytes": PAGE_BYTES,
            "cursor": cursor.unwrap_or_else(|| "bm90LWEtY3Vyc29y".to_owned()),
        }),
    );
    assert_eq!(
        foreign.error.as_ref().map(|error| error.code.as_str()),
        Some("cursor_invalid"),
        "a cursor never resumes another seed"
    );

    for method in [Operation::Impact, Operation::Expand] {
        let name = method.as_str();
        let hidden = ask(
            &root,
            "bounded-hidden",
            method,
            json!({
                "seed": "core.ts", "maxDepth": 1, "maxFanout": 5_000, "maxNodes": 5_000,
                "maxEdges": 5_000, "projection": "candidates", "maxBytes": PAGE_BYTES,
            }),
        );
        assert!(
            hidden.ok,
            "{name} candidates projection failed: {:?}",
            hidden.error
        );
        assert!(
            size(&hidden) <= PAGE_BYTES as usize,
            "{name} candidates projection is {} bytes",
            size(&hidden)
        );
        let result = hidden.result.as_ref().expect("candidates result");
        for field in ["nodes", "edges", "impact"] {
            assert!(result.get(field).is_none(), "{name} hides {field}");
        }
        assert!(
            result["nextCursor"].is_null(),
            "{name} offers no frontier cursor when the frontier is hidden"
        );
    }

    let minimal = ask(
        &root,
        "bounded-minimal",
        Operation::Impact,
        json!({
            "seed": "core.ts", "maxDepth": 1, "maxFanout": 5_000, "maxNodes": 5_000,
            "maxEdges": 5_000, "maxBytes": MINIMAL_BYTES,
        }),
    );
    if minimal.ok {
        assert!(
            size(&minimal) <= MINIMAL_BYTES as usize,
            "a minimal page is {} bytes",
            size(&minimal)
        );
        let result = minimal.result.as_ref().expect("minimal result");
        if result["nextCursor"].is_string() {
            assert!(
                !edge_ids(result).is_empty(),
                "a cursor page delivers an edge"
            );
        }
    } else {
        assert_eq!(
            minimal.error.as_ref().map(|error| error.code.as_str()),
            Some("blueprint_oversized"),
            "a page that cannot fit is refused, not cut"
        );
    }
}
