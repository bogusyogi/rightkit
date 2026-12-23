//! `FileTransaction` / `recover_transactions`: the commit protocol on the real file system. Preparation
//! refuses escapes, collisions, symlinks and stale expectations and changes nothing on disk; a
//! destination or candidate that changes after preparation is a conflict and is never overwritten;
//! concurrent commits to one root are serialized; a committed transaction leaves no residue.
//!
//! Layout of the fixture: `<tmp>/root` holds `a.txt` ("old-a") and an empty `sub/`; candidates
//! live in `<tmp>/stage`. The standard transaction replaces `a.txt` and creates `sub/b.txt`.

use rightkit_fs::{
    recover_transactions, ExpectedPrior, FileKey, FileTransaction, FsError, PreparedTransaction,
    TransactionEntry, TransactionOptions, TransactionReport,
};
use std::fs;
use std::path::{Path, PathBuf};

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    stage: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    let stage = dir.path().join("stage");
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::create_dir_all(&stage).unwrap();
    fs::write(root.join("a.txt"), "old-a").unwrap();
    fs::write(stage.join("a.txt"), "new-a").unwrap();
    fs::write(stage.join("b.txt"), "new-b").unwrap();
    Fixture {
        _dir: dir,
        root,
        stage,
    }
}

fn entries(f: &Fixture) -> Vec<TransactionEntry> {
    vec![
        TransactionEntry::new("a.txt", f.stage.join("a.txt")),
        TransactionEntry::create_new("sub/b.txt", f.stage.join("b.txt")),
    ]
}

fn prepared(f: &Fixture) -> PreparedTransaction {
    FileTransaction::prepare(&f.root, entries(f), TransactionOptions::default()).unwrap()
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn assert_old(f: &Fixture) {
    assert_eq!(read(&f.root.join("a.txt")), "old-a");
    assert!(!f.root.join("sub").join("b.txt").exists(), "b.txt appeared");
}

fn assert_new(f: &Fixture) {
    assert_eq!(read(&f.root.join("a.txt")), "new-a");
    assert_eq!(read(&f.root.join("sub").join("b.txt")), "new-b");
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        out.push(path.clone());
        if entry.file_type().unwrap().is_dir() {
            walk(&path, out);
        }
    }
}

/// No staged copy or backup name anywhere under the root, and no transaction directory.
fn assert_no_residue(root: &Path) {
    let mut all = Vec::new();
    walk(root, &mut all);
    let set_aside = root.join(".rktxn").join("retained");
    for path in &all {
        if path.starts_with(&set_aside) {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(!name.contains(".rktxn-"), "left behind: {path:?}");
    }
    let area = root.join(".rktxn");
    if area.exists() {
        for entry in fs::read_dir(&area).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name() == "retained" {
                continue;
            }
            assert!(
                !entry.file_type().unwrap().is_dir(),
                "a transaction directory is still pending: {:?}",
                entry.path()
            );
        }
    }
}

fn prepare_err(f: &Fixture, entries: Vec<TransactionEntry>) -> FsError {
    FileTransaction::prepare(&f.root, entries, TransactionOptions::default()).unwrap_err()
}

#[test]
fn two_files_commit_and_leave_no_residue() {
    let f = fixture();
    let done = match prepared(&f).commit().unwrap() {
        TransactionReport::Committed(done) => done,
        other => panic!("{other:?}"),
    };
    assert_eq!(done.published.len(), 2);
    assert!(done.retained.is_empty(), "{:?}", done.retained);
    assert_new(&f);
    assert_no_residue(&f.root);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(f.root.join("a.txt")).unwrap().nlink(), 1);
    }
    // The candidates are copied, never consumed.
    assert_eq!(read(&f.stage.join("a.txt")), "new-a");
    assert!(recover_transactions(&f.root)
        .unwrap()
        .transactions
        .is_empty());
}

#[test]
fn prepare_changes_nothing_on_disk() {
    let f = fixture();
    let prepared = prepared(&f);
    assert!(
        !f.root.join(".rktxn").exists(),
        "preparation created the journal area"
    );
    assert_old(&f);
    assert_eq!(prepared.destinations().len(), 2);
    drop(prepared);
    assert!(!f.root.join(".rktxn").exists());
}

