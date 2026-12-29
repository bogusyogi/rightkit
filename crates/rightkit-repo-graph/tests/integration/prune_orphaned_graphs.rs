//! A graph whose repository was deleted is pruned; a live one, the kept one and a young one stay
//! (blueprint-oss-gap, size: prune superseded graphs). A set-aside store goes once the store that
//! replaced it holds what it held.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_db::rusqlite::Connection;
use rightkit_repo_graph::store::open_store;

use rightkit_repo_graph::api::{BlueprintApi, BlueprintRequest};
use rightkit_repo_graph::graph_dir::{
    findings_baselines_dir, graph_dir, prune_orphaned_graphs, retire_legacy_graph, set_state_root,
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
    let mut request = BlueprintRequest::new(
        "prune-build",
        Operation::Build,
        root.to_string_lossy().into_owned(),
    );
    request.deadline_ms = rightkit_repo_graph::model::MAX_DEADLINE_MS;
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

fn absent_volume() -> PathBuf {
    let name = format!("rk-prune-absent-{}", std::process::id());
    if cfg!(windows) {
        ('D'..='Z')
            .rev()
            .map(|letter| PathBuf::from(format!("{letter}:\\")))
            .find(|drive| matches!(drive.try_exists(), Ok(false)))
            .expect("a free drive letter")
    } else if cfg!(target_os = "macos") {
        Path::new("/Volumes").join(name)
    } else {
        Path::new("/").join(name)
    }
}

fn volume_record(root: &Path) -> PathBuf {
    graph_dir(root).join("volume.id")
}

fn move_to_absent_volume(root: &Path) {
    fs::write(volume_record(root), "another-volume").expect("record another volume");
    let stored = serde_json::to_string(&absent_volume().join("checkout").to_string_lossy())
        .expect("encode the root");
    Connection::open(graph_dir(root).join("graph.db"))
        .expect("open graph")
        .execute(
            "UPDATE generation SET value = ?1 WHERE key = 'repoRoot'",
            [stored],
        )
        .expect("rewrite the stored root");
}

fn copy_store(from: &Path, to: &Path) {
    Connection::open(from)
        .expect("open graph")
        .execute("VACUUM INTO ?1", [to.to_string_lossy().into_owned()])
        .expect("copy the store");
}

fn set_aside_stores(graph: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(graph)
        .expect("read graph dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.starts_with("graph.db.replaced-"))
        .filter(|name| !name.ends_with("-wal") && !name.ends_with("-shm"))
        .collect();
    names.sort();
    names
}

fn write_baseline(root: &Path) -> PathBuf {
    let baselines = findings_baselines_dir(root);
    fs::create_dir_all(&baselines).expect("baselines dir");
    fs::write(baselines.join("baseline.json"), "{}").expect("write baseline");
    baselines.join("baseline.json")
}

#[test]
fn a_deleted_repositorys_graph_is_pruned_and_every_other_graph_stays() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_deleted_repositorys_graph_is_pruned_and_every_other_graph_stays"
    )) {
        return;
    }
    let parent = scratch("repos");
    let tree = scratch("tree");
    let state = shared_state();
    let live = repository(&parent, "live");
    let gone = repository(&parent, "gone");
    let kept = repository(&parent, "kept");
    let noted = repository(&parent, "noted");
    let snapshotted = repository(&parent, "snapshotted");
    let nested = repository(&tree, "nested");
    let remounted = repository(&tree, "remounted");
    let unrecorded = repository(&tree, "unrecorded");
    let offline = repository(&parent, "offline");
    for root in [
        &live,
        &gone,
        &kept,
        &noted,
        &snapshotted,
        &nested,
        &remounted,
        &unrecorded,
        &offline,
    ] {
        build(root);
    }
    assert_eq!(
        volume_record(&nested).is_file(),
        cfg!(any(windows, target_os = "macos")),
        "a build records the repository's volume where one can be told"
    );
    fs::write(volume_record(&remounted), "another-volume").expect("record another volume");
    let _ = fs::remove_file(volume_record(&unrecorded));
    name_a_snapshot(&snapshotted);
    let baseline = write_baseline(&noted);
    let nested_state = state_dir_of(&nested);
    let offline_state = state_dir_of(&offline);
    let remounted_state = state_dir_of(&remounted);
    let unrecorded_state = state_dir_of(&unrecorded);
    move_to_absent_volume(&offline);
    let gone_state = state_dir_of(&gone);
    let live_state = state_dir_of(&live);
    let kept_state = state_dir_of(&kept);
    let noted_state = state_dir_of(&noted);
    let snapshotted_state = state_dir_of(&snapshotted);
    for root in [&gone, &kept, &noted, &snapshotted] {
        fs::remove_dir_all(root).expect("delete the repository");
    }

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
    fs::remove_dir_all(&tree).expect("delete the whole tree");

    let report = prune_orphaned_graphs(&state, Duration::ZERO, Duration::MAX, &kept_state);
    let volume_rule = cfg!(any(windows, target_os = "macos"));
    let mut expected = vec![gone_state.clone()];
    if volume_rule {
        expected.push(nested_state.clone());
    }
    expected.sort();
    let mut removed = report.removed.clone();
    removed.sort();
    assert_eq!(removed, expected);
    assert!(report.bytes_freed > 0, "the freed size is reported");
    assert!(
        !gone_state.exists(),
        "the deleted repository's graph is gone"
    );
    assert!(live_state.join("graph").join("graph.db").is_file());
    assert!(kept_state.exists(), "the kept graph is never removed");
    assert_eq!(
        nested_state.exists(),
        !volume_rule,
        "a deleted tree on a present volume goes; where no volume can be told, a missing parent keeps it"
    );
    assert!(
        remounted_state.exists(),
        "a path now answered by another volume, as after an unmount, is not a deleted checkout"
    );
    assert!(
        unrecorded_state.exists(),
        "a graph without a volume record still needs its parent"
    );
    assert!(
        offline_state.exists(),
        "a root on an absent volume is not taken for a deleted checkout"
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
    if !crate::alone(concat!(
        module_path!(),
        "::an_idle_workflow_checkouts_graph_is_pruned_while_its_checkout_exists"
    )) {
        return;
    }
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
    if !crate::alone(concat!(
        module_path!(),
        "::named_snapshots_of_every_generation_survive_a_writer_open"
    )) {
        return;
    }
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

#[test]
fn a_set_aside_store_is_deleted_once_its_replacement_holds_what_it_held() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_set_aside_store_is_deleted_once_its_replacement_holds_what_it_held"
    )) {
        return;
    }
    shared_state();
    let parent = scratch("swap-repos");
    let state = scratch("swap-state");
    let swapped = repository(&parent, "swapped");
    build(&swapped);
    name_a_snapshot(&swapped);
    let graph = graph_dir(&swapped);
    Connection::open(graph.join("graph.db"))
        .expect("open graph")
        .execute(
            "UPDATE generation SET value = '{\"id\":\"native-rust\",\"version\":\"0\"}' WHERE key = 'provider'",
            [],
        )
        .expect("age the store");
    fs::write(graph.join("graph.db.replaced-1"), "not a database").expect("unreadable store");
    build(&swapped);
    let receipts =
        fs::read_to_string(graph.join("full-constructions.jsonl")).expect("construction receipts");
    let set_aside = receipts
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|row| row["phase"] == "succeeded")
        .find_map(|row| row["evidence"]["quarantinedTo"].as_str().map(PathBuf::from))
        .expect("the rebuild set the old store aside");
    assert!(set_aside.to_string_lossy().contains("graph.db.replaced-"));
    assert!(!set_aside.exists(), "the set-aside store is deleted");
    assert_eq!(
        set_aside_stores(&graph),
        vec!["graph.db.replaced-1"],
        "the published build deletes what it set aside and keeps what it cannot read"
    );

    let swapped_state = state.join("blueprint").join("swapped");
    let leftover = swapped_state.join("graph");
    let interrupted = swapped_state.join(".pruning-1");
    fs::create_dir_all(&leftover).expect("graph dir");
    fs::create_dir_all(&interrupted).expect("interrupted prune");
    fs::write(interrupted.join("graph.db"), "half deleted").expect("leftover file");
    for name in [
        "graph.db",
        "graph.db.replaced-2",
        "graph.db.replaced-3",
        "graph.db.replaced-4",
    ] {
        copy_store(&graph.join("graph.db"), &leftover.join(name));
    }
    fs::write(leftover.join("graph.db.replaced-1"), "not a database").expect("unreadable store");
    Connection::open(leftover.join("graph.db.replaced-3"))
        .expect("open set-aside store")
        .execute(
            "INSERT INTO named_snapshot(name,repo_root,generation_id,manifest_digest,identity_json,created_ms) VALUES ('only-here','r','gen-y','d','{}',2)",
            [],
        )
        .expect("insert snapshot");

    Connection::open(leftover.join("graph.db.replaced-4"))
        .expect("open set-aside store")
        .execute(
            "UPDATE meta SET value = '99' WHERE key = 'schema_version'",
            [],
        )
        .expect("a newer schema");
    let sidecars = ["-wal", "-shm", "-journal"]
        .map(|suffix| leftover.join(format!("graph.db.replaced-2{suffix}")));
    for sidecar in &sidecars {
        fs::write(sidecar, "").expect("sidecar");
    }
    let prune = || prune_orphaned_graphs(&state, Duration::MAX, Duration::MAX, &swapped_state);
    let set_complete = |complete: &str| {
        Connection::open(leftover.join("graph.db"))
            .expect("open graph")
            .execute(
                "UPDATE generation SET value = json_set(value, '$.complete', json(?1)) WHERE key = 'manifest'",
                [complete],
            )
            .expect("mark the generation");
    };
    let set_aside_2 = leftover.join("graph.db.replaced-2");

    let held = rightkit_fs::Lease::try_acquire(
        &leftover.join("construction.lease"),
        &rightkit_fs::LeaseOptions::new(Duration::from_secs(60)),
    )
    .expect("take the build lease")
    .acquired()
    .expect("the build lease is free");
    assert_eq!(prune().removed, vec![interrupted]);
    assert!(set_aside_2.is_file(), "a held build lease blocks the sweep");
    drop(held);

    set_complete("false");
    assert!(prune().removed.is_empty());
    assert!(
        set_aside_2.is_file(),
        "an incomplete generation replaces nothing"
    );
    set_complete("true");

    let report = prune();
    assert_eq!(report.removed, vec![set_aside_2]);
    assert!(report.bytes_freed > 0);
    for sidecar in &sidecars {
        assert!(!sidecar.exists(), "{} stays", sidecar.display());
    }
    assert_eq!(
        set_aside_stores(&leftover),
        vec![
            "graph.db.replaced-1",
            "graph.db.replaced-3",
            "graph.db.replaced-4"
        ],
        "an unreadable store, a newer one and one holding a snapshot the live store lacks stay"
    );
}

