//! The resumable large-delta refresh (work order 02.3, rightkit#2376). A delta too large for one
//! partial refresh is staged in several batches inside one transaction and published once. A run
//! stopped part-way keeps the batches it completed in `refresh-progress/`; the next run over the
//! same generation and delta applies that prefix again instead of extracting it, and the answer
//! must still equal a full build of the same tree.
//!
//! Each case builds a repository of 24 filler files (a few batches' worth of the lowered row
//! budget `REFRESH_BATCH_BYTES_ENV` sets), edits every filler and its `Cargo.toml` without committing (so HEAD is the same on every
//! attempt and only the content checks decide what is reused), stops a refresh after `k` saved batches by
//! cancelling its request, and refreshes again. Each build and refresh runs in its own process
//! (this test binary re-run for one step), as Membrane runs them.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_db::rusqlite::{Connection, OpenFlags};
use rightkit_repo_graph::api::{BlueprintRequest, CancellationToken};
use rightkit_repo_graph::graph_dir::{graph_db_path, graph_dir};
use rightkit_repo_graph::BlueprintApi;
use rightkit_repo_graph::{cli, model::Operation};

const STEP: &str = "RK_RESUME_STEP";
const ROOT: &str = "RK_RESUME_ROOT";
const STATE: &str = "RK_RESUME_STATE";
const STOP_AFTER: &str = "RK_RESUME_STOP_AFTER";

/// Time budgets of a setup step in a slow container (the most the protocol allows a build and a
/// refresh); no assertion depends on them.
const BUILD_DEADLINE_MS: u64 = 300_000;
const REFRESH_DEADLINE_MS: u64 = 30_000;

/// The refresh's per-batch byte budget, lowered so a small repository stages several batches: a
/// batch holds about 512 rows (half of 4 MiB at 4 KiB a row), a few of the filler files below.
const BATCH_BYTES: u64 = 4 * 1024 * 1024;

fn progress_dir(root: &Path) -> PathBuf {
    graph_dir(root).join("refresh-progress")
}

/// Saved batch files of `root`'s refresh progress, by index.
fn saved_batches(root: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(progress_dir(root))
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("batch-") && name.ends_with(".json"))
                })
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

