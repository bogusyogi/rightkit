//! What a client of the run-changes routes is told: refusals, what capture recomputes from
//! disk, paging of a diff body, and reset.
use super::*;
use std::path::PathBuf;
use tempfile::{tempdir, TempDir};

fn workspace() -> (TempDir, PathBuf, Arc<RunChangeStore>) {
    let dir = tempdir().expect("tempdir");
    let base = dir.path().canonicalize().expect("canonical root");
    let root = base.join("project");
    std::fs::create_dir_all(&root).unwrap();
    let store = RunChangeStore::open(base.join("store")).expect("open store");
    (dir, root, store)
}

fn entry(root: &Path, mutation_id: &str, path: &str, diff: &str) -> ChangeEntry {
    ChangeEntry {
        mutation_id: mutation_id.to_string(),
        workspace_root: root.to_string_lossy().into_owned(),
        path: path.to_string(),
        original_path: None,
        classification: ChangeClassification::Untracked,
        outcome: ChangeOutcome::Complete,
        stage: ChangeStage::Unstaged,
        additions: 1,
        deletions: 0,
        diff: diff.to_string(),
        truncated: false,
        anchor_status: AnchorStatus::Live,
        anchor_offset: 0,
        captured_at: now_iso(),
        fingerprint: String::new(),
        size_bytes: 0,
        modified_at: None,
        undo: Some(UndoBody {
            fingerprint: String::new(),
            body: "before".to_string(),
            note: "initial state".to_string(),
        }),
        last_error: None,
        proposal: None,
    }
}

fn capture(root: &Path, run_id: &str, entries: Vec<ChangeEntry>) -> CaptureSnapshotRequest {
    CaptureSnapshotRequest {
        run_id: run_id.to_string(),
        workspace_root: root.to_string_lossy().into_owned(),
        entries,
        expected_index_fingerprint: None,
    }
}

fn inventory(
    store: &RunChangeStore,
    root: &Path,
    run_id: &str,
    path: Option<&str>,
    max_diff_bytes: Option<usize>,
) -> Option<RunChangesInventory> {
    store.inventory(
        run_id,
        InventoryRequest {
            run_id: run_id.to_string(),
            workspace_root: root.to_string_lossy().into_owned(),
            path: path.map(str::to_string),
            max_diff_bytes,
        },
    )
}

#[test]
fn capture_rejects_unsafe_input_and_stores_nothing() {
    let (_dir, root, store) = workspace();
    let good = capture(&root, "run-1", vec![entry(&root, "m-1", "a.txt", "")]);

    let mut relative = good.clone();
    relative.workspace_root = "relative/path".to_string();
    let mut unsafe_id = good.clone();
    unsafe_id.run_id = "bad/run".to_string();
    let mut escape = good.clone();
    escape.entries[0].path = "../outside.txt".to_string();
    let mut no_id = good.clone();
    no_id.entries[0].mutation_id = String::new();

    for (body, needle) in [
        (relative, "workspace root must be absolute"),
        (unsafe_id, "run id contains unsafe filename characters"),
        (escape, "unsafe workspace-relative path"),
        (no_id, "mutation id is empty or too long"),
    ] {
        let run_id = body.run_id.clone();
        let error = store.record_checked(&run_id, body).unwrap_err();
        assert!(error.contains(needle), "{needle}: {error}");
    }
    assert!(store.summary("run-1", &root.to_string_lossy()).is_none());

    // A caller-asserted index fingerprint that does not match stores nothing.
    let mut drifted = good;
    drifted.expected_index_fingerprint = Some("0".repeat(40));
    let response = store.record_checked("run-1", drifted).expect("accepted");
    assert_eq!(response.stored, 0);
    assert!(store.summary("run-1", &root.to_string_lossy()).is_none());
}

#[test]
fn classification_is_recomputed_from_the_files_on_disk() {
    let (_dir, root, store) = workspace();
    std::fs::write(root.join(".env"), "TOKEN=fake\n").unwrap();
    std::fs::write(root.join("blob.bin"), [0u8, 1, 2, 3, 0, 5]).unwrap();
    std::fs::write(root.join("plain.txt"), "plain\n").unwrap();
    let mut gone = entry(&root, "m-gone", "gone.txt", "");
    gone.classification = ChangeClassification::Tracked;
    store
        .record_checked(
            "run-1",
            capture(
                &root,
                "run-1",
                vec![
                    entry(&root, "m-env", ".env", "+TOKEN=fake\n"),
                    entry(&root, "m-bin", "blob.bin", "binary"),
                    entry(&root, "m-plain", "plain.txt", "+plain\n"),
                    gone,
                ],
            ),
        )
        .expect("capture");

    let listed = inventory(&store, &root, "run-1", None, None).expect("inventory");
    let by = |id: &str| {
        listed
            .entries
            .iter()
            .find(|e| e.mutation_id == id)
            .expect("entry")
    };
    assert_eq!(by("m-env").classification, ChangeClassification::Secret);
    assert!(
        by("m-env").undo.is_none(),
        "a secret's pre-image is never retained"
    );
    assert_eq!(by("m-bin").classification, ChangeClassification::Binary);
    assert_eq!(by("m-bin").diff, "");
    assert_eq!(
        by("m-plain").classification,
        ChangeClassification::Untracked
    );
    assert_eq!(by("m-plain").size_bytes, 6, "size is measured from disk");
    assert_eq!(by("m-plain").fingerprint.len(), 64);
    assert_eq!(by("m-gone").classification, ChangeClassification::Deleted);
    assert_eq!(by("m-gone").anchor_status, AnchorStatus::Vanished);
}

