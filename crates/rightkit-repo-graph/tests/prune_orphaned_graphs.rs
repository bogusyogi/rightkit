//! A graph whose repository was deleted is pruned; a live one, the kept one and a young one stay
//! (blueprint-oss-gap, size: prune superseded graphs).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_db::rusqlite::Connection;
use rightkit_repo_graph::store::open_store;

use rightkit_repo_graph::api::{BlueprintApi, BlueprintRequest};
use rightkit_repo_graph::graph_dir::{
    findings_baselines_dir, graph_dir, prune_orphaned_graphs, set_state_root,
    WORKFLOW_CHECKOUT_MARKER,
};
use rightkit_repo_graph::{model::Operation, native_blueprint_operation, CancellationToken};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-prune-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn shared_state() -> PathBuf {
    static STATE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let state = STATE.get_or_init(|| scratch("state")).clone();
    assert!(set_state_root(state.clone()));
    state
}

fn repository(parent: &Path, name: &str) -> PathBuf {
    let root = parent.join(name);
    fs::create_dir_all(&root).expect("repository dir");
    fs::write(
        root.join("main.ts"),
        "export function f(): number {\n  return 1;\n}\n",
    )
    .expect("write module");
    root
}

fn build(root: &Path) {
    let request = BlueprintRequest::new(
        "prune-build",
        Operation::Build,
        root.to_string_lossy().into_owned(),
    );
    let response = native_blueprint_operation().dispatch(request, CancellationToken::new());
    assert!(response.ok, "build failed: {:?}", response.error);
    assert!(graph_dir(root).join("graph.db").is_file());
}

fn state_dir_of(root: &Path) -> PathBuf {
    graph_dir(root).parent().expect("state dir").to_path_buf()
}

fn name_a_snapshot(root: &Path) {
    Connection::open(graph_dir(root).join("graph.db"))
        .expect("open graph")
        .execute(
            "INSERT INTO named_snapshot(name,repo_root,generation_id,manifest_digest,identity_json,created_ms) VALUES ('release','r','gen-x','d','{}',1)",
            [],
        )
        .expect("insert snapshot");
}

fn write_baseline(root: &Path) -> PathBuf {
    let baselines = findings_baselines_dir(root);
    fs::create_dir_all(&baselines).expect("baselines dir");
    fs::write(baselines.join("baseline.json"), "{}").expect("write baseline");
    baselines.join("baseline.json")
}

#[test]
fn a_deleted_repositorys_graph_is_pruned_and_every_other_graph_stays() {
    let parent = scratch("repos");
    let volume = scratch("volume");
    let state = shared_state();
    let live = repository(&parent, "live");
    let gone = repository(&parent, "gone");
    let kept = repository(&parent, "kept");
    let noted = repository(&parent, "noted");
    let snapshotted = repository(&parent, "snapshotted");
    let unmounted = repository(&volume, "volume-repo");
    for root in [&live, &gone, &kept, &noted, &snapshotted, &unmounted] {
        build(root);
    }
    name_a_snapshot(&snapshotted);
    let baseline = write_baseline(&noted);
    let unmounted_state = state_dir_of(&unmounted);
    let gone_state = state_dir_of(&gone);
    let live_state = state_dir_of(&live);
    let kept_state = state_dir_of(&kept);
    let noted_state = state_dir_of(&noted);
    let snapshotted_state = state_dir_of(&snapshotted);
    for root in [&gone, &kept, &noted, &snapshotted] {
        fs::remove_dir_all(root).expect("delete the repository");
    }
    fs::remove_dir_all(&volume).expect("unmount the volume");

    let young = prune_orphaned_graphs(
        &state,
        Duration::from_secs(3600),
        Duration::MAX,
        &kept_state,
    );
    assert!(
        young.removed.is_empty(),
        "a graph written just now is not removed"
    );
    assert!(gone_state.exists());

    let held = rightkit_fs::Lease::try_acquire(
        &gone_state.join("graph").join("construction.lease"),
        &rightkit_fs::LeaseOptions::new(Duration::from_secs(60)),
    )
    .expect("take the build lease")
    .acquired()
    .expect("the build lease is free");
    let building = prune_orphaned_graphs(&state, Duration::ZERO, Duration::MAX, &kept_state);
    assert_eq!(
        building.removed,
        vec![noted_state.join("graph")],
        "a graph whose build lease is held stays; an orphan with findings baselines loses only its graph"
    );
    assert!(gone_state.join("graph").join("graph.db").is_file());
    assert!(baseline.is_file(), "findings baselines are never pruned");
    drop(held);

    let report = prune_orphaned_graphs(&state, Duration::ZERO, Duration::MAX, &kept_state);
    assert_eq!(report.removed, vec![gone_state.clone()]);
    assert!(report.bytes_freed > 0, "the freed size is reported");
    assert!(
        !gone_state.exists(),
        "the deleted repository's graph is gone"
    );
    assert!(live_state.join("graph").join("graph.db").is_file());
    assert!(kept_state.exists(), "the kept graph is never removed");
    assert!(
        unmounted_state.exists(),
        "a root whose parent is missing is not taken for a deleted checkout"
    );
    assert!(
        snapshotted_state.join("graph").join("graph.db").is_file(),
        "an orphan whose store holds a user-named snapshot stays whole"
    );

    let again = prune_orphaned_graphs(&state, Duration::ZERO, Duration::MAX, &kept_state);
    assert!(again.removed.is_empty(), "a second prune removes nothing");
}

