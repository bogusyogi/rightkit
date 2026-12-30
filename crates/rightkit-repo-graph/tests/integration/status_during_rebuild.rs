//! Status answers while a rebuild runs (rightkit#2017, Pulse#790) and a large tree builds in bounded
//! batches (Pulse#635).
//!
//! A scratch repository of more than `BATCHED_BUILD_MIN_FILES` files is built by the production
//! operation on one thread while another asks for status again and again. The middle status answers
//! inside the interactive deadline, none waits for the build, at least one reports `building` from
//! the store, a search asked then is refused rather than answered from the build's empty seed, and
//! the finished build is a complete, fresh generation of every file.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rightkit_repo_graph::api::{BlueprintApi, BlueprintRequest};
use rightkit_repo_graph::{model::Operation, native_blueprint_operation, CancellationToken};
use serde_json::{json, Value};

const FILES: usize = 4_200;
/// The interactive deadline, held by the middle answer: one slow answer on a busy machine is load.
const ANSWER_WITHIN: Duration = Duration::from_millis(2_000);
/// Held by every answer: one that waited for the build takes longer than this.
const NEVER_LONGER_THAN: Duration = Duration::from_millis(8_000);

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-rebuild-{}-{name}", std::process::id()));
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
            "user.name=rebuild",
            "-c",
            "user.email=rebuild@example.invalid",
        ])
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn repository(root: &Path) {
    for index in 0..FILES {
        let folder = root.join(format!("pkg{}", index % 40));
        fs::create_dir_all(&folder).expect("folder");
        let previous = index.saturating_sub(1);
        fs::write(
            folder.join(format!("m{index}.ts")),
            format!(
                "import {{ f{previous} }} from \"../pkg{}/m{previous}\";\nexport function f{index}(): number {{\n  return {index};\n}}\n",
                previous % 40
            ),
        )
        .expect("write module");
    }
    git(root, &["init", "-q"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "repository"]);
}

fn request(root: &Path, id: &str, method: Operation, deadline_ms: u64) -> BlueprintRequest {
    let mut request = BlueprintRequest::new(id, method, root.to_string_lossy().into_owned());
    request.deadline_ms = deadline_ms;
    request
}

