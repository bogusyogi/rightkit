//! Invariant B5 (rightkit#2170): after an incremental refresh the store equals a full build of the
//! same tree, row for row, including each edge's `resolved` flag, the number of evidence entries
//! it carries and each file's stored digest.
//!
//! Each case edits the fixture in `tests/fixtures/b5` in a way that exposed one of the faults found
//! by Pulse journeys J-040 and J-041 against 0.4.1:
//! - `same_file_calls`: a same-file lexical call came back `resolved = 1` after a refresh;
//! - `ambiguous_call`: a call to a name two files define, bound through an import by the full
//!   build only;
//! - `framework`: component references and Tauri commands, made by framework intelligence on a
//!   full build only;
//! - `deleted_user`: a domain node left behind when its only user is deleted;
//! - every case: the file digest stored without its `xxh128:` prefix.
//!
//! Each build and refresh runs in its own process (this test binary re-run for one step), as
//! Membrane runs them: inside one process a refresh can start from the generation the build left
//! in memory and never read the stored facts, which is where 0.4.1 went wrong.

use std::fs;
use std::path::{Path, PathBuf};

use rightkit_db::rusqlite::{Connection, OpenFlags};
use rightkit_repo_graph::graph_dir::graph_db_path;
use rightkit_repo_graph::{cli, model::Operation};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/b5")
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create destination");
    for entry in fs::read_dir(from).expect("read source") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy file");
        }
    }
}

const STEP: &str = "RK_B5_STEP";
const ROOT: &str = "RK_B5_ROOT";
const STATE: &str = "RK_B5_STATE";

/// Runs one Blueprint operation on `root` in a fresh process, with the graph store under `state`
/// (outside the repository, as Membrane keeps it).
fn step(operation: &str, root: &Path, state: &Path) -> String {
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "refresh_matches_build::child_step",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(STEP, operation)
        .env(ROOT, root)
        .env(STATE, state)
        .output()
        .expect("run child step");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{operation} step failed: {text}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    text
}

/// The child side of [`step`]; does nothing when run as an ordinary test.
#[test]
fn child_step() {
    let (Ok(operation), Ok(root), Ok(state)) = (
        std::env::var(STEP),
        std::env::var(ROOT),
        std::env::var(STATE),
    ) else {
        return;
    };
    assert!(rightkit_repo_graph::graph_dir::set_state_root(
        PathBuf::from(state)
    ));
    match operation.as_str() {
        "build" => {
            let response = cli::run_one_shot("b5-build", Operation::Build, root, Some(60_000));
            assert!(response.ok, "build failed");
        }
        "refresh" => {
            let answer = cli::manual_refresh(root, Some(30_000)).expect("incremental refresh");
            println!(
                "REFRESH_MODE={}",
                answer
                    .get("refreshMode")
                    .and_then(|mode| mode.as_str())
                    .unwrap_or("")
            );
        }
        other => panic!("unknown step {other}"),
    }
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=b5", "-c", "user.email=b5@example.invalid"])
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

/// One graph state root for this test process: the store location is set once per process.
fn state_dir() -> PathBuf {
    static STATE_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    STATE_DIR.get_or_init(|| scratch("state")).clone()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-b5-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// Generation ids name the store's own build and differ between any two builds by design; every
/// other field must be equal.
fn without_generation(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.into_iter()
                .filter(|(key, _)| key != "generationId")
                .map(|(key, value)| (key, without_generation(value)))
                .collect(),
        ),
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(without_generation).collect())
        }
        other => other,
    }
}

