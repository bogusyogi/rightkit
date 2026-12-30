//! Past breakages of cleanup recovery and Undo.

use super::*;

/// The temporary folder by its own path: a Mac names it through a link, and the safety record refuses links.
fn temporary() -> PathBuf {
    let folder = std::env::temp_dir();
    if cfg!(unix) {
        folder.canonicalize().unwrap()
    } else {
        folder
    }
}

/// A new, empty folder for one test.
fn scratch(name: &str) -> PathBuf {
    let dir = temporary().join(format!("rk-cleanup-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// An Undo that died after its intent must not lose the item
/// when something else has since taken its name: the Trash still holds it.
#[cfg(unix)]
#[test]
fn an_interrupted_undo_keeps_the_item_that_is_still_in_the_trash() {
    let dir = scratch("undo");
    let path = dir.join("cache");
    fs::write(&path, "new file with the old name").unwrap();
    let item = ActivityItem {
        path: path.to_string_lossy().into_owned(),
        trash_path: None,
        bytes: 1,
        restored: false,
        identity: Some((u64::MAX, u64::MAX)),
        is_dir: Some(false),
        file_size: None,
        modified: None,
        trash_window: None,
        interrupted: None,
    };
    let entry = RunItem {
        item,
        state: ItemState::RestoreIntent,
        reason: None,
        at: 0,
    };
    let settled = settle_restore(
        &entry,
        &mut |_| BinLookup::Found {
            trash_path: None,
            deleted_at: 0,
        },
        false,
    );
    let (state, item, reason) = settled.expect("the Undo is settled");
    assert!(state == ItemState::Moved, "still restorable: {reason:?}");
    assert_eq!(item.interrupted, None);
}

/// One run whose record cannot be read is a warning, not a failed recovery.
#[test]
fn a_damaged_run_record_does_not_stop_recovery() {
    let home = scratch("damaged");
    drop(RunJournal::start(&home, "1", None).unwrap());
    let records = state_dir(&home).join(JOURNAL_NAMESPACE);
    let mut damaged = 0;
    for entry in fs::read_dir(&records).unwrap() {
        let file = entry.unwrap().path();
        if fs::read_to_string(&file).is_ok_and(|body| body.contains("run_id")) {
            fs::write(&file, "not a record").unwrap();
            damaged += 1;
        }
    }
    assert_eq!(damaged, 1);
    let recovered =
        reconcile(&home, &mut |_| BinLookup::Unknown).expect("recovery goes on past a damaged run");
    assert_eq!(recovered.warnings.len(), 1, "{:?}", recovered.warnings);
}

/// The move is crash-safe only if its intent is on disk before the item is touched.
#[cfg(unix)]
#[test]
fn the_intent_is_on_disk_before_the_item_moves() {
    let home = scratch("intent");
    let target = home.join("junk-cache");
    fs::write(&target, "x").unwrap();
    let (dev, ino) = identity(&target.symlink_metadata().unwrap());
    let rule: CleanupRule = serde_json::from_value(serde_json::json!({
        "id": "test-junk", "name": "Junk", "category": "test", "risk": "safe",
        "paths": [target.to_string_lossy()], "liveness": "age",
        "reason": "test", "action": "trash", "os": [std::env::consts::OS],
        "platforms": [std::env::consts::OS],
    }))
    .unwrap();
    let request = Request {
        rule_id: "test-junk".into(),
        path: target.to_string_lossy().into_owned(),
        dev: dev.to_string(),
        ino: ino.to_string(),
    };
    let mut on_disk = Vec::new();
    let applied = apply_run_with_rules(
        &home,
        &[request],
        &mut || Ok(vec!["init".to_string()]),
        &[rule],
        None,
        Some("5"),
        &mut |path| {
            let store = open_store(&home).map_err(|e| e.to_string())?;
            on_disk = read_run(&store, "5")
                .map_err(|e| e.to_string())?
                .map(|(run, _)| run.items.iter().map(|e| e.state).collect())
                .unwrap_or_default();
            fs::remove_file(path).map_err(|e| e.to_string())
        },
        &mut |_| BinLookup::Unknown,
    )
    .unwrap();
    assert_eq!(applied.moved_items, 1, "{:?}", applied.skipped);
    assert!(
        on_disk == [ItemState::Intent],
        "the record held no intent when the item moved ({} items)",
        on_disk.len()
    );
}

/// Undo puts back the item that was moved, never whatever now has its place in the Trash. Windows has no `.Trash`.
#[cfg(unix)]
#[test]
fn undo_leaves_a_different_item_at_the_trash_location() {
    let home = temporary().join(format!("rk-undo-identity-{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(&home).unwrap();
    let target = home.join("junk-cache");
    fs::write(&target, "mine").unwrap();
    fs::create_dir(home.join(".Trash")).unwrap();
    let (dev, ino) = identity(&target.symlink_metadata().unwrap());
    let rule: CleanupRule = serde_json::from_value(serde_json::json!({
        "id": "test-junk", "name": "Junk", "category": "test", "risk": "safe",
        "paths": [target.to_string_lossy()], "liveness": "age",
        "reason": "test", "action": "trash", "os": [std::env::consts::OS],
        "platforms": [std::env::consts::OS],
    }))
    .unwrap();
    let request = Request {
        rule_id: "test-junk".into(),
        path: target.to_string_lossy().into_owned(),
        dev: dev.to_string(),
        ino: ino.to_string(),
    };
    let applied = apply_run_with_rules(
        &home,
        &[request],
        &mut || Ok(vec!["init".to_string()]),
        &[rule],
        None,
        None,
        &mut |path| trash_by_rename(&home, path),
        &mut |_| BinLookup::Unknown,
    )
    .unwrap();
    let id = applied
        .activity_id
        .unwrap_or_else(|| panic!("nothing moved: {:?}", applied.skipped));
    let trashed = home.join(".Trash/junk-cache");
    // Another item takes that place. The first is kept, so its inode is not reused.
    fs::rename(&trashed, home.join("kept")).unwrap();
    fs::write(&trashed, "someone else's").unwrap();

    let undone = restore(&home, &id).unwrap();

    assert_eq!(undone.restored_items, 0, "Undo restored a different item");
    assert!(!target.exists(), "Undo restored a different item");
    assert_eq!(fs::read_to_string(&trashed).unwrap(), "someone else's");
    fs::remove_dir_all(&home).unwrap();
}
