//! Temp-file sweep on open, owner sidecars, foreign-file reporting, and `clear` accounting.

use rightkit_cache::{Config, DiskCache, Key};
use std::fs::{self, FileTimes};
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime};

/// A pid that belonged to a process which has now exited, so it is dead.
fn dead_pid() -> u32 {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .arg("no_such_test_filter_for_dead_pid")
        .spawn()
        .unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

fn owner_sidecar(tmp_file: &Path) -> std::path::PathBuf {
    let mut name = tmp_file.as_os_str().to_owned();
    name.push(".owner-pid");
    name.into()
}

fn age(path: &Path, by: Duration) {
    let when = SystemTime::now() - by;
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(when))
        .unwrap();
}

#[test]
fn open_keeps_a_live_owners_fresh_temp_file() {
    let root = tempfile::tempdir().unwrap();
    let cache = DiskCache::open(root.path(), Config::new(1 << 20)).unwrap();
    // The reservation is alive in this process, so its owner pid is alive and its file is fresh.
    let reservation = cache.reserve_path(&Key::new(&["live"]), "bin").unwrap();
    fs::write(reservation.path(), b"in flight").unwrap();
    let kept = reservation.path().to_path_buf();

    let _second = DiskCache::open(root.path(), Config::new(1 << 20)).unwrap();
    assert!(
        kept.exists(),
        "open must not wipe a live producer's temp file"
    );
    assert!(owner_sidecar(&kept).exists());
    drop(reservation);
    assert!(
        !kept.exists(),
        "dropping a reservation removes its file and sidecar"
    );
    assert!(!owner_sidecar(&kept).exists());
}

#[test]
fn open_removes_temp_files_whose_owner_is_dead_even_when_fresh() {
    let root = tempfile::tempdir().unwrap();
    let tmp = root.path().join(".tmp");
    fs::create_dir_all(&tmp).unwrap();
    let orphan = tmp.join("1-1.bin");
    fs::write(&orphan, b"orphan").unwrap();
    fs::write(owner_sidecar(&orphan), dead_pid().to_string()).unwrap();

    let _cache = DiskCache::open(root.path(), Config::new(1 << 20)).unwrap();
    assert!(!orphan.exists(), "a dead owner's fresh temp file is swept");
    assert!(
        !owner_sidecar(&orphan).exists(),
        "its sidecar is swept with it"
    );
}

#[test]
fn open_removes_temp_files_older_than_an_hour_and_keeps_younger_ones() {
    let root = tempfile::tempdir().unwrap();
    let tmp = root.path().join(".tmp");
    fs::create_dir_all(&tmp).unwrap();
    let old = tmp.join("1-1.bin");
    let young = tmp.join("1-2.bin");
    fs::write(&old, b"old").unwrap();
    fs::write(&young, b"young").unwrap();
    age(&old, Duration::from_secs(2 * 60 * 60));
    age(&young, Duration::from_secs(10 * 60));

    let _cache = DiskCache::open(root.path(), Config::new(1 << 20)).unwrap();
    assert!(!old.exists(), "a temp file older than 1 h is swept");
    assert!(
        young.exists(),
        "a younger temp file without a dead owner is kept"
    );
}

#[test]
fn an_orphaned_sidecar_is_removed_on_open() {
    let root = tempfile::tempdir().unwrap();
    let tmp = root.path().join(".tmp");
    fs::create_dir_all(&tmp).unwrap();
    let orphan = tmp.join("2-2.bin");
    fs::write(owner_sidecar(&orphan), std::process::id().to_string()).unwrap();

    let _cache = DiskCache::open(root.path(), Config::new(1 << 20)).unwrap();
    assert!(!owner_sidecar(&orphan).exists());
}

