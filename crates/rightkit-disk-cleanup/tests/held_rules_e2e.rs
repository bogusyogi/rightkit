//! The `needs_admin` and `deep_recency` rule fields of rightkit#1530 at apply time. The trasher only
//! records what it is asked to move, and every path is inside a temporary home the test created.

use rightkit_disk_cleanup::cleanup_scan::{
    ApplyResult, BinLookup, CleanupRule, Request, apply_run_with_rules,
};
use std::fs;
use std::path::{Path, PathBuf};

struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("rk-cleanup-{tag}-{}", std::process::id()));
        fs::create_dir(&dir).expect("create the temporary home");
        // macOS reaches its temporary folder through a link.
        #[cfg(unix)]
        let dir = fs::canonicalize(dir).expect("resolve the temporary home");
        fs::create_dir_all(dir.join("cache").join("item")).unwrap();
        fs::write(dir.join("cache").join("item").join("entry"), b"data").unwrap();
        Self(dir)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rule(extra: serde_json::Value) -> CleanupRule {
    let mut rule = serde_json::json!({
        "id": "test.item",
        "name": "Test cache",
        "category": "Test",
        "risk": "safe",
        "paths": ["~/cache/item"],
        "liveness": "age",
        "owners": ["rk-cleanup-absent-owner"],
        "platforms": [std::env::consts::OS],
        "quiet_days": 30,
        "reason": "Rebuilt when needed",
        "action": "Move to Trash"
    });
    let fields = rule.as_object_mut().unwrap();
    fields.extend(extra.as_object().unwrap().clone());
    serde_json::from_value(rule).expect("a valid rule")
}

#[cfg(unix)]
fn identity(path: &Path) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    let md = fs::symlink_metadata(path).unwrap();
    (md.dev(), md.ino())
}

#[cfg(not(unix))]
fn identity(_path: &Path) -> (u64, u64) {
    (0, 0)
}

/// Applies `rule` to the home's item; returns the result and the paths handed to the trasher.
fn apply(home: &Home, rule: CleanupRule) -> (ApplyResult, Vec<PathBuf>) {
    let path = home.0.join("cache").join("item");
    let (dev, ino) = identity(&path);
    let request = Request {
        rule_id: rule.id.clone(),
        path: path.to_string_lossy().into_owned(),
        dev: dev.to_string(),
        ino: ino.to_string(),
    };
    let mut moved = Vec::new();
    let result = apply_run_with_rules(
        &home.0,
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
    (result, moved)
}

#[test]
fn a_rule_that_needs_admin_is_never_moved() {
    let home = Home::new("admin");
    let (result, moved) = apply(&home, rule(serde_json::json!({ "needs_admin": true })));
    assert!(moved.is_empty());
    assert_eq!(
        result.skipped[0].reason,
        "Needs administrator rights; not moved"
    );
}

#[test]
fn deep_recency_protects_an_item_with_a_recent_descendant() {
    let home = Home::new("recency");
    let (result, moved) = apply(&home, rule(serde_json::json!({ "deep_recency": true })));
    assert!(moved.is_empty());
    assert_eq!(result.skipped[0].reason, "Written recently; may be in use");

    // The same item under a rule without the field reaches the trasher.
    let (_, moved) = apply(&home, rule(serde_json::json!({})));
    assert_eq!(moved.len(), 1);
}

#[test]
fn bytes_are_measured_before_the_running_list_is_read() {
    let home = Home::new("measure-first");
    let path = home.0.join("cache").join("item");
    let (dev, ino) = identity(&path);
    let request = Request {
        rule_id: "test.item".to_string(),
        path: path.to_string_lossy().into_owned(),
        dev: dev.to_string(),
        ino: ino.to_string(),
    };
    let result = apply_run_with_rules(
        &home.0,
        &[request],
        &mut || {
            // Written after the measure, while the process list is read: not counted.
            fs::write(path.join("late"), vec![0u8; 1 << 20]).unwrap();
            Ok(Vec::new())
        },
        &[rule(serde_json::json!({}))],
        None,
        None,
        &mut |_| Ok(()),
        &mut |_| BinLookup::Missing,
    )
    .expect("apply");
    assert_eq!(result.moved_items, 1, "skipped: {:?}", result.skipped);
    assert!(
        result.moved_bytes < 1 << 20,
        "counted {} bytes",
        result.moved_bytes
    );
}
