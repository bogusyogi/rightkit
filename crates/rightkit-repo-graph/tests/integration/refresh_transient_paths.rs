//! A watcher event for a path the graph never held and the disk no longer has (an editor or
//! atomic-save temp file that came and went, such as `sed -i`'s `sedAbC123`) is not a failed
//! refresh and not a rebuild: it changes nothing, so the stored generation stays current and keeps
//! its id. Before this, a delete of a path absent from the stored graph answered
//! `blueprint_incremental_unsupported` and a modify of a vanished path answered
//! `source path is absent`, so a burst of temp files left the graph stale (Dell evidence:
//! 28 of 81 constructions started by `sed -i` temp files).
//!
//! The graph's state root is set once per process, so every test here shares one root and keeps its
//! own repository.

use std::fs;
use std::path::{Path, PathBuf};

use rightkit_repo_graph::{
    cli, graph_dir, migrations, model::Operation, native_blueprint_operation, BlueprintApi,
    BlueprintRequest, CancellationToken,
};
use serde_json::{json, Value};

fn write(root: &Path, path: &str, text: &str) {
    let target = root.join(path);
    fs::create_dir_all(target.parent().expect("parent")).expect("create directory");
    fs::write(target, text).expect("write file");
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=rk", "-c", "user.email=rk@example.invalid"])
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-transient-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn use_shared_state() {
    static STATE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let state = STATE.get_or_init(|| scratch("state")).clone();
    assert!(graph_dir::set_state_root(state));
}

fn refresh(root: &Path, kind: &str, paths: &[&str]) -> Value {
    let mut request = BlueprintRequest::new(
        "transient-refresh",
        Operation::Refresh,
        root.to_string_lossy(),
    );
    request.deadline_ms = 30_000;
    request.input = json!({
        "repoRoot": root.to_string_lossy(),
        "eventKind": kind,
        "paths": paths,
        "sourceClock": 1,
    });
    let response = native_blueprint_operation().dispatch(request, CancellationToken::new());
    assert!(
        response.ok,
        "{kind} {paths:?} was refused: {:?}",
        response.error
    );
    response.result.expect("refresh result")
}

#[test]
fn a_vanished_untracked_path_leaves_the_generation_current() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_vanished_untracked_path_leaves_the_generation_current"
    )) {
        return;
    }
    use_shared_state();
    let root = scratch("repo");
    write(&root, "src/a.rs", "pub fn alpha() {}\n");
    write(&root, "src/b.rs", "pub fn beta() { crate::a::alpha(); }\n");
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "fixture"]);
    let built = cli::run_one_shot(
        "transient-build",
        Operation::Build,
        root.to_string_lossy(),
        Some(60_000),
    );
    assert!(built.ok, "build failed: {:?}", built.error);
    let generation = built
        .result
        .as_ref()
        .and_then(|result| result["generationId"].as_str())
        .map(str::to_owned)
        .expect("built generation");

    let deleted = refresh(&root, "delete", &["sedAbC123"]);
    assert_eq!(deleted["refreshMode"], "incremental_noop");
    assert_eq!(deleted["generationId"], generation.as_str());

    let modified = refresh(&root, "modify", &["src/a.rs.tmp.4242.9f3c", "sedQ1w2E3"]);
    assert_eq!(modified["refreshMode"], "incremental_noop");
    assert_eq!(modified["generationId"], generation.as_str());

    let mixed = refresh(&root, "delete", &["sedZz9Yy8", "src/b.rs.swp"]);
    assert_eq!(mixed["refreshMode"], "incremental_noop");
    assert_eq!(mixed["generationId"], generation.as_str());

    fs::remove_file(root.join("src/b.rs")).expect("remove tracked file");
    let real = refresh(&root, "delete", &["src/b.rs", "sedGhost77"]);
    assert_ne!(real["refreshMode"], "incremental_noop");
    assert_ne!(real["generationId"], generation.as_str());
}