fn named(db: &Path) -> Vec<String> {
    let connection = Connection::open(db).expect("open graph");
    let mut statement = connection
        .prepare("SELECT name FROM named_snapshot ORDER BY name")
        .expect("prepare");
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query");
    rows.map(|row| row.expect("row")).collect()
}

#[test]
fn retiring_a_legacy_graph_keeps_its_named_snapshots() {
    if !crate::alone(concat!(
        module_path!(),
        "::retiring_a_legacy_graph_keeps_its_named_snapshots"
    )) {
        return;
    }
    shared_state();
    let parent = scratch("legacy-repos");
    let root = repository(&parent, "legacy");
    build(&root);
    let current = graph_dir(&root).join("graph.db");
    let legacy = root.join(".agent").join("graph");
    fs::create_dir_all(&legacy).expect("legacy dir");

    // A snapshot only the legacy store holds moves to the current store.
    name_a_snapshot(&root);
    copy_store(&current, &legacy.join("graph.db"));
    copy_store(&current, &legacy.join("graph.db.corrupt-1"));
    fs::write(legacy.join("graph.db.replaced-2"), "not a database").expect("unreadable store");
    Connection::open(&current)
        .expect("open graph")
        .execute("DELETE FROM named_snapshot", [])
        .expect("forget it");

    retire_legacy_graph(&root);

    assert_eq!(named(&current), vec!["release"]);
    assert!(
        !legacy.join("graph.db").exists(),
        "the legacy graph is gone"
    );
    assert!(!legacy.join("graph.db.corrupt-1").exists());
    assert!(
        legacy.join("graph.db.replaced-2").is_file(),
        "what cannot be read stays"
    );

    // A name the current store uses for another snapshot keeps the legacy store.
    copy_store(&current, &legacy.join("graph.db"));
    Connection::open(&current)
        .expect("open graph")
        .execute("UPDATE named_snapshot SET generation_id='gen-y'", [])
        .expect("same name, other snapshot");

    retire_legacy_graph(&root);

    assert_eq!(named(&legacy.join("graph.db")), vec!["release"]);
}

