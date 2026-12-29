//! The refresh queue and construction receipts (rightkit#2170, Pulse blueprint-oss-gap).
//!
//! A save burst settles into one refresh per event kind, not one per path or per write
//! (Watchman `settle`, chokidar `atomic`). Every construction that fails or is killed leaves a row
//! in `full-constructions.jsonl` that names its error, the stage it reached and how long it ran.
//!
//! Each case runs the production operation against a scratch repository and a real watcher or a
//! real child process; the only stand-in is a counting wrapper that hands every request to the
//! production operation unchanged.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use rightkit_repo_graph::api::{
    BlueprintApi, BlueprintError, BlueprintOperation, BlueprintRequest, RequestContext,
};
use rightkit_repo_graph::model::{Operation, MAX_BUILD_DEADLINE_MS, MAX_DEADLINE_MS};
use rightkit_repo_graph::service::{NativeService, ServiceConfig, ServiceStatus};
use rightkit_repo_graph::{native_blueprint_operation, CancellationToken};
use serde_json::Value;

const LARGE_FILES: usize = 4_200;
const CHILD_ROOT: &str = "RK_CONSTRUCTION_CHILD_ROOT";

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-queue-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn module(index: usize) -> String {
    format!("export function f{index}(): number {{\n  return {index};\n}}\n")
}

fn large_repository(root: &Path) {
    for index in 0..LARGE_FILES {
        let folder = root.join(format!("pkg{}", index % 40));
        fs::create_dir_all(&folder).expect("folder");
        fs::write(folder.join(format!("m{index}.ts")), module(index)).expect("write module");
    }
}

fn request(root: &Path, id: &str, method: Operation) -> BlueprintRequest {
    let mut request = BlueprintRequest::new(id, method, root.to_string_lossy().into_owned());
    request.deadline_ms = if method.is_build() {
        MAX_BUILD_DEADLINE_MS
    } else {
        MAX_DEADLINE_MS
    };
    request
}

fn receipts(root: &Path) -> Vec<Value> {
    let path = rightkit_repo_graph::graph_dir::graph_dir(root).join("full-constructions.jsonl");
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn started_row(root: &Path) -> Option<Value> {
    receipts(root)
        .into_iter()
        .find(|row| row["phase"] == "started")
}

fn wait_for_started(root: &Path) -> Value {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if let Some(row) = started_row(root) {
            return row;
        }
        assert!(
            Instant::now() < deadline,
            "no construction began in {root:?}"
        );
        sleep(Duration::from_millis(2));
    }
}

fn wait_for_progress(root: &Path, id: &str) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if receipts(root)
            .iter()
            .any(|row| row["phase"] == "progress" && row["constructionId"] == id)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "construction {id} wrote no progress row in {root:?}"
        );
        sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_cancelled_construction_records_its_error_stage_and_elapsed_time() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_cancelled_construction_records_its_error_stage_and_elapsed_time"
    )) {
        return;
    }
    let _serial = serial();
    let root = scratch("failed");
    large_repository(&root);

    let token = CancellationToken::new();
    let builder = {
        let root = root.clone();
        let token = token.clone();
        std::thread::spawn(move || {
            native_blueprint_operation()
                .dispatch(request(&root, "queue-build", Operation::Build), token)
        })
    };
    let started = wait_for_started(&root);
    token.cancel();
    let response = builder.join().expect("build thread");
    assert!(!response.ok, "the cancelled build reported success");

    let rows = receipts(&root);
    let id = started["constructionId"].as_str().expect("construction id");
    let failed = rows
        .iter()
        .find(|row| row["phase"] == "failed" && row["constructionId"] == id)
        .unwrap_or_else(|| panic!("no failed row for {id}: {rows:?}"));
    assert!(failed["error"]["code"]
        .as_str()
        .is_some_and(|code| !code.is_empty()));
    assert!(failed["error"]["message"]
        .as_str()
        .is_some_and(|message| !message.is_empty()));
    assert!(failed["stage"]
        .as_str()
        .is_some_and(|stage| !stage.is_empty()));
    assert!(failed["elapsedMs"].as_u64().is_some());
    assert!(started["error"].is_null());
    assert!(started["elapsedMs"].as_u64().is_some());
    assert_eq!(
        rows.iter()
            .filter(|row| row["constructionId"] == id && row["phase"] != "started")
            .count(),
        1,
        "one construction writes one terminal row"
    );
}