#[test]
fn a_deleted_folder_removes_every_stored_file_beneath_it_like_a_full_build() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_deleted_folder_removes_every_stored_file_beneath_it_like_a_full_build"
    )) {
        return;
    }
    use_shared_state();
    let root = scratch("repo-folder");
    write(&root, "src/a.rs", "pub fn alpha() {}\n");
    write(&root, "gone/x.rs", "pub fn ex() {}\n");
    write(&root, "gone/deep/y.rs", "pub fn why() {}\n");
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "fixture"]);
    let built = cli::run_one_shot(
        "folder-build",
        Operation::Build,
        root.to_string_lossy(),
        Some(60_000),
    );
    assert!(built.ok, "build failed: {:?}", built.error);

    fs::remove_dir_all(root.join("gone")).expect("remove folder");
    let refreshed = refresh(&root, "delete", &["gone"]);
    assert_ne!(refreshed["refreshMode"], "incremental_noop");

    let twin = scratch("repo-folder-twin");
    write(&twin, "src/a.rs", "pub fn alpha() {}\n");
    git(&twin, &["init", "-q"]);
    git(&twin, &["add", "-A"]);
    git(&twin, &["commit", "-q", "-m", "fixture"]);
    let full = cli::run_one_shot(
        "folder-twin-build",
        Operation::Build,
        twin.to_string_lossy(),
        Some(60_000),
    );
    assert!(full.ok, "twin build failed: {:?}", full.error);
    let full_counts = full.result.expect("build result")["counts"].clone();
    assert_eq!(refreshed["counts"]["files"], full_counts["files"]);
    assert_eq!(refreshed["counts"]["nodes"], full_counts["nodes"]);
    assert_eq!(refreshed["counts"]["edges"], full_counts["edges"]);
}

const TS_BEFORE: &str = "export class Base {\n  run(): number { return 1; }\n}\nexport class Child extends Base {\n  run(): number { return 2; }\n}\n";
const TS_AFTER: &str = "export class Base {\n  run(): number { return 1; }\n  extra(): number { return 3; }\n}\nexport class Child extends Base {\n  run(): number { return 2; }\n}\n";
const JAVA_BEFORE: &str =
    "class Animal {\n  void speak() {}\n}\nclass Dog extends Animal {\n  void speak() {}\n}\n";
const JAVA_AFTER: &str = "class Animal {\n  void speak() {}\n  void sleep() {}\n}\nclass Dog extends Animal {\n  void speak() {}\n}\n";

fn fixture(root: &Path, ts: &str, java: &str) {
    write(root, "src/shapes.ts", ts);
    write(root, "src/Animal.java", java);
    write(root, "src/other.rs", "pub fn other() {}\n");
    git(root, &["init", "-q"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "fixture"]);
}

fn symbol_evidence(root: &Path) -> Vec<String> {
    let connection = rightkit_db::rusqlite::Connection::open_with_flags(
        graph_dir::graph_db_path(root),
        rightkit_db::rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open store read-only");
    let marker = root.to_string_lossy().replace('\\', "/");
    let mut statement = connection
        .prepare("SELECT id, kind, name, qualified_name, path, labels, evidence FROM symbols ORDER BY id")
        .expect("prepare symbols");
    let rows = statement
        .query_map([], |row| {
            let evidence: String = row.get(6)?;
            let evidence = serde_json::from_str::<Value>(&evidence)
                .map(|value| value.to_string())
                .unwrap_or(evidence);
            Ok(format!(
                "{}|{}|{}|{}|{}|{}|{evidence}",
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })
        .expect("query symbols");
    rows.map(|row| row.expect("symbol row").replace(&marker, ""))
        .collect()
}

#[test]
fn a_refreshed_file_keeps_the_symbol_enrichment_a_full_build_gives_it() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_refreshed_file_keeps_the_symbol_enrichment_a_full_build_gives_it"
    )) {
        return;
    }
    use_shared_state();
    let live = scratch("repo-enrich-live");
    fixture(&live, TS_BEFORE, JAVA_BEFORE);
    let built = cli::run_one_shot(
        "enrich-build",
        Operation::Build,
        live.to_string_lossy(),
        Some(60_000),
    );
    assert!(built.ok, "build failed: {:?}", built.error);
    write(&live, "src/shapes.ts", TS_AFTER);
    write(&live, "src/Animal.java", JAVA_AFTER);
    let refreshed = refresh(&live, "modify", &["src/shapes.ts", "src/Animal.java"]);
    assert!(
        refreshed["refreshMode"]
            .as_str()
            .is_some_and(|mode| mode.starts_with("incremental")),
        "the refresh did not take the incremental path: {refreshed}"
    );

    let twin = scratch("repo-enrich-twin");
    fixture(&twin, TS_AFTER, JAVA_AFTER);
    let full = cli::run_one_shot(
        "enrich-twin-build",
        Operation::Build,
        twin.to_string_lossy(),
        Some(60_000),
    );
    assert!(full.ok, "twin build failed: {:?}", full.error);

    let from_build = symbol_evidence(&twin);
    assert!(
        from_build
            .iter()
            .any(|row| row.contains("declaringType") || row.contains("parentSymbol")),
        "the fixture gives no symbol the enrichment, so this test would prove nothing: {from_build:?}"
    );
    assert_eq!(symbol_evidence(&live), from_build);
}