/// Runs one Blueprint operation on `root` in a fresh process, with the graph store under `state`.
/// `stop_after` cancels a refresh once that many batches are saved.
fn step(operation: &str, root: &Path, state: &Path, stop_after: Option<usize>) -> String {
    let mut command = std::process::Command::new(std::env::current_exe().expect("test binary"));
    command
        .args([
            "--exact",
            "refresh_resume::child_step",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(STEP, operation)
        .env(ROOT, root)
        .env(STATE, state);
    if operation.starts_with("refresh") {
        command.env(
            rightkit_repo_graph::engine::REFRESH_BATCH_BYTES_ENV,
            BATCH_BYTES.to_string(),
        );
    }
    if let Some(count) = stop_after {
        command.env(STOP_AFTER, count.to_string());
    }
    let output = command.output().expect("run child step");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{operation} step failed: {text}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    text
}

fn answer_of(text: &str) -> serde_json::Value {
    let line = text
        .lines()
        .find_map(|line| line.split_once("ANSWER=").map(|(_, answer)| answer))
        .unwrap_or_else(|| panic!("no answer in {text}"));
    serde_json::from_str(line).expect("answer json")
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
        PathBuf::from(&state)
    ));
    let root = PathBuf::from(root);
    match operation.as_str() {
        "build" => {
            let response = cli::run_one_shot(
                "resume-build",
                Operation::Build,
                root.to_string_lossy().into_owned(),
                Some(BUILD_DEADLINE_MS),
            );
            assert!(
                response.ok,
                "build failed: {}",
                serde_json::to_string(&response).unwrap_or_default()
            );
        }
        "refresh" | "refresh_stop" => {
            let mut request = BlueprintRequest::new(
                "resume-refresh",
                Operation::Refresh,
                root.to_string_lossy().into_owned(),
            );
            request.deadline_ms = REFRESH_DEADLINE_MS;
            let token = CancellationToken::new();
            if let Some(count) = std::env::var(STOP_AFTER)
                .ok()
                .and_then(|count| count.parse::<usize>().ok())
            {
                let token = token.clone();
                let watched = root.clone();
                std::thread::spawn(move || {
                    for _ in 0..(REFRESH_DEADLINE_MS * 2) {
                        if saved_batches(&watched).len() >= count {
                            token.cancel();
                            return;
                        }
                        std::thread::sleep(Duration::from_micros(500));
                    }
                });
            }
            let response =
                rightkit_repo_graph::native_blueprint_operation().dispatch(request, token);
            println!(
                "ANSWER={}",
                serde_json::to_string(&response).expect("response json")
            );
        }
        other => panic!("unknown step {other}"),
    }
}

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
    let dir = std::env::temp_dir().join(format!("rk-refresh-resume-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// One graph state root for this test process: the store location is set once per process.
fn state_dir() -> PathBuf {
    static STATE_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    STATE_DIR.get_or_init(|| scratch("state")).clone()
}

/// Generation ids name the store's own build and differ between any two builds by design.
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

/// Every edge row, with its table key first, and every file row; evidence is compared as content.
fn dump(root: &Path, state: &Path) -> Vec<String> {
    assert!(rightkit_repo_graph::graph_dir::set_state_root(
        state.to_path_buf()
    ));
    let connection =
        Connection::open_with_flags(graph_db_path(root), OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open store read-only");
    let marker = root.to_string_lossy().replace('\\', "/");
    let mut lines = Vec::new();
    for (table, sql) in [
        (
            "edge",
            "SELECT id, kind || '|' || source || '|' || COALESCE(target, '') || '|' || resolved || '|' || COALESCE(confidence_tier, ''), evidence FROM edges",
        ),
        (
            "file",
            "SELECT path, COALESCE(content_hash, '') || '|' || COALESCE(language, '') || '|' || COALESCE(provider, '') || '|' || COALESCE(parse_status, ''), '[]' FROM files",
        ),
    ] {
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

const PACKAGE: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n";

/// Files and functions per file: the stored rows are several batches' worth of the lowered budget.
const FILLERS: usize = 24;
const FUNCTIONS: usize = 40;

/// A filler file: variant 0 is the committed one; 1 is the edit every case starts from; 2 is a
/// second edit made between a stopped refresh and the next.
fn filler_body(index: usize, variant: u8) -> String {
    let mut body: String = (0..FUNCTIONS)
        .map(|item| format!("pub fn filler_{index}_{item}() {{}}\n"))
        .collect();
    match variant {
        0 => {}
        1 => body.push_str("pub fn filler_edited() {}\n"),
        _ => body.push_str("pub fn filler_edited_again() {}\n"),
    }
    body
}

fn setup(root: &Path) {
    write(root, "app/Cargo.toml", PACKAGE);
    write(
        root,
        "app/src/main.rs",
        "use core_lib::thing;\nfn main() { thing(); }\n",
    );
    for index in 0..FILLERS {
        write(
            root,
            &format!("app/src/filler_{index}.rs"),
            &filler_body(index, 0),
        );
    }
    write(
        root,
        "core/Cargo.toml",
        "[package]\nname = \"core-lib\"\nversion = \"0.1.0\"\n",
    );
    write(root, "core/src/lib.rs", "pub fn thing() {}\n");
}

/// A built repository with an uncommitted edit of every filler file and the manifest, and a refresh of it stopped after
/// `stop_after` saved batches.
struct Interrupted {
    live: PathBuf,
    state: PathBuf,
    saved: Vec<PathBuf>,
}

fn interrupted(case: &str, stop_after: usize) -> Interrupted {
    let live = scratch(&format!("{case}-live"));
    let state = state_dir();
    assert!(rightkit_repo_graph::graph_dir::set_state_root(
        state.clone()
    ));
    setup(&live);
    git(&live, &["init", "-q"]);
    git(&live, &["add", "-A"]);
    git(&live, &["commit", "-q", "-m", "fixture"]);
    step("build", &live, &state, None);
    for index in 0..FILLERS {
        write(
            &live,
            &format!("app/src/filler_{index}.rs"),
            &filler_body(index, 1),
        );
    }
    write(
        &live,
        "app/Cargo.toml",
        &format!("{PACKAGE}\n[dependencies]\ncore-lib = {{ path = \"../core\" }}\n"),
    );
    let stopped = answer_of(&step("refresh_stop", &live, &state, Some(stop_after)));
    assert_eq!(
        stopped["ok"], false,
        "{case}: the stopped refresh must not publish: {stopped}"
    );
    let details = &stopped["error"]["details"];
    assert_eq!(
        stopped["error"]["code"], "request_cancelled",
        "{case}: {stopped}"
    );
    assert_eq!(details["preservedGeneration"], true, "{case}: {stopped}");
    let saved = saved_batches(&live);
    assert_eq!(
        saved.len(),
        stop_after,
        "{case}: the stop must leave exactly {stop_after} saved batches: {stopped}"
    );
    assert_eq!(details["progressSaved"], stop_after, "{case}: {stopped}");
    assert!(
        details["batchesTotal"].as_u64().unwrap_or(0) > stop_after as u64,
        "{case}: the delta must have more batches than were saved: {stopped}"
    );
    Interrupted { live, state, saved }
}

/// The paths of one saved batch file.
fn saved_paths(batch: &Path) -> Vec<String> {
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(batch).expect("read saved batch")).expect("batch json");
    record["paths"]
        .as_array()
        .expect("paths")
        .iter()
        .map(|entry| entry["path"].as_str().expect("path").to_owned())
        .collect()
}

/// The newest line of `refresh-attempts.jsonl`.
fn last_attempt(root: &Path) -> serde_json::Value {
    let text =
        fs::read_to_string(graph_dir(root).join("refresh-attempts.jsonl")).expect("attempts file");
    serde_json::from_str(text.lines().last().expect("an attempt line")).expect("attempt json")
}

/// Refreshes `run.live` to completion and asserts the answer, the record of the attempt, that the
/// progress directory is gone, and that the store equals a full build of the tree as it is now.
/// Returns the attempt line.
fn finish_and_compare(case: &str, run: &Interrupted) -> serde_json::Value {
    let done = answer_of(&step("refresh", &run.live, &run.state, None));
    assert_eq!(
        done["ok"], true,
        "{case}: the resumed refresh failed: {done}"
    );
    assert!(
        done["result"]["batches"].as_u64().unwrap_or(0) >= 2,
        "{case}: the refresh did not batch: {done}"
    );
    let attempt = last_attempt(&run.live);
    assert_eq!(attempt["outcome"], "published", "{case}: {attempt}");
    assert_eq!(
        attempt["batchesDone"], attempt["batchesTotal"],
        "{case}: {attempt}"
    );
    assert!(
        !progress_dir(&run.live).exists(),
        "{case}: refresh-progress/ must be gone after the publish"
    );
    let fresh = scratch(&format!("{case}-fresh"));
    copy_tree(&run.live, &fresh);
    let _ = fs::remove_dir_all(fresh.join(".git"));
    step("build", &fresh, &run.state, None);
    let refreshed = dump(&run.live, &run.state);
    let rebuilt = dump(&fresh, &run.state);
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
        "{case}: the resumed store differs from a full build\nonly after refresh: {:#?}\nonly in the full build: {:#?}",
        &only_refreshed[..only_refreshed.len().min(20)],
        &only_rebuilt[..only_rebuilt.len().min(20)]
    );
    let _ = fs::remove_dir_all(&run.live);
    let _ = fs::remove_dir_all(&fresh);
    attempt
}

/// A refresh stopped after `k` batches and run again reuses exactly those `k` batches, publishes
/// the same store a full build makes, and leaves no `refresh-progress/` behind.
#[test]
fn a_stopped_refresh_resumes_from_its_saved_batches() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_stopped_refresh_resumes_from_its_saved_batches"
    )) {
        return;
    }
    let run = interrupted("resume", 2);
    let attempt = finish_and_compare("resume", &run);
    assert_eq!(attempt["batchesReused"], 2, "{attempt}");
    assert!(
        attempt["batchesTotal"].as_u64().unwrap_or(0) >= 3,
        "{attempt}"
    );
}