#[test]
fn construction_child() {
    let Ok(root) = std::env::var(CHILD_ROOT) else {
        return;
    };
    let root = PathBuf::from(root);
    let _ = native_blueprint_operation().dispatch(
        request(&root, "queue-child-build", Operation::Build),
        CancellationToken::new(),
    );
}

#[test]
fn a_killed_construction_is_marked_abandoned_by_the_next_process() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_killed_construction_is_marked_abandoned_by_the_next_process"
    )) {
        return;
    }
    let _serial = serial();
    let root = scratch("killed");
    large_repository(&root);

    let mut child = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "construction_queue::construction_child",
            "--nocapture",
        ])
        .env(CHILD_ROOT, &root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the building process");
    let started = wait_for_started(&root);
    let id = started["constructionId"].as_str().expect("construction id");
    wait_for_progress(&root, id);
    child.kill().expect("kill the building process");
    child.wait().expect("reap the building process");
    let rows = receipts(&root);
    assert!(
        !rows.iter().any(|row| {
            row["constructionId"] == id
                && matches!(
                    row["phase"].as_str(),
                    Some("succeeded" | "failed" | "abandoned")
                )
        }),
        "the killed build had already finished: {rows:?}"
    );

    sleep(Duration::from_millis(1500));
    let _ = native_blueprint_operation().dispatch(
        request(&root, "queue-after-kill", Operation::Build),
        CancellationToken::new(),
    );

    let rows = receipts(&root);
    let abandoned = rows
        .iter()
        .find(|row| row["phase"] == "abandoned" && row["constructionId"] == id)
        .unwrap_or_else(|| panic!("no abandoned row for {id}: {rows:?}"));
    assert_eq!(abandoned["error"]["code"], "construction_abandoned");
    assert_eq!(abandoned["pid"], started["pid"]);
    let began = abandoned["startedAtUnixMs"].as_u64().expect("start time");
    let observed = abandoned["observedAtUnixMs"].as_u64().expect("sweep time");
    let ran = abandoned["elapsedMs"].as_u64().expect("elapsed");
    assert!(
        ran + 1000 <= observed - began,
        "elapsed {ran} ms runs to the sweep, not to the process's last sign of life"
    );
    let last_progress = rows
        .iter()
        .rfind(|row| row["phase"] == "progress" && row["constructionId"] == id)
        .unwrap_or_else(|| panic!("the killed build wrote no progress row: {rows:?}"));
    assert_eq!(abandoned["stage"], last_progress["stage"]);
    assert_eq!(
        rows.iter()
            .filter(|row| row["phase"] == "abandoned" && row["constructionId"] == id)
            .count(),
        1,
        "a construction is marked abandoned once"
    );
}

#[test]
fn a_second_process_cannot_build_a_repository_another_process_is_building() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_second_process_cannot_build_a_repository_another_process_is_building"
    )) {
        return;
    }
    let _serial = serial();
    let root = scratch("lease");
    large_repository(&root);

    let mut child = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "construction_queue::construction_child",
            "--nocapture",
        ])
        .env(CHILD_ROOT, &root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the building process");
    wait_for_started(&root);

    let mut contender = request(&root, "queue-contender", Operation::Build);
    contender.deadline_ms = 1_000;
    let refused = native_blueprint_operation().dispatch(contender, CancellationToken::new());
    assert!(!refused.ok, "a second build ran beside a live one");
    assert_eq!(
        refused.error.as_ref().map(|error| error.code.as_str()),
        Some("blueprint_construction_in_progress")
    );
    assert!(
        !receipts(&root)
            .iter()
            .any(|row| row["caller"]["requestId"] == "queue-contender"),
        "the refused build left a receipt row"
    );

    child.kill().expect("kill the building process");
    child.wait().expect("reap the building process");
    let taken_over = native_blueprint_operation().dispatch(
        request(&root, "queue-takeover", Operation::Build),
        CancellationToken::new(),
    );
    assert!(
        taken_over.ok,
        "a dead holder's lease blocked the next build: {:?}",
        taken_over.error
    );
}