const GENERATED_DOC: &str = "<!-- generated by blueprint -->\nfirst\n";
const GENERATED_DOC_EDITED: &str = "<!-- generated by blueprint -->\nsecond\n";

fn sealed_fixture(root: &Path, a: &str, doc: &str, with_b: bool) {
    write(root, "src/a.rs", a);
    if with_b {
        write(root, "src/b.rs", "pub fn beta() { crate::a::alpha(); }\n");
    }
    write(root, "docs/generated.md", doc);
    write(root, "package.json", "{\"name\":\"fixture\"}\n");
    git(root, &["init", "-q"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "fixture"]);
}

#[test]
fn a_one_file_refresh_seals_the_source_hash_a_full_build_gives() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_one_file_refresh_seals_the_source_hash_a_full_build_gives"
    )) {
        return;
    }
    use_shared_state();
    let live = scratch("repo-sealed-live");
    sealed_fixture(&live, "pub fn alpha() {}\n", GENERATED_DOC, true);
    let built = cli::run_one_shot(
        "sealed-build",
        Operation::Build,
        live.to_string_lossy(),
        Some(60_000),
    );
    assert!(built.ok, "build failed: {:?}", built.error);
    let built_hash = built.result.expect("build result")["sourceHash"]
        .as_str()
        .expect("build source hash")
        .to_owned();
    assert!(built_hash.starts_with("agg1:"), "{built_hash}");

    write(&live, "docs/generated.md", GENERATED_DOC_EDITED);
    let generated = refresh(&live, "modify", &["docs/generated.md"]);
    assert_eq!(
        generated["sourceHash"],
        built_hash.as_str(),
        "a generated document is not part of the source identity"
    );

    write(&live, "src/a.rs", "pub fn alpha() {}\npub fn gamma() {}\n");
    let edited = refresh(&live, "modify", &["src/a.rs"]);
    assert_ne!(edited["sourceHash"], built_hash.as_str());

    fs::remove_file(live.join("src/b.rs")).expect("remove file");
    let deleted = refresh(&live, "delete", &["src/b.rs"]);

    let twin = scratch("repo-sealed-twin");
    sealed_fixture(
        &twin,
        "pub fn alpha() {}\npub fn gamma() {}\n",
        GENERATED_DOC_EDITED,
        false,
    );
    let full = cli::run_one_shot(
        "sealed-twin-build",
        Operation::Build,
        twin.to_string_lossy(),
        Some(60_000),
    );
    assert!(full.ok, "twin build failed: {:?}", full.error);
    assert_eq!(
        deleted["sourceHash"],
        full.result.expect("twin result")["sourceHash"],
        "a refresh must seal the identity a full build of the same files seals"
    );
}