/// A file changed inside a reused batch discards the saved prefix: nothing is reused, and the
/// store still equals a full build of the tree as it now is.
#[test]
fn a_change_inside_a_saved_batch_discards_the_saved_prefix() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_change_inside_a_saved_batch_discards_the_saved_prefix"
    )) {
        return;
    }
    let run = interrupted("resume_inside", 1);
    let target = saved_paths(&run.saved[0])
        .into_iter()
        .find(|path| path.contains("filler_"))
        .expect("a filler file in the first saved batch");
    let index: usize = target
        .rsplit("filler_")
        .next()
        .and_then(|name| name.strip_suffix(".rs"))
        .and_then(|digits| digits.parse().ok())
        .expect("filler index");
    write(&run.live, &target, &filler_body(index, 2));
    let attempt = finish_and_compare("resume_inside", &run);
    assert_eq!(attempt["batchesReused"], 0, "{attempt}");
}

/// A batch's output can depend on the current content of a file of a later batch (framework
/// intelligence reads the other users of a shared domain), so a change to a file the saved prefix
/// does not hold also discards it: the plan digest covers every file of the delta.
#[test]
fn a_change_in_a_later_batch_discards_the_saved_prefix() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_change_in_a_later_batch_discards_the_saved_prefix"
    )) {
        return;
    }
    let run = interrupted("resume_later", 1);
    let held: std::collections::HashSet<String> = saved_paths(&run.saved[0]).into_iter().collect();
    let target = (0..FILLERS)
        .map(|index| (index, format!("app/src/filler_{index}.rs")))
        .find(|(_, path)| !held.contains(path))
        .expect("a filler file outside the saved batch");
    write(&run.live, &target.1, &filler_body(target.0, 2));
    let attempt = finish_and_compare("resume_later", &run);
    assert_eq!(attempt["batchesReused"], 0, "{attempt}");
}