/// Every row of `symbols`, `edges` and `files`, each with its table's primary key first (`id`,
/// `id`, `path`), so no two rows of one table can be the same line. Symbols carry kind, name,
/// qualified name, path, labels and evidence; edges carry kind, source, target, `resolved`,
/// confidence tier and evidence; files carry the digest, language, provider and parse status.
/// Evidence is compared as content, with generation ids removed.
fn dump(root: &Path, state: &Path) -> Vec<String> {
    assert!(rightkit_repo_graph::graph_dir::set_state_root(
        state.to_path_buf()
    ));
    let connection =
        Connection::open_with_flags(graph_db_path(root), OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open store read-only");
    let marker = root.to_string_lossy().replace('\\', "/");
    let mut lines = Vec::new();
    for (table, key_count, sql) in [
        (
            "symbol",
            "SELECT COUNT(*), COUNT(DISTINCT id) FROM symbols",
            "SELECT id, kind || '|' || name || '|' || qualified_name || '|' || path || '|' || labels, evidence FROM symbols",
        ),
        (
            "edge",
            "SELECT COUNT(*), COUNT(DISTINCT id) FROM edges",
            "SELECT id, kind || '|' || source || '|' || COALESCE(target, '') || '|' || resolved || '|' || COALESCE(confidence_tier, ''), evidence FROM edges",
        ),
        (
            "file",
            "SELECT COUNT(*), COUNT(DISTINCT path) FROM files",
            "SELECT path, COALESCE(content_hash, '') || '|' || COALESCE(language, '') || '|' || COALESCE(provider, '') || '|' || COALESCE(parse_status, ''), '[]' FROM files",
        ),
    ] {
        let (rows, keys): (i64, i64) = connection
            .query_row(key_count, [], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("count rows");
        assert_eq!(rows, keys, "{table}: a primary key repeats, so the dump would hide a duplicate");
        let mut statement = connection.prepare(sql).expect("prepare dump");
        let found = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .expect("query dump");
        for row in found {
            let (key, fields, evidence) = row.expect("row");
            let evidence = serde_json::from_str::<serde_json::Value>(&evidence)
                .map(without_generation)
                .map(|value| value.to_string())
                .unwrap_or(evidence);
            lines.push(format!("{table}|{key}|{fields}|{evidence}").replace(&marker, ""));
        }
    }
    lines.sort();
    lines
}

fn refresh_equals_build(case: &str, edit: impl Fn(&Path)) {
    let live = scratch(&format!("{case}-live"));
    let state = state_dir();
    copy_tree(&fixture(), &live);
    git(&live, &["init", "-q"]);
    git(&live, &["add", "-A"]);
    git(&live, &["commit", "-q", "-m", "fixture"]);
    step("build", &live, &state);
    edit(&live);
    git(&live, &["add", "-A"]);
    git(&live, &["commit", "-q", "--allow-empty", "-m", "edit"]);
    let refreshed_by = step("refresh", &live, &state);
    assert!(
        refreshed_by.contains("REFRESH_MODE=incremental"),
        "{case}: the refresh did not take the incremental path: {refreshed_by}"
    );
    let fresh = scratch(&format!("{case}-fresh"));
    copy_tree(&live, &fresh);
    step("build", &fresh, &state);
    let refreshed = dump(&live, &state);
    let rebuilt = dump(&fresh, &state);
    let only_refreshed: Vec<&String> = refreshed
        .iter()
        .filter(|line| !rebuilt.contains(line))
        .collect();
    let only_rebuilt: Vec<&String> = rebuilt
        .iter()
        .filter(|line| !refreshed.contains(line))
        .collect();
    assert!(
        only_refreshed.is_empty() && only_rebuilt.is_empty(),
        "{case}: the refreshed store differs from a full build\nonly after refresh: {only_refreshed:#?}\nonly in the full build: {only_rebuilt:#?}"
    );
    let _ = fs::remove_dir_all(&live);
    let _ = fs::remove_dir_all(&fresh);
}

fn append(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    let mut body = fs::read_to_string(&file).expect("read fixture file");
    body.push_str(text);
    fs::write(file, body).expect("write fixture file");
}

#[test]
fn same_file_calls() {
    if !crate::alone(concat!(module_path!(), "::same_file_calls")) {
        return;
    }
    refresh_equals_build("same_file_calls", |root| {
        append(
            root,
            "web/Sparkline.tsx",
            "export function z() { return 9; }\n",
        );
    });
}

#[test]
fn ambiguous_call() {
    if !crate::alone(concat!(module_path!(), "::ambiguous_call")) {
        return;
    }
    refresh_equals_build("ambiguous_call", |root| {
        append(
            root,
            "web/caller.ts",
            "export function again() { return add(3, 4); }\n",
        );
    });
}

#[test]
fn framework() {
    if !crate::alone(concat!(module_path!(), "::framework")) {
        return;
    }
    refresh_equals_build("framework", |root| {
        append(root, "web/Screen.tsx", "export const marker = 1;\n");
    });
}

#[test]
fn deleted_user() {
    if !crate::alone(concat!(module_path!(), "::deleted_user")) {
        return;
    }
    refresh_equals_build("deleted_user", |root| {
        fs::remove_file(root.join("web/Screen.tsx")).expect("delete the command's caller");
        fs::remove_file(root.join("src/commands.rs")).expect("delete the command");
    });
}
