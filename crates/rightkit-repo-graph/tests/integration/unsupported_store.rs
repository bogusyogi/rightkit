//! A graph store this build cannot use is set aside and built again, never a failed build and
//! never read as current.
//!
//! Each build runs in its own process (this test binary re-run for one step), as Membrane runs
//! them: inside one process a second build can answer from the generation left in memory.

use std::fs;
use std::path::{Path, PathBuf};

use rightkit_db::rusqlite::Connection;
use rightkit_repo_graph::graph_dir::{graph_db_path, set_state_root};
use rightkit_repo_graph::{cli, model::Operation};

const ROOT: &str = "RK_UNSUPPORTED_ROOT";
const STATE: &str = "RK_UNSUPPORTED_STATE";

/// The child side of [`build`]; does nothing when run as an ordinary test.
#[test]
fn child_build() {
    let (Ok(root), Ok(state)) = (std::env::var(ROOT), std::env::var(STATE)) else {
        return;
    };
    assert!(set_state_root(PathBuf::from(state)));
    let response = cli::run_one_shot("unsupported-store", Operation::Build, root, Some(60_000));
    assert!(response.ok, "build failed: {:?}", response.error);
}

fn build(root: &Path, state: &Path) {
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "unsupported_store::child_build",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(ROOT, root)
        .env(STATE, state)
        .output()
        .expect("run child build");
    assert!(
        output.status.success(),
        "build step failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn state_dir() -> PathBuf {
    static STATE_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    STATE_DIR
        .get_or_init(|| {
            let state = std::env::temp_dir().join(format!("rk-unsupported-{}", std::process::id()));
            let _ = fs::remove_dir_all(&state);
            fs::create_dir_all(&state).expect("state dir");
            assert!(set_state_root(state.clone()));
            state
        })
        .clone()
}

fn value(db: &Path, sql: &str) -> Option<String> {
    Connection::open(db)
        .expect("open store")
        .query_row(sql, [], |row| row.get(0))
        .ok()
}

/// Builds a fixture, damages its store with `damage`, builds again and checks that the store is
/// current. Returns the store path.
fn rebuilt_after(name: &str, damage: &str, damaged_value: &str) -> PathBuf {
    let state = state_dir();
    let root = state.join(format!("repo-{name}"));
    fs::create_dir_all(&root).expect("repo");
    fs::write(root.join("a.ts"), "export function a() { return 1 }\n").expect("source");
    build(&root, &state);
    let db = graph_db_path(&root);
    let built = value(&db, damaged_value);
    assert!(built.is_some(), "the fixture store holds {damaged_value}");
    Connection::open(&db)
        .expect("open store")
        .execute_batch(damage)
        .expect("damage the store");
    assert_ne!(value(&db, damaged_value), built);

    build(&root, &state);

    assert_eq!(value(&db, damaged_value), built, "the store is current");
    db
}

#[test]
fn a_store_from_a_newer_schema_is_set_aside_and_rebuilt() {
    let version = "SELECT value FROM meta WHERE key='schema_version'";
    let db = rebuilt_after(
        "newer",
        "UPDATE meta SET value='999' WHERE key='schema_version'",
        version,
    );
    // This build cannot read it, so it is kept whole beside the new store.
    let kept: Vec<PathBuf> = fs::read_dir(db.parent().expect("store dir"))
        .expect("list store dir")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with("graph.db.replaced-")
                && !name.ends_with("-wal")
                && !name.ends_with("-shm")
        })
        .collect();
    assert_eq!(kept.len(), 1, "the newer store is set aside: {kept:?}");
    assert_eq!(value(&kept[0], version).as_deref(), Some("999"));
}

#[test]
fn a_graph_of_an_older_schema_is_rebuilt() {
    rebuilt_after(
        "older-graph",
        "UPDATE generation SET value='0' WHERE key='schemaVersion'",
        "SELECT value FROM generation WHERE key='schemaVersion'",
    );
}

#[test]
fn a_graph_without_provider_metadata_is_not_read_as_current() {
    rebuilt_after(
        "no-provider",
        "DELETE FROM generation WHERE key='provider'",
        "SELECT value FROM generation WHERE key='provider'",
    );
}