#[test]
fn foreign_files_reports_only_files_the_cache_did_not_write() {
    let root = tempfile::tempdir().unwrap();
    let cache = DiskCache::open(root.path(), Config::new(1 << 20)).unwrap();
    cache.put(&Key::new(&["entry"]), b"cached").unwrap();
    assert_eq!(cache.foreign_files().unwrap().count, 0);

    fs::write(root.path().join("stray.txt"), b"12345").unwrap();
    let shard = root.path().join("ab");
    fs::create_dir_all(shard.join("nested")).unwrap();
    fs::write(shard.join("notes.txt"), b"123").unwrap();
    fs::write(shard.join("nested").join("deep.bin"), b"1234567").unwrap();
    // The cache's own temp directory is not foreign.
    fs::create_dir_all(root.path().join(".tmp")).unwrap();
    fs::write(root.path().join(".tmp").join("1-1.bin"), b"tmp").unwrap();

    let found = cache.foreign_files().unwrap();
    assert_eq!((found.count, found.bytes), (3, 5 + 3 + 7));

    let read_only = DiskCache::open_read_only(root.path()).unwrap();
    assert_eq!(read_only.foreign_files().unwrap(), found);
}

#[test]
fn clear_foreign_removes_only_foreign_files_and_keeps_entries() {
    let root = tempfile::tempdir().unwrap();
    let cache = DiskCache::open(root.path(), Config::new(1 << 20)).unwrap();
    let key = Key::new(&["keep"]);
    cache.put(&key, b"keep me").unwrap();
    fs::write(root.path().join("stray.txt"), b"12345").unwrap();

    let removed = cache.clear_foreign().unwrap();
    assert_eq!((removed.count, removed.bytes), (1, 5));
    assert!(!root.path().join("stray.txt").exists());
    assert_eq!(cache.foreign_files().unwrap().count, 0);
    assert_eq!(cache.get(&key).as_deref(), Some(&b"keep me"[..]));
}

#[test]
fn clear_reports_entries_and_bytes_removed() {
    let root = tempfile::tempdir().unwrap();
    let cache = DiskCache::open(root.path(), Config::new(1 << 20)).unwrap();
    cache.put(&Key::new(&["a"]), b"abc").unwrap();
    cache.put(&Key::new(&["b"]), b"defg").unwrap();

    let cleared = cache.clear();
    assert_eq!((cleared.entries, cleared.bytes), (2, 7));
    assert_eq!(cache.stats().entries, 0);

    cache.put(&Key::new(&["c"]), b"x").unwrap();
    assert_eq!(cache.clear_count(), 1);
}

#[test]
fn clear_foreign_on_a_read_only_handle_is_refused() {
    let root = tempfile::tempdir().unwrap();
    DiskCache::open(root.path(), Config::new(1 << 20)).unwrap();
    fs::write(root.path().join("stray.txt"), b"x").unwrap();
    let read_only = DiskCache::open_read_only(root.path()).unwrap();
    assert_eq!(
        read_only.clear_foreign().unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert!(root.path().join("stray.txt").exists());
}

#[test]
fn the_stale_threshold_is_configurable_and_defaults_to_an_hour() {
    assert_eq!(Config::new(1).stale_tmp_after, Duration::from_secs(60 * 60));

    let root = tempfile::tempdir().unwrap();
    let tmp = root.path().join(".tmp");
    fs::create_dir_all(&tmp).unwrap();
    let ten_minutes = tmp.join("1-3.bin");
    fs::write(&ten_minutes, b"x").unwrap();
    age(&ten_minutes, Duration::from_secs(10 * 60));

    let _cache = DiskCache::open(
        root.path(),
        Config::new(1 << 20).stale_tmp_after(Duration::from_secs(5 * 60)),
    )
    .unwrap();
    assert!(
        !ten_minutes.exists(),
        "a 5 minute threshold sweeps a 10 minute old file"
    );
}

/// Hold an entry undeletable on the current platform until dropped, then release it.
/// Returns `None` only on Unix when running with root privileges that bypass `0o500` directories.
#[cfg(windows)]
fn lock_against_delete(path: &Path) -> Option<impl Drop> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .unwrap();
    Some(file)
}

#[cfg(unix)]
struct RestoreDirPerms(std::path::PathBuf);

#[cfg(unix)]
impl Drop for RestoreDirPerms {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
    }
}

#[cfg(unix)]
fn lock_against_delete(path: &Path) -> Option<impl Drop> {
    use std::os::unix::fs::PermissionsExt;
    let shard = path.parent().unwrap().to_path_buf();
    fs::set_permissions(&shard, fs::Permissions::from_mode(0o500)).unwrap();
    let guard = RestoreDirPerms(shard.clone());
    // If the process bypasses directory permissions (e.g. root), we cannot block unlink this way.
    let probe = shard.join(".unlink-perm-probe");
    if fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok()
    {
        let _ = fs::remove_file(&probe);
        drop(guard);
        return None;
    }
    Some(guard)
}