#[test]
fn an_idle_workflow_checkouts_graph_is_pruned_while_its_checkout_exists() {
    let parent = scratch("wf-repos");
    let state = shared_state();
    let workflow = repository(&parent, "e064");
    let ordinary = repository(&parent, "wf_ordinary");
    let kept_workflow = repository(&parent, "kept");
    let snapshotted = repository(&parent, "snapshot");
    for root in [&workflow, &ordinary, &kept_workflow, &snapshotted] {
        build(root);
    }
    for root in [&workflow, &kept_workflow, &snapshotted] {
        fs::write(root.join(WORKFLOW_CHECKOUT_MARKER), "").expect("mark the workflow checkout");
    }
    name_a_snapshot(&snapshotted);
    let snapshotted_state = state_dir_of(&snapshotted);
    let workflow_state = state_dir_of(&workflow);
    let ordinary_state = state_dir_of(&ordinary);
    let kept_state = state_dir_of(&kept_workflow);
    let baseline = write_baseline(&workflow);

    let young = prune_orphaned_graphs(
        &state,
        Duration::MAX,
        Duration::from_secs(3600),
        &kept_state,
    );
    assert!(young.removed.is_empty(), "a workflow graph in use stays");

    let report = prune_orphaned_graphs(&state, Duration::MAX, Duration::ZERO, &kept_state);
    assert_eq!(report.removed, vec![workflow_state.join("graph")]);
    assert!(report.bytes_freed > 0);
    assert!(workflow.exists(), "the checkout itself is untouched");
    assert!(
        baseline.is_file(),
        "findings baselines are not derived from source and stay"
    );
    assert!(
        ordinary_state.join("graph").join("graph.db").is_file(),
        "a checkout without the marker is not subject to the workflow rule, whatever its name"
    );
    assert!(
        kept_state.join("graph").join("graph.db").is_file(),
        "the kept workflow graph stays"
    );
    assert!(
        snapshotted_state.join("graph").join("graph.db").is_file(),
        "a user-named snapshot cannot be rebuilt, so its store stays"
    );
}

#[test]
fn named_snapshots_of_every_generation_survive_a_writer_open() {
    let parent = scratch("snap-repos");
    let _state = shared_state();
    let root = repository(&parent, "snap");
    build(&root);
    let db = graph_dir(&root).join("graph.db");
    let live: String = {
        let connection = Connection::open(&db).expect("open graph");
        connection
            .query_row(
                "SELECT json_extract(value,'$.generationId') FROM generation WHERE key='manifest'",
                [],
                |row| row.get(0),
            )
            .expect("live generation id")
    };
    {
        let connection = Connection::open(&db).expect("open graph");
        for (name, generation, created) in [
            ("oldest", "gen-oldest", 1),
            ("older", "gen-older", 2),
            ("previous-a", "gen-previous", 3),
            ("previous-b", "gen-previous", 4),
            ("live-a", live.as_str(), 5),
            ("live-newest", live.as_str(), 9),
        ] {
            connection
                .execute(
                    "INSERT INTO named_snapshot(name,repo_root,generation_id,manifest_digest,identity_json,created_ms) VALUES (?1,'r',?2,'d','{}',?3)",
                    (name, generation, created),
                )
                .expect("insert snapshot");
        }
    }
    drop(open_store(Some(&db)).expect("reopen the writer"));
    let connection = Connection::open(&db).expect("open graph");
    let mut statement = connection
        .prepare("SELECT name FROM named_snapshot ORDER BY name")
        .expect("prepare");
    let names: Vec<String> = statement
        .query_map([], |row| row.get(0))
        .expect("query")
        .map(|row| row.expect("row"))
        .collect();
    assert_eq!(
        names,
        vec![
            "live-a",
            "live-newest",
            "older",
            "oldest",
            "previous-a",
            "previous-b"
        ]
    );
}