/// A build killed before its schema is committed leaves a store file without tables.
#[test]
fn a_store_file_without_a_schema_is_built_again() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_store_file_without_a_schema_is_built_again"
    )) {
        return;
    }
    let _serial = serial();
    let root = scratch("no-schema");
    fs::write(root.join("a.ts"), module(0)).expect("write module");
    let store = rightkit_repo_graph::graph_dir::graph_db_path(&root);
    fs::create_dir_all(store.parent().expect("store folder")).expect("create store folder");
    fs::write(&store, b"").expect("leave an empty store");
    let built = native_blueprint_operation().dispatch(
        request(&root, "no-schema", Operation::Build),
        CancellationToken::new(),
    );
    assert!(
        built.ok,
        "an empty store blocked the build: {:?}",
        built.error
    );
}

/// rightkit#2500: while a first build holds its lease, before it has published anything, `status`
/// answers `building`; once that builder is killed it answers `missing` again.
#[test]
fn status_reads_building_before_the_seed_and_missing_after_the_builder_is_killed() {
    if !crate::alone(concat!(
        module_path!(),
        "::status_reads_building_before_the_seed_and_missing_after_the_builder_is_killed"
    )) {
        return;
    }
    let _serial = serial();
    let root = scratch("preseed");
    large_repository(&root);
    let state = |id: &str| {
        let answer = native_blueprint_operation().dispatch(
            request(&root, id, Operation::Status),
            CancellationToken::new(),
        );
        assert!(answer.ok, "status failed: {:?}", answer.error);
        answer.result.expect("status result")
    };
    assert_eq!(state("preseed-none")["state"], "missing");

    let mut child = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "construction_queue::construction_child",
            "--nocapture",
        ])
        .env(CHILD_ROOT, &root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the building process");
    // The started row is written under the lease, so from here the build is live.
    wait_for_started(&root);
    let early = state("preseed-early");
    let again = state("preseed-again");
    child.kill().expect("kill the building process");
    child.wait().expect("reap the building process");

    assert_eq!(early["state"], "building", "{early}");
    assert!(
        early["generationId"].is_null(),
        "the first status came after the seed: {early}"
    );
    assert_eq!(again["state"], "building", "{again}");
    let after = state("preseed-dead");
    assert_eq!(after["state"], "missing", "{after}");
}

