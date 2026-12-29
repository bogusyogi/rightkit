//! An older graph store is set aside and rebuilt; what only it holds must survive that.

use rightkit_db::rusqlite::Connection;
use rightkit_repo_graph::store::{open_store, read_named_snapshots, restore_named_snapshots};

#[test]
fn a_schema_3_store_keeps_its_named_snapshots_for_the_rebuild() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_schema_3_store_keeps_its_named_snapshots_for_the_rebuild"
    )) {
        return;
    }
    let dir = std::env::temp_dir().join(format!("rk-older-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let old = dir.join("graph.db.replaced-3");
    Connection::open(&old)
        .and_then(|db| {
            db.execute_batch(
                "CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);
                 INSERT INTO meta VALUES('schema_version','3');
                 CREATE TABLE named_snapshot(name TEXT PRIMARY KEY,repo_root TEXT NOT NULL,generation_id TEXT NOT NULL,manifest_digest TEXT NOT NULL,identity_json TEXT NOT NULL,created_ms INTEGER NOT NULL);
                 INSERT INTO named_snapshot VALUES('before-release','/repo','g1','digest','{}',7);",
            )
        })
        .expect("a schema 3 store");

    let kept = read_named_snapshots(&old);
    let row = |generation: &str| {
        (
            "before-release".to_owned(),
            "/repo".to_owned(),
            generation.to_owned(),
            "digest".to_owned(),
            "{}".to_owned(),
            7,
        )
    };
    assert_eq!(kept, [row("g1")]);

    let new = dir.join("graph.db");
    let db = open_store(Some(&new)).expect("a new store");
    restore_named_snapshots(&db, &kept).expect("restore");
    restore_named_snapshots(&db, &[row("g2")]).expect("restore again");
    drop(db);
    assert_eq!(read_named_snapshots(&new), kept);

    let _ = std::fs::remove_dir_all(&dir);
}