#[test]
fn the_call_edge_filter_and_the_config_lookup_are_index_lookups() {
    if !crate::alone(concat!(
        module_path!(),
        "::the_call_edge_filter_and_the_config_lookup_are_index_lookups"
    )) {
        return;
    }
    use_shared_state();
    let root = scratch("repo-plan");
    sealed_fixture(&root, "pub fn alpha() {}\n", GENERATED_DOC, true);
    let built = cli::run_one_shot(
        "plan-build",
        Operation::Build,
        root.to_string_lossy(),
        Some(60_000),
    );
    assert!(built.ok, "build failed: {:?}", built.error);
    let connection = rightkit_db::rusqlite::Connection::open_with_flags(
        graph_dir::graph_db_path(&root),
        rightkit_db::rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open store read-only");
    let plan = |sql: &str, params: &[&str]| -> String {
        let mut statement = connection
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .expect("prepare plan");
        let rows = statement
            .query_map(
                rightkit_db::rusqlite::params_from_iter(params.iter()),
                |row| row.get::<_, String>(3),
            )
            .expect("plan rows");
        rows.map(|row| row.expect("plan row"))
            .collect::<Vec<_>>()
            .join(" | ")
    };
    let calls = plan(&migrations::call_edge_lookup_sql(1), &["alpha"]);
    assert!(calls.contains("idx_edges_call_name"), "{calls}");
    assert!(!calls.contains("SCAN edges"), "{calls}");
    let config = plan(&migrations::config_file_lookup_sql("'package.json'"), &[]);
    assert!(config.contains("idx_files_base_name"), "{config}");
    let exists = plan(migrations::FILE_EXISTS_SQL, &["src/a.rs"]);
    assert!(!exists.contains("SCAN files"), "{exists}");
    let range = plan(migrations::FILES_IN_RANGE_SQL, &["src/", "src0"]);
    assert!(range.contains("SEARCH files"), "{range}");
    assert!(!range.contains("SCAN files"), "{range}");
    let named = plan(migrations::FILES_NAMED_SQL, &["package.json"]);
    assert!(named.contains("idx_files_base_name"), "{named}");
    let found: Vec<String> = connection
        .prepare("SELECT path FROM files WHERE base_name IN ('package.json')")
        .expect("prepare")
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query")
        .map(|row| row.expect("row"))
        .collect();
    assert_eq!(found, vec!["package.json".to_owned()]);
}

const SHAPES_BEFORE: &str = "export function circle() { return 1; }\n";
const SHAPES_AFTER: &str =
    "export function circle() { return 2; }\nexport function square() { return 3; }\n";
const CALLER: &str =
    "import { circle } from \"./shapes\";\nexport function area() { return circle(); }\n";

fn hash_fixture(root: &Path, shapes: &str) {
    write(root, "src/shapes.ts", shapes);
    write(root, "src/caller.ts", CALLER);
    write(root, "src/other.rs", "pub fn other() {}\n");
    git(root, &["init", "-q"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "fixture"]);
}

fn stored_hashes(root: &Path) -> std::collections::BTreeMap<String, String> {
    let connection = rightkit_db::rusqlite::Connection::open_with_flags(
        graph_dir::graph_db_path(root),
        rightkit_db::rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open store read-only");
    let mut statement = connection
        .prepare(
            "SELECT path, COALESCE(json_extract(evidence, '$[0].contentHash'), content_hash, '') FROM files",
        )
        .expect("prepare hashes");
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .expect("hash rows");
    rows.map(|row| row.expect("hash row")).collect()
}

#[test]
fn a_rename_handed_to_the_batches_stores_every_rewritten_referrer_with_its_real_hash() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_rename_handed_to_the_batches_stores_every_rewritten_referrer_with_its_real_hash"
    )) {
        return;
    }
    use_shared_state();
    let live = scratch("repo-rename-hash");
    hash_fixture(&live, SHAPES_BEFORE);
    let built = cli::run_one_shot(
        "rename-hash-build",
        Operation::Build,
        live.to_string_lossy(),
        Some(60_000),
    );
    assert!(built.ok, "build failed: {:?}", built.error);
    write(&live, "src/shapes.ts", SHAPES_AFTER);
    let mut request = BlueprintRequest::new(
        "rename-hash-refresh",
        Operation::Refresh,
        live.to_string_lossy(),
    );
    request.deadline_ms = 30_000;
    request.input = json!({
        "repoRoot": live.to_string_lossy(),
        "eventKind": "rename",
        "paths": ["src/shapes.tmp"],
        "renameTo": "src/shapes.ts",
        "sourceClock": 1,
    });
    let response = native_blueprint_operation().dispatch(request, CancellationToken::new());
    assert!(response.ok, "rename was refused: {:?}", response.error);
    let refreshed = response.result.expect("refresh result");
    let stored = stored_hashes(&live);
    assert!(
        stored.values().all(|hash| !hash.is_empty()),
        "a refreshed store holds a file with no content hash: {stored:?}"
    );
    let twin = scratch("repo-rename-hash-twin");
    hash_fixture(&twin, SHAPES_AFTER);
    let full = cli::run_one_shot(
        "rename-hash-twin-build",
        Operation::Build,
        twin.to_string_lossy(),
        Some(60_000),
    );
    assert!(full.ok, "twin build failed: {:?}", full.error);
    assert_eq!(
        stored,
        stored_hashes(&twin),
        "a refresh must store the hashes a full build of the same files stores"
    );
    assert_eq!(
        refreshed["sourceHash"],
        full.result.expect("twin result")["sourceHash"],
        "a refresh must seal the identity a full build of the same files seals"
    );
}