#[test]
fn status_answers_building_while_a_large_tree_builds_in_batches() {
    if !crate::alone(concat!(
        module_path!(),
        "::status_answers_building_while_a_large_tree_builds_in_batches"
    )) {
        return;
    }
    let root = scratch("repository");
    let state = scratch("state");
    repository(&root);
    assert!(rightkit_repo_graph::graph_dir::set_state_root(state));

    let finished = Arc::new(AtomicBool::new(false));
    let builder = {
        let root = root.clone();
        let finished = Arc::clone(&finished);
        std::thread::spawn(move || {
            let response = native_blueprint_operation().dispatch(
                request(&root, "rebuild-build", Operation::Build, 300_000),
                CancellationToken::new(),
            );
            finished.store(true, Ordering::Release);
            response
        })
    };

    let mut answers = Vec::new();
    let mut building = 0usize;
    let mut seed_refused = 0usize;
    while !finished.load(Ordering::Acquire) {
        let started = Instant::now();
        let response = native_blueprint_operation().dispatch(
            request(&root, "rebuild-status", Operation::Status, 8_000),
            CancellationToken::new(),
        );
        let took = started.elapsed();
        assert!(response.ok, "status was refused: {:?}", response.error);
        assert!(
            took <= NEVER_LONGER_THAN,
            "status took {took:?} while the build ran"
        );
        let state = response
            .result
            .as_ref()
            .and_then(|result| result["state"].as_str())
            .unwrap_or("")
            .to_owned();
        assert!(!state.is_empty(), "status names a state");
        if state == "building" {
            building += 1;
            // A long deadline: the build can publish between the status read and this search, and
            // a search of the whole graph may then outlast an interactive one.
            let mut search = request(&root, "rebuild-search", Operation::Search, 30_000);
            search.input["query"] = json!("f1");
            let asked_at = Instant::now();
            let searched = native_blueprint_operation().dispatch(search, CancellationToken::new());
            let search_took = asked_at.elapsed();
            if let Some(error) = searched.error.as_ref() {
                assert_eq!(
                    error.code, "blueprint_construction_in_progress",
                    "a search during the build failed otherwise: {error:?}"
                );
                assert!(
                    search_took <= NEVER_LONGER_THAN,
                    "the refusal took {search_took:?}: the search waited for the build"
                );
                seed_refused += 1;
            } else {
                assert!(
                    finished.load(Ordering::Acquire)
                        || searched.result.as_ref().is_some_and(|result| {
                            result["sourceObservation"]["statusDigest"]
                                != json!("batched-build-in-progress")
                        }),
                    "a search answered from the build's empty seed"
                );
            }
        }
        answers.push(took);
        std::thread::sleep(Duration::from_millis(50));
    }
    let built = builder.join().expect("build thread");
    assert!(built.ok, "build failed: {:?}", built.error);
    let result = built.result.expect("build result");
    assert_eq!(
        result["buildMode"],
        json!("batched"),
        "a large tree builds in batches"
    );
    assert_eq!(result["state"], json!("fresh"));
    assert_eq!(result["complete"], json!(true));
    assert_eq!(result["counts"]["files"], json!(FILES));
    let asked = answers.len();
    assert!(asked > 0, "status was asked while the build ran");
    answers.sort();
    let middle = answers[asked / 2];
    assert!(
        middle <= ANSWER_WITHIN,
        "the middle status took {middle:?} while the build ran"
    );
    assert!(
        building > 0,
        "no status read `building` from the store in {asked} answers"
    );
    assert!(
        seed_refused > 0,
        "no search was refused while the build's seed was published"
    );

    let after = native_blueprint_operation().dispatch(
        request(&root, "rebuild-after", Operation::Status, 30_000),
        CancellationToken::new(),
    );
    let after: Value = after.result.expect("status after the build");
    assert_eq!(after["state"], json!("fresh"));

    let whole = rightkit_repo_graph::graph::build_generation_with_cancellation(
        &root,
        &rightkit_repo_graph::graph::GraphOptions::default(),
        &CancellationToken::new(),
    )
    .expect("whole-graph build of the same tree");
    let connection = rightkit_repo_graph::store::open_store_read_only(
        &rightkit_repo_graph::graph_dir::graph_db_path(&root),
    )
    .expect("open the batched store");
    let column = |sql: &str| -> std::collections::BTreeSet<String> {
        let mut statement = connection.prepare(sql).expect("prepare");
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .expect("query");
        rows.map(|row| row.expect("row")).collect()
    };
    let node_ids = |keep: &dyn Fn(&str) -> bool| -> std::collections::BTreeSet<String> {
        whole
            .nodes
            .iter()
            .filter(|node| keep(node.kind.as_str()))
            .map(|node| node.id.clone())
            .collect()
    };
    let whole_symbols = node_ids(&|kind| kind != "file" && kind != "comment");
    let whole_file_nodes = node_ids(&|kind| kind == "file");
    let whole_annotations = node_ids(&|kind| kind == "comment");
    let whole_edges: std::collections::BTreeSet<String> =
        whole.edges.iter().map(|edge| edge.id.clone()).collect();
    let whole_files: std::collections::BTreeSet<String> =
        whole.files.iter().map(|file| file.path.clone()).collect();
    assert_eq!(
        column("SELECT id FROM symbols"),
        whole_symbols,
        "the batched build has different symbols from the whole-graph build"
    );
    assert_eq!(
        column("SELECT node_id FROM files"),
        whole_file_nodes,
        "the batched build has different file nodes from the whole-graph build"
    );
    assert_eq!(
        column("SELECT id FROM annotation_nodes"),
        whole_annotations,
        "the batched build has different annotation nodes from the whole-graph build"
    );
    assert_eq!(
        column("SELECT id FROM edges"),
        whole_edges,
        "the batched build has different edges from the whole-graph build"
    );
    assert_eq!(
        column("SELECT path FROM files"),
        whole_files,
        "the batched build has different files from the whole-graph build"
    );
}