#[test]
fn prepare_refuses_escapes_collisions_and_stale_expectations() {
    let f = fixture();
    let cand = f.stage.join("a.txt");
    let bad_name = |err: FsError| assert!(matches!(err, FsError::BadName(_)), "{err:?}");

    bad_name(prepare_err(
        &f,
        vec![TransactionEntry::new("../escape.txt", &cand)],
    ));
    bad_name(prepare_err(
        &f,
        vec![TransactionEntry::new("sub/../../escape.txt", &cand)],
    ));
    bad_name(prepare_err(
        &f,
        vec![TransactionEntry::new(f.root.join("a.txt"), &cand)],
    ));
    bad_name(prepare_err(
        &f,
        vec![TransactionEntry::new(".rktxn/x", &cand)],
    ));
    bad_name(prepare_err(&f, vec![TransactionEntry::new("", &cand)]));
    bad_name(prepare_err(
        &f,
        vec![
            TransactionEntry::new("a.txt", &cand),
            TransactionEntry::new("./a.txt", &cand),
        ],
    ));
    bad_name(prepare_err(
        &f,
        vec![
            TransactionEntry::new("sub/x", &cand),
            TransactionEntry::new("sub", &cand),
        ],
    ));

    let exists = prepare_err(&f, vec![TransactionEntry::create_new("a.txt", &cand)]);
    assert!(matches!(exists, FsError::AlreadyExists(_)), "{exists:?}");
    let expected_absent = prepare_err(
        &f,
        vec![TransactionEntry::new("a.txt", &cand).expect(ExpectedPrior::Absent)],
    );
    assert!(
        matches!(expected_absent, FsError::Conflict { .. }),
        "{expected_absent:?}"
    );
    let other_key = FileKey::of_path(&f.stage.join("b.txt")).unwrap();
    let wrong_identity = prepare_err(
        &f,
        vec![TransactionEntry::new("a.txt", &cand).expect(ExpectedPrior::Identity(other_key))],
    );
    assert!(
        matches!(wrong_identity, FsError::Conflict { .. }),
        "{wrong_identity:?}"
    );
    let create_with_identity = prepare_err(
        &f,
        vec![TransactionEntry::create_new("sub/new.txt", &cand)
            .expect(ExpectedPrior::Identity(other_key))],
    );
    assert_eq!(
        create_with_identity.kind(),
        Some(std::io::ErrorKind::InvalidInput),
        "{create_with_identity:?}"
    );

    let missing_candidate = prepare_err(
        &f,
        vec![TransactionEntry::new("a.txt", f.stage.join("missing"))],
    );
    assert!(missing_candidate.is_not_found(), "{missing_candidate:?}");
    let directory_candidate = prepare_err(&f, vec![TransactionEntry::new("a.txt", &f.stage)]);
    assert!(
        matches!(directory_candidate, FsError::NotAFile(_)),
        "{directory_candidate:?}"
    );
    let directory_destination = prepare_err(&f, vec![TransactionEntry::new("sub", &cand)]);
    assert!(
        matches!(directory_destination, FsError::NotAFile(_)),
        "{directory_destination:?}"
    );

    let none = prepare_err(&f, Vec::new());
    assert_eq!(none.kind(), Some(std::io::ErrorKind::InvalidInput));
    let many: Vec<TransactionEntry> = (0..=256)
        .map(|n| TransactionEntry::new(format!("f{n}.txt"), &cand))
        .collect();
    assert!(matches!(
        prepare_err(&f, many),
        FsError::TooManyEntries(256)
    ));

    assert_old(&f);
    assert!(!f.root.join(".rktxn").exists());
}

#[cfg(unix)]
#[test]
fn prepare_refuses_a_symlinked_parent_and_a_symlinked_destination() {
    let f = fixture();
    std::os::unix::fs::symlink(f.root.join("sub"), f.root.join("link")).unwrap();
    let parent = prepare_err(
        &f,
        vec![TransactionEntry::new("link/x.txt", f.stage.join("a.txt"))],
    );
    assert!(matches!(parent, FsError::Symlink(_)), "{parent:?}");
    std::os::unix::fs::symlink(f.root.join("a.txt"), f.root.join("alias.txt")).unwrap();
    let leaf = prepare_err(
        &f,
        vec![TransactionEntry::new("alias.txt", f.stage.join("a.txt"))],
    );
    assert!(matches!(leaf, FsError::Symlink(_)), "{leaf:?}");
}

#[test]
fn a_destination_replaced_after_prepare_is_a_conflict_and_is_never_overwritten() {
    let f = fixture();
    let key = FileKey::of_path(&f.root.join("a.txt")).unwrap();
    let prepared = FileTransaction::prepare(
        &f.root,
        vec![TransactionEntry::new("a.txt", f.stage.join("a.txt"))
            .expect(ExpectedPrior::Identity(key))],
        TransactionOptions::default(),
    )
    .unwrap();
    // An external writer replaces the file between prepare and commit.
    // (Written beside it and renamed over, so the new file cannot reuse the old inode number.)
    fs::write(f.root.join("intruder.tmp"), "intruder").unwrap();
    fs::rename(f.root.join("intruder.tmp"), f.root.join("a.txt")).unwrap();
    let error = prepared.commit().unwrap_err();
    assert!(matches!(error, FsError::Conflict { .. }), "{error:?}");
    assert_eq!(read(&f.root.join("a.txt")), "intruder");
    assert_no_residue(&f.root);
}