#[test]
fn a_burst_wider_than_one_request_still_refreshes_every_path() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_burst_wider_than_one_request_still_refreshes_every_path"
    )) {
        return;
    }
    let _serial = serial();
    let root = scratch("wide");
    fs::write(root.join("seed.ts"), module(0)).expect("seed");
    let operation = Arc::new(CountingOperation {
        inner: native_blueprint_operation(),
        refreshes: Mutex::new(Vec::new()),
    });
    let built = operation.dispatch(
        request(&root, "queue-wide-seed", Operation::Build),
        CancellationToken::new(),
    );
    assert!(built.ok, "seed build failed: {:?}", built.error);
    operation.refreshes.lock().expect("refresh log").clear();
    let service = NativeService::new(operation.clone(), ServiceConfig::new(&root));
    service.start().expect("start");
    sleep(Duration::from_millis(200));
    for index in 0..300 {
        fs::write(root.join(format!("w{index}.ts")), module(index)).expect("create file");
    }
    let mut quiet = 0;
    for _ in 0..400 {
        let status = service.supervise();
        assert_eq!(
            status,
            ServiceStatus::Running,
            "a wide burst degraded the service: {:?}",
            service.last_error()
        );
        let seen: usize = operation
            .refreshes
            .lock()
            .expect("refresh log")
            .iter()
            .map(Vec::len)
            .sum();
        quiet = if seen > 0 { quiet + 1 } else { 0 };
        if quiet >= 40 {
            break;
        }
        sleep(Duration::from_millis(25));
    }
    let refreshes = operation.refreshes.lock().expect("refresh log").clone();
    assert!(
        refreshes.iter().all(|paths| paths.len() <= 256),
        "a refresh carried more paths than one request accepts"
    );
    let connection = rightkit_db::rusqlite::Connection::open_with_flags(
        rightkit_repo_graph::graph_dir::graph_db_path(&root),
        rightkit_db::rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open store read-only");
    let stored: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM files WHERE path LIKE 'w%.ts'",
            [],
            |row| row.get(0),
        )
        .expect("count stored files");
    assert_eq!(
        stored,
        300,
        "every created path is in the graph: refreshes {refreshes:?}, last error {:?}",
        service.last_error()
    );
    service.drain().expect("drain");
}

struct CountingOperation {
    inner: Arc<dyn BlueprintOperation>,
    refreshes: Mutex<Vec<Vec<String>>>,
}

impl BlueprintOperation for CountingOperation {
    fn execute(
        &self,
        request: &BlueprintRequest,
        context: &RequestContext,
    ) -> Result<Value, BlueprintError> {
        if matches!(request.method, Operation::Refresh) {
            let paths = request.input["paths"]
                .as_array()
                .map(|paths| {
                    paths
                        .iter()
                        .filter_map(|path| path.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            self.refreshes.lock().expect("refresh log").push(paths);
        }
        self.inner.execute(request, context)
    }
}

#[test]
fn a_save_burst_settles_into_at_most_one_refresh_per_event_kind() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_save_burst_settles_into_at_most_one_refresh_per_event_kind"
    )) {
        return;
    }
    let _serial = serial();
    let root = scratch("burst");
    fs::write(root.join("a.ts"), module(0)).expect("seed a");
    let operation = Arc::new(CountingOperation {
        inner: native_blueprint_operation(),
        refreshes: Mutex::new(Vec::new()),
    });
    let built = operation.dispatch(
        request(&root, "queue-seed", Operation::Build),
        CancellationToken::new(),
    );
    assert!(built.ok, "seed build failed: {:?}", built.error);
    operation.refreshes.lock().expect("refresh log").clear();

    let service = NativeService::new(operation.clone(), ServiceConfig::new(&root));
    service.start().expect("start");
    sleep(Duration::from_millis(200));

    for write in 0..100 {
        fs::write(root.join("a.ts"), module(write)).expect("save a");
    }
    for name in ["b", "c", "d", "e", "f"] {
        fs::write(root.join(format!("{name}.ts")), module(1)).expect("create file");
    }

    let mut quiet = 0;
    for _ in 0..200 {
        let status = service.supervise();
        assert_eq!(
            status,
            ServiceStatus::Running,
            "the refresh failed: {:?}",
            service.last_error()
        );
        let seen = operation.refreshes.lock().expect("refresh log").len();
        quiet = if seen > 0 { quiet + 1 } else { 0 };
        if quiet >= 20 {
            break;
        }
        sleep(Duration::from_millis(25));
    }

    let refreshes = operation.refreshes.lock().expect("refresh log").clone();
    assert!(
        !refreshes.is_empty() && refreshes.len() <= 2,
        "106 changes made {} refreshes: {refreshes:?}",
        refreshes.len()
    );
    let mut paths: Vec<String> = refreshes.into_iter().flatten().collect();
    paths.sort();
    assert_eq!(
        paths,
        ["a.ts", "b.ts", "c.ts", "d.ts", "e.ts", "f.ts"],
        "every changed path is refreshed once"
    );
    service.drain().expect("drain");
}