#[test]
fn a_path_query_clips_the_diff_and_reset_forgets_the_run_once() {
    let (_dir, root, store) = workspace();
    std::fs::write(root.join("notes.txt"), "line one\nline two\n").unwrap();
    std::fs::write(root.join("b.txt"), "b\n").unwrap();
    store
        .record_checked(
            "run-1",
            capture(
                &root,
                "run-1",
                vec![
                    entry(
                        &root,
                        "m-notes",
                        "notes.txt",
                        "@@ -0,0 +1,2 @@\n+line one\n",
                    ),
                    entry(&root, "m-b", "b.txt", "+b\n"),
                ],
            ),
        )
        .expect("capture");

    let summary = store
        .summary("run-1", &root.to_string_lossy())
        .expect("summary");
    assert_eq!(summary.entry_count, 2);
    assert_eq!(summary.first_paths, vec!["b.txt", "notes.txt"]);
    assert_eq!(summary.counts_by_classification.get("untracked"), Some(&2));

    let one = inventory(&store, &root, "run-1", Some("notes.txt"), Some(4)).expect("inventory");
    assert_eq!(one.entries.len(), 1);
    assert_eq!(one.entries[0].diff, "@@ -");
    assert!(one.entries[0].truncated);

    assert!(store.reset("run-1", &root.to_string_lossy()));
    assert!(!store.reset("run-1", &root.to_string_lossy()));
    assert!(store.summary("run-1", &root.to_string_lossy()).is_none());
    assert!(inventory(&store, &root, "run-1", None, None).is_none());
}

#[test]
fn a_diff_body_is_paged_and_searched_without_regard_to_case() {
    let (_dir, root, store) = workspace();
    std::fs::write(root.join("notes.txt"), "line one\nline two\n").unwrap();
    store
        .record_checked(
            "run-1",
            capture(
                &root,
                "run-1",
                vec![entry(
                    &root,
                    "m-notes",
                    "notes.txt",
                    "@@ -0,0 +1,2 @@\n+line one\n+line two\n",
                )],
            ),
        )
        .expect("capture");
    let body = |path: &str, cursor: Option<&str>, window: Option<u32>, search: Option<&str>| {
        store.diff_body(DiffBodyRequest {
            run_id: "run-1".to_string(),
            workspace_root: root.to_string_lossy().into_owned(),
            path: path.to_string(),
            split: true,
            cursor: cursor.map(str::to_string),
            window,
            search: search.map(str::to_string),
            mutation_id: None,
        })
    };

    let first = body("notes.txt", None, Some(2), None);
    let kinds: Vec<&str> = first.rows.iter().map(|r| r.kind.as_str()).collect();
    assert_eq!(kinds, vec!["hunk", "add"]);
    assert_eq!(first.rows[1].text, "line one");
    assert_eq!(first.next_cursor.as_deref(), Some("2"));
    let second = body("notes.txt", Some("2"), Some(2), None);
    assert_eq!(second.rows.len(), 1);
    assert_eq!(second.rows[0].text, "line two");
    assert!(second.next_cursor.is_none());

    let searched = body("notes.txt", None, None, Some("LINE"));
    let stats = searched.search.expect("search");
    assert_eq!(stats.term, "LINE");
    assert_eq!(stats.matches, 2);

    let none = body("never.txt", None, None, None);
    assert!(none.rows.is_empty());
    assert!(!none.truncated);
}

#[test]
fn an_anchor_past_the_end_is_stale_and_a_removed_file_is_vanished() {
    let (_dir, root, store) = workspace();
    std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
    store
        .record_checked(
            "run-1",
            capture(&root, "run-1", vec![entry(&root, "m-a", "a.txt", "")]),
        )
        .expect("capture");
    let revise = |body: &str, anchor_offset: u32| {
        store.revise(
            "run-1",
            RevisionUpdateRequest {
                run_id: "run-1".to_string(),
                workspace_root: root.to_string_lossy().into_owned(),
                mutation_id: "m-a".to_string(),
                path: "a.txt".to_string(),
                anchor_offset,
                kind: CommentKind::Revision,
                body: body.to_string(),
                author: "qa".to_string(),
            },
        )
    };

    let live = revise("please reword", 0);
    assert_eq!(live.comment_id, "cmt-please r");
    assert_eq!(live.anchor_status, AnchorStatus::Live);
    assert!(!live.stale);
    let beyond = revise("beyond the end", 50);
    assert_eq!(beyond.anchor_status, AnchorStatus::Stale);
    assert!(beyond.stale);
    std::fs::remove_file(root.join("a.txt")).unwrap();
    let vanished = revise("file removed", 0);
    assert_eq!(vanished.anchor_status, AnchorStatus::Vanished);
    assert!(vanished.stale);
}

#[test]
fn undo_of_an_unknown_mutation_is_reported_in_band() {
    let (_dir, root, store) = workspace();
    let response = store.undo(
        "run-1",
        UndoRequest {
            run_id: "run-1".to_string(),
            workspace_root: root.to_string_lossy().into_owned(),
            mutation_id: "m-nope".to_string(),
            observed_fingerprint: "0".repeat(64),
        },
    );
    assert!(!response.applied);
    assert_eq!(
        response.conflict_reason.as_deref(),
        Some("unknown mutation id")
    );
}
