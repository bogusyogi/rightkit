use std::path::Path;

use rightkit_social_store::{ChannelStore, StoreBackups, METHODS, SCHEMA_VERSION, WRITE_METHODS};
use serde_json::{json, Value};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn main() {
    let store = ChannelStore {
        db_file: "channels.db",
        publish_jobs: |_| Ok(()),
    };
    let backups = StoreBackups {
        store,
        snapshot_file: "snapshot.db",
        manifest_file: "manifest.json",
        receipt_dir: "receipts",
        manifest_format: "consumer.backup.v1",
        receipt_format: "consumer.receipt.v1",
        engine_version: "0.0.0",
    };
    let root = std::env::temp_dir().join("rightkit-social-store-consumer-absent");
    check("the schema is at version 44", SCHEMA_VERSION == 44);
    check(
        "the database sits under the store directory",
        store.db_path(Path::new("root")) == Path::new("root").join("channels.db"),
    );
    check(
        "an unknown method is refused",
        matches!(
            backups.dispatch(&root, "store.nope", Value::Null),
            Err(("unknown_method", _))
        ),
    );
    check(
        "a relative backup directory is refused",
        matches!(
            backups.dispatch(&root, "store.backup_verify", json!({ "dir": "relative" })),
            Err(("bad_input", _))
        ),
    );
    check(
        "a store that was never restored has no receipts",
        matches!(
            backups.dispatch(&root, "store.restore_receipts", Value::Null),
            Ok(value) if value["receipts"] == json!([])
        ),
    );
    check(
        "every writing method is routed",
        WRITE_METHODS.iter().all(|method| METHODS.contains(method)),
    );
}
