//! A folder's age is the newest write anywhere inside it: its own time does not move when a file
//! deep inside is written.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, SystemTime};

use rightkit_disk_cleanup::cleanup_scan::{BinLookup, CleanupRule, Request, apply_run_with_rules};

#[test]
fn a_recent_write_deep_inside_keeps_an_old_folder() {
    let home = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("rk-deep-age-{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    let item = home.join("cache/item");
    fs::create_dir_all(item.join("inner")).expect("folders");
    fs::write(item.join("inner/fresh"), "written now").expect("file");
    let old = SystemTime::now() - Duration::from_secs(40 * 86_400);
    for folder in [item.join("inner"), item.clone()] {
        fs::File::open(folder)
            .expect("folder")
            .set_modified(old)
            .expect("age it");
    }
    let rule: CleanupRule = serde_json::from_value(serde_json::json!({
        "id": "test.item", "name": "Test cache", "category": "Test", "risk": "safe",
        "paths": [item.to_string_lossy()], "liveness": "age", "min_age_days": 30,
        "platforms": [std::env::consts::OS], "os": [std::env::consts::OS],
        "reason": "Rebuilt when needed", "action": "Move to Trash"
    }))
    .expect("rule");
    let md = fs::symlink_metadata(&item).expect("metadata");
    let request = Request {
        rule_id: "test.item".into(),
        path: item.to_string_lossy().into_owned(),
        dev: md.dev().to_string(),
        ino: md.ino().to_string(),
    };
    let mut moved = Vec::new();
    apply_run_with_rules(
        &home,
        &[request],
        &mut || Ok(Vec::new()),
        &[rule],
        None,
        None,
        &mut |path| {
            moved.push(path.to_path_buf());
            Err("recorded only".to_string())
        },
        &mut |_| BinLookup::Missing,
    )
    .expect("apply");
    assert!(
        moved.is_empty(),
        "a folder written inside just now was moved"
    );
    let _ = fs::remove_dir_all(&home);
}