#[test]
fn a_candidate_changed_after_prepare_is_a_conflict() {
    let f = fixture();
    let prepared = prepared(&f);
    fs::write(f.stage.join("a.txt"), "something else entirely").unwrap();
    let error = prepared.commit().unwrap_err();
    assert!(matches!(error, FsError::Conflict { .. }), "{error:?}");
    assert_old(&f);
    assert_no_residue(&f.root);
}

#[test]
fn preparation_refuses_substituted_root_and_destination_parent_directories() {
    for substitute_root in [false, true] {
        let f = fixture();
        let plan = prepared(&f);
        if substitute_root {
            fs::rename(&f.root, f.root.with_file_name("saved-root")).unwrap();
            fs::create_dir_all(f.root.join("sub")).unwrap();
            fs::write(f.root.join("a.txt"), "old-a").unwrap();
        } else {
            fs::rename(f.root.join("sub"), f.root.join("saved-sub")).unwrap();
            fs::create_dir(f.root.join("sub")).unwrap();
        }
        let error = plan.commit().unwrap_err();
        assert!(matches!(error, FsError::Conflict { .. }), "{error:?}");
        assert_eq!(read(&f.root.join("a.txt")), "old-a");
        assert!(!f.root.join("sub/b.txt").exists());
        assert!(
            !f.root.join(".rktxn").exists(),
            "substitution was refused after mutation"
        );
    }
}

#[test]
fn concurrent_commits_to_one_root_are_serialized() {
    let f = fixture();
    let mut handles = Vec::new();
    for thread in 0..4 {
        let (root, stage) = (f.root.clone(), f.stage.clone());
        handles.push(std::thread::spawn(move || {
            for round in 0..4 {
                let candidate = stage.join(format!("t{thread}-{round}.txt"));
                fs::write(&candidate, format!("t{thread}r{round}")).unwrap();
                let report = FileTransaction::prepare(
                    &root,
                    vec![TransactionEntry::new(format!("t{thread}.txt"), &candidate)],
                    TransactionOptions::default(),
                )
                .unwrap()
                .commit()
                .unwrap();
                assert!(report.is_committed(), "{report:?}");
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    for thread in 0..4 {
        assert_eq!(
            read(&f.root.join(format!("t{thread}.txt"))),
            format!("t{thread}r3")
        );
    }
    assert_no_residue(&f.root);
}

#[test]
fn recovering_a_root_without_transactions_creates_nothing() {
    let f = fixture();
    let report = recover_transactions(&f.root).unwrap();
    assert!(report.transactions.is_empty());
    assert!(report.is_clean());
    assert!(!f.root.join(".rktxn").exists());
}

#[cfg(feature = "digest")]
#[test]
fn a_content_hash_expectation_is_checked_under_the_lock() {
    let f = fixture();
    let good = rightkit_fs::digest::sha256_bytes(b"old-a");
    let done = FileTransaction::prepare(
        &f.root,
        vec![TransactionEntry::new("a.txt", f.stage.join("a.txt"))
            .expect(ExpectedPrior::Sha256(good))],
        TransactionOptions::default(),
    )
    .unwrap()
    .commit()
    .unwrap();
    assert!(done.is_committed(), "{done:?}");

    let f = fixture();
    let wrong = rightkit_fs::digest::sha256_bytes(b"something else");
    let error = FileTransaction::prepare(
        &f.root,
        vec![TransactionEntry::new("a.txt", f.stage.join("a.txt"))
            .expect(ExpectedPrior::Sha256(wrong))],
        TransactionOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(error, FsError::Conflict { .. }), "{error:?}");
    assert_old(&f);
}

// ---- native Windows contention: a reader that denies delete sharing ----

#[cfg(windows)]
fn reader_without_delete_sharing(path: &Path) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_SHARE_READ | FILE_SHARE_WRITE, no FILE_SHARE_DELETE: the file cannot be replaced or
    // deleted while this handle is open (the replace fails with ERROR_ACCESS_DENIED).
    fs::OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2)
        .open(path)
        .unwrap()
}

#[cfg(windows)]
#[test]
fn a_bounded_access_denied_retry_publishes_once_a_reader_lets_go() {
    use rightkit_fs::{AccessDeniedRetry, RetryPolicy};
    use std::time::Duration;
    let f = fixture();
    let reader = reader_without_delete_sharing(&f.root.join("a.txt"));
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(reader);
    });
    let options = TransactionOptions::default().access_denied_retry(AccessDeniedRetry::new(
        RetryPolicy::new(80, Duration::from_millis(50)),
    ));
    let report = FileTransaction::prepare(&f.root, entries(&f), options)
        .unwrap()
        .commit()
        .unwrap();
    release.join().unwrap();
    assert!(report.is_committed(), "{report:?}");
    assert_new(&f);
    let recovered = recover_transactions(&f.root).unwrap();
    assert!(recovered.is_clean(), "{recovered:?}");
    assert_no_residue(&f.root);
}