fn keys_in_distinct_shards(count: usize) -> Vec<Key> {
    let mut keys = Vec::new();
    let mut shards = std::collections::HashSet::new();
    let mut i = 0usize;
    while keys.len() < count {
        let key = Key::new(&[&format!("shard-key-{i}")]);
        let shard = key.hash()[..2].to_owned();
        if shards.insert(shard) {
            keys.push(key);
        }
        i += 1;
    }
    keys
}

#[test]
fn failed_delete_retains_accounting_in_clear_and_skips_candidate_in_eviction() {
    let keys = keys_in_distinct_shards(3);
    let (key_a, key_b, key_c) = (&keys[0], &keys[1], &keys[2]);

    // 1. Partial failure during `try_clear` and `clear`: locked file stays on disk and indexed.
    {
        let root = tempfile::tempdir().unwrap();
        let cache = DiskCache::open(root.path(), Config::new(1 << 20)).unwrap();
        cache.put(key_a, b"aaaa").unwrap();
        cache.put(key_b, b"bbbbbb").unwrap();
        let path_a = cache.get_path(key_a).unwrap();
        let path_b = cache.get_path(key_b).unwrap();

        let Some(guard) = lock_against_delete(&path_a) else {
            return;
        };

        let err = cache
            .try_clear()
            .expect_err("locked entry must produce a ClearError");
        assert_eq!(err.cleared.entries, 1);
        assert_eq!(err.cleared.bytes, 6);
        assert_eq!(err.errors.len(), 1);
        assert!(path_a.exists(), "locked entry must remain on disk");
        assert!(!path_b.exists(), "unlocked entry must be deleted");
        assert!(cache.contains(key_a));
        assert!(!cache.contains(key_b));
        assert_eq!(cache.stats().entries, 1);
        assert_eq!(cache.stats().bytes, 4);

        // `clear()` must report zero reclaimed when only the undeletable entry remains.
        let cleared = cache.clear();
        assert_eq!((cleared.entries, cleared.bytes), (0, 0));
        assert_eq!(cache.stats().entries, 1);
        assert_eq!(cache.stats().bytes, 4);

        let reopened = DiskCache::open_read_only(root.path()).unwrap();
        assert_eq!(reopened.stats().entries, 1);
        assert_eq!(reopened.stats().bytes, 4);
        assert_eq!(reopened.get(key_a).as_deref(), Some(&b"aaaa"[..]));

        drop(guard);
        let cleared = cache.try_clear().unwrap();
        assert_eq!((cleared.entries, cleared.bytes), (1, 4));
        assert!(!path_a.exists());
        assert_eq!(cache.stats().bytes, 0);
    }

    // 2. Eviction skips a candidate whose delete fails instead of looping forever.
    {
        let root = tempfile::tempdir().unwrap();
        let cache = DiskCache::open(root.path(), Config::new(10)).unwrap();
        cache.put(key_a, b"aaaa").unwrap();
        let path_a = cache.get_path(key_a).unwrap();
        cache.put(key_b, b"bbbb").unwrap();

        let Some(guard) = lock_against_delete(&path_a) else {
            return;
        };

        // Total becomes 14 > 10: LRU candidate `a` fails to delete, so eviction must skip `a`
        // and evict `b` instead of looping or under-reporting `a`'s bytes.
        cache.put(key_c, b"cccccc").unwrap();
        assert!(path_a.exists());
        assert!(cache.contains(key_a));
        assert!(!cache.contains(key_b));
        assert!(cache.contains(key_c));
        assert_eq!(cache.stats().entries, 2);
        assert_eq!(cache.stats().bytes, 10);
        assert_eq!(cache.stats().evictions, 1);

        let reopened = DiskCache::open_read_only(root.path()).unwrap();
        assert_eq!(reopened.stats().entries, 2);
        assert_eq!(reopened.stats().bytes, 10);

        drop(guard);
    }
}