#[test]
fn a_one_file_edit_rewrites_its_referrer_and_stores_the_hashes_a_full_build_stores() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_one_file_edit_rewrites_its_referrer_and_stores_the_hashes_a_full_build_stores"
    )) {
        return;
    }
    use_shared_state();
    let live = scratch("repo-edit-hash");
    hash_fixture(&live, SHAPES_BEFORE);
    let built = cli::run_one_shot(
        "edit-hash-build",
        Operation::Build,
        live.to_string_lossy(),
        Some(60_000),
    );
    assert!(built.ok, "build failed: {:?}", built.error);
    write(&live, "src/shapes.ts", SHAPES_AFTER);
    let refreshed = refresh(&live, "modify", &["src/shapes.ts"]);
    let stored = stored_hashes(&live);
    assert!(
        stored.values().all(|hash| !hash.is_empty()),
        "a refreshed store holds a file with no content hash: {stored:?}"
    );
    let twin = scratch("repo-edit-hash-twin");
    hash_fixture(&twin, SHAPES_AFTER);
    let full = cli::run_one_shot(
        "edit-hash-twin-build",
        Operation::Build,
        twin.to_string_lossy(),
        Some(60_000),
    );
    assert!(full.ok, "twin build failed: {:?}", full.error);
    assert_eq!(stored, stored_hashes(&twin));
    assert_eq!(
        refreshed["sourceHash"],
        full.result.expect("twin result")["sourceHash"]
    );
}

/// Each event here used to fail the refresh, and the service replays a failed event at every start,
/// so nothing after it reached the graph.
#[test]
fn a_file_the_build_leaves_out_does_not_fail_the_refresh() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_file_the_build_leaves_out_does_not_fail_the_refresh"
    )) {
        return;
    }
    use_shared_state();
    let root = scratch("repo-left-out");
    for name in ["keep", "grows", "goes", "folder", "binary", "closes"] {
        write(
            &root,
            &format!("src/{name}.rs"),
            &format!("pub fn {name}() {{}}\n"),
        );
    }
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "fixture"]);
    let built = cli::run_one_shot(
        "left-out-build",
        Operation::Build,
        root.to_string_lossy(),
        Some(60_000),
    );
    assert!(built.ok, "build failed: {:?}", built.error);
    let too_long = "x".repeat(2 * 1024 * 1024 + 1);

    write(&root, "data/dump.json", &too_long);
    let new_dump = refresh(&root, "create", &["data/dump.json"]);
    assert_eq!(new_dump["refreshMode"], "incremental_noop");

    write(&root, "src/grows.rs", &too_long);
    refresh(&root, "modify", &["src/grows.rs"]);
    assert!(!stored_hashes(&root).contains_key("src/grows.rs"));

    fs::remove_file(root.join("src/goes.rs")).expect("remove file");
    refresh(&root, "modify", &["src/goes.rs"]);
    assert!(!stored_hashes(&root).contains_key("src/goes.rs"));

    fs::remove_file(root.join("src/folder.rs")).expect("remove file");
    fs::create_dir(root.join("src/folder.rs")).expect("a folder of that name");
    refresh(&root, "modify", &["src/folder.rs"]);
    assert!(!stored_hashes(&root).contains_key("src/folder.rs"));

    write(&root, "src/binary.rs", "pub fn binary() {}\0");
    refresh(&root, "modify", &["src/binary.rs"]);
    assert!(!stored_hashes(&root).contains_key("src/binary.rs"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let closed = root.join("src/closes.rs");
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).expect("close file");
        // Root reads everything, whatever the mode says.
        if fs::read(&closed).is_err() {
            let known = stored_hashes(&root)["src/closes.rs"].clone();
            let kept = refresh(&root, "modify", &["src/closes.rs"]);
            assert_eq!(kept["unreadPaths"], json!(["src/closes.rs"]));
            assert_eq!(stored_hashes(&root).get("src/closes.rs"), Some(&known));

            fs::set_permissions(&closed, fs::Permissions::from_mode(0o644)).expect("open file");
            write(&root, "src/closes.rs", "pub fn opened() {}\n");
            refresh(&root, "modify", &["src/closes.rs"]);
            assert_ne!(stored_hashes(&root).get("src/closes.rs"), Some(&known));
        }
    }

    write(
        &root,
        "src/keep.rs",
        "pub fn keep() {}\npub fn later() {}\n",
    );
    let later = refresh(&root, "modify", &["src/keep.rs"]);
    assert_ne!(later["refreshMode"], "incremental_noop");
    assert!(stored_hashes(&root).contains_key("src/keep.rs"));
}