fn backdate(dir: &Path, at: std::time::SystemTime) {
    for entry in fs::read_dir(dir).expect("read dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            backdate(&path, at);
        } else {
            fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .and_then(|file| file.set_modified(at))
                .expect("backdate");
        }
    }
}

#[test]
fn a_long_idle_graph_nothing_names_is_pruned() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_long_idle_graph_nothing_names_is_pruned"
    )) {
        return;
    }
    shared_state();
    let state = scratch("idle-state");
    let blueprint = state.join("blueprint");
    let old = blueprint.join("old").join("graph");
    let young = blueprint.join("young").join("graph");
    let doubtful = blueprint.join("doubtful").join("graph");
    for graph in [&old, &young, &doubtful] {
        fs::create_dir_all(graph).expect("graph dir");
        fs::write(graph.join("full-constructions.jsonl"), "{}").expect("receipts");
    }
    fs::write(doubtful.join("graph.db"), "not a database").expect("unreadable store");
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(100 * 24 * 60 * 60);
    backdate(&old, long_ago);
    backdate(&doubtful, long_ago);

    prune_orphaned_graphs(
        &state,
        Duration::MAX,
        Duration::MAX,
        &blueprint.join("kept"),
    );

    assert!(!blueprint.join("old").exists());
    assert!(young.is_dir(), "a recent one stays");
    assert!(doubtful.is_dir(), "a store that cannot be read stays");
}