/// A new file that may not be read yet is not one that came and went: the refresh names it, so the
/// watcher reports it again, and names it ahead of the others when there are more than it can name.
#[cfg(unix)]
#[test]
fn a_new_file_that_may_not_be_read_is_named_unread() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_new_file_that_may_not_be_read_is_named_unread"
    )) {
        return;
    }
    use std::os::unix::fs::PermissionsExt as _;
    use_shared_state();
    let root = scratch("repo-new-closed");
    write(&root, "src/a.rs", "pub fn alpha() {}\n");
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "fixture"]);
    let built = cli::run_one_shot(
        "new-closed-build",
        Operation::Build,
        root.to_string_lossy(),
        Some(60_000),
    );
    assert!(built.ok, "build failed: {:?}", built.error);
    let close = |path: &str| {
        write(&root, path, "pub fn fresh() {}\n");
        fs::set_permissions(root.join(path), fs::Permissions::from_mode(0o000))
            .expect("close file");
    };
    close("src/new.rs");
    // Root reads everything, whatever the mode says.
    if fs::read(root.join("src/new.rs")).is_ok() {
        return;
    }
    for kind in ["create", "modify"] {
        let named = refresh(&root, kind, &["src/new.rs"]);
        assert_eq!(named["unreadPaths"], json!(["src/new.rs"]), "{kind}");
    }
    for index in 0..64 {
        close(&format!("src/b{index:02}.rs"));
    }
    let capped = refresh(&root, "create", &["src/new.rs"]);
    assert_eq!(capped["unreadPaths"][0], "src/new.rs");
    assert_eq!(capped["unreadPaths"].as_array().map(Vec::len), Some(64));
    fs::set_permissions(root.join("src/new.rs"), fs::Permissions::from_mode(0o644))
        .expect("open file");
    refresh(&root, "modify", &["src/new.rs"]);
    assert!(stored_hashes(&root).contains_key("src/new.rs"));
}

/// The discovery for another event must not drop what it cannot read just then: the watcher saw no
/// change in those files, so nothing would bring them back.
#[cfg(unix)]
#[test]
fn a_folder_closed_after_the_build_keeps_its_files() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_folder_closed_after_the_build_keeps_its_files"
    )) {
        return;
    }
    use std::os::unix::fs::PermissionsExt as _;
    use_shared_state();
    let root = scratch("repo-closed-later");
    write(&root, "src/a.rs", "pub fn alpha() {}\n");
    write(&root, "src/goes.rs", "pub fn goes() {}\n");
    write(&root, "lib/b.rs", "pub fn beta() {}\n");
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "fixture"]);
    let built = cli::run_one_shot(
        "closed-later-build",
        Operation::Build,
        root.to_string_lossy(),
        Some(60_000),
    );
    assert!(built.ok, "build failed: {:?}", built.error);
    let mode = |mode: u32| {
        fs::set_permissions(root.join("lib"), fs::Permissions::from_mode(mode)).expect("mode");
    };
    fs::remove_file(root.join("src/goes.rs")).expect("remove file");
    mode(0);
    refresh(&root, "modify", &["src/goes.rs"]);
    mode(0o755);
    let stored = stored_hashes(&root);
    assert!(!stored.contains_key("src/goes.rs"));
    assert!(stored.contains_key("lib/b.rs"));
}

/// A graph built beside a folder the user may not read counted as incomplete, and an incomplete
/// graph refuses every refresh.
#[cfg(unix)]
#[test]
fn a_repository_with_an_unreadable_folder_still_refreshes() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_repository_with_an_unreadable_folder_still_refreshes"
    )) {
        return;
    }
    use std::os::unix::fs::PermissionsExt as _;
    use_shared_state();
    let root = scratch("repo-closed-folder");
    write(&root, "src/a.rs", "pub fn alpha() {}\n");
    write(&root, "closed/b.rs", "pub fn beta() {}\n");
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "fixture"]);
    let mode = |mode: u32| {
        fs::set_permissions(root.join("closed"), fs::Permissions::from_mode(mode)).expect("mode");
    };
    mode(0);
    let built = cli::run_one_shot(
        "closed-build",
        Operation::Build,
        root.to_string_lossy(),
        Some(60_000),
    );
    let complete = built
        .result
        .as_ref()
        .map(|result| result["complete"].clone());
    write(&root, "src/a.rs", "pub fn alpha() {}\npub fn gamma() {}\n");
    refresh(&root, "modify", &["src/a.rs"]);
    mode(0o755);
    assert!(built.ok, "build failed: {:?}", built.error);
    assert_eq!(complete, Some(json!(true)));
}
