use super::*;

fn revision_from(service: &FileService, path: &Path) -> FileRevision {
    match service.observe_preimage(path).unwrap() {
        ExpectedPreimage::Revision(revision) => revision,
        ExpectedPreimage::Missing => panic!("expected existing preimage"),
    }
}

#[test]
fn typed_create_never_overwrites_existing_path() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("create.txt");
    std::fs::write(&file, "external-existing").unwrap();
    let service = FileService::default();

    let error = service
        .apply_byte_intent(MutationIntent::create(&file), b"agent-create")
        .expect_err("create must not overwrite an existing path");

    assert!(matches!(
        error,
        MutationError::Conflict(ref conflict) if conflict.intent == MutationIntentKind::Create
    ));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "external-existing");
}

/// EFF-005 adversarial case through the REAL FileService mutation path.
///
/// The `ObservedVersion` unit test proves the digest detects a
/// middle-of-file mutation, but that alone would not prove the digest is
/// CONSULTED when FileService decides whether a write is stale. Every
/// other stale test here changes the file's size or its head/tail bytes,
/// which the old sampling identity already caught - so none of them would
/// fail if the digest were ignored.
///
/// This mutates only unsampled middle bytes, preserves length exactly, and
/// restores the modification time, then asserts the cheap signals really
/// do collide before asserting FileService still conflicts.
#[test]
fn typed_stale_middle_of_file_mutation_conflicts_through_file_service() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("large.bin");

    let size = 64 * 1024;
    let mut original = vec![b'A'; size];
    original[..16].copy_from_slice(b"HEAD_MARKER_1234");
    let tail = size - 16;
    original[tail..].copy_from_slice(b"TAIL_MARKER_5678");
    std::fs::write(&file, &original).unwrap();

    let service = FileService::default();
    let expected = revision_from(&service, &file);
    let original_mtime = std::fs::metadata(&file).unwrap().modified().unwrap();

    // External writer touches ONLY the middle, keeps the length, and puts
    // the timestamp back.
    let mut mutated = original.clone();
    let middle = size / 2;
    mutated[middle..middle + 8].copy_from_slice(b"TAMPERED");
    std::fs::write(&file, &mutated).unwrap();
    let handle = std::fs::File::options().write(true).open(&file).unwrap();
    handle.set_modified(original_mtime).unwrap();
    drop(handle);

    // Prove the attack is real: every cheap signal collides, so only the
    // authoritative content digest can catch this.
    let current = revision_from(&service, &file);
    assert_eq!(current.size, expected.size, "size collides");
    assert_eq!(current.modified_ns, expected.modified_ns, "mtime collides");
    assert_eq!(
        current.fast_hash, expected.fast_hash,
        "head/tail sampling collides - this is why sampling alone is unsafe"
    );
    assert_ne!(current.content_digest, expected.content_digest);

    // FileService must refuse the stale write and leave the newer bytes.
    let error = service
        .apply_byte_intent(MutationIntent::replace(&file, expected), b"agent-overwrite")
        .expect_err("a stale middle-of-file mutation must conflict");
    assert!(matches!(
        error,
        MutationError::Conflict(ref conflict) if conflict.intent == MutationIntentKind::Replace
    ));
    assert_eq!(
        std::fs::read(&file).unwrap(),
        mutated,
        "the external writer's newer bytes must survive"
    );
}

#[test]
fn typed_stale_replace_conflicts_and_preserves_newer_bytes() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("replace.txt");
    std::fs::write(&file, "v1").unwrap();
    let service = FileService::default();
    let expected = revision_from(&service, &file);
    std::fs::write(&file, "newer-external-replace").unwrap();

    let error = service
        .apply_byte_intent(MutationIntent::replace(&file, expected), b"agent")
        .expect_err("stale replace must conflict");
    assert!(matches!(
        error,
        MutationError::Conflict(ref conflict) if conflict.intent == MutationIntentKind::Replace
    ));
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "newer-external-replace"
    );
}

#[test]
fn typed_stale_update_conflicts_and_preserves_newer_bytes() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("update.txt");
    std::fs::write(&file, "v1").unwrap();
    let service = FileService::default();
    let expected = revision_from(&service, &file);
    std::fs::write(&file, "newer-external-update").unwrap();

    let error = service
        .apply_byte_intent(MutationIntent::update(&file, expected), b"agent")
        .expect_err("stale update must conflict");
    assert!(matches!(
        error,
        MutationError::Conflict(ref conflict) if conflict.intent == MutationIntentKind::Update
    ));
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "newer-external-update"
    );
}

#[test]
fn typed_stale_move_conflicts_and_preserves_newer_source() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("move-source.txt");
    let destination = root.path().join("move-destination.txt");
    std::fs::write(&source, "v1").unwrap();
    let service = FileService::default();
    let expected = revision_from(&service, &source);
    std::fs::write(&source, "newer-external-move").unwrap();

    let error = service
        .move_with_intent(MutationIntent::move_path(
            &source,
            &destination,
            expected,
            ExpectedPreimage::Missing,
        ))
        .expect_err("stale move must conflict");
    assert!(matches!(
        error,
        MutationError::Conflict(ref conflict) if conflict.intent == MutationIntentKind::Move
    ));
    assert_eq!(
        std::fs::read_to_string(&source).unwrap(),
        "newer-external-move"
    );
    assert!(!destination.exists());
}

#[test]
fn typed_stale_delete_conflicts_and_preserves_newer_bytes() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("delete.txt");
    std::fs::write(&file, "v1").unwrap();
    let service = FileService::default();
    let expected = revision_from(&service, &file);
    std::fs::write(&file, "newer-external-delete").unwrap();

    let error = service
        .delete_with_intent(MutationIntent::delete(&file, expected), false)
        .expect_err("stale delete must conflict");
    assert!(matches!(
        error,
        MutationError::Conflict(ref conflict) if conflict.intent == MutationIntentKind::Delete
    ));
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "newer-external-delete"
    );
}

#[test]
fn typed_stale_restore_conflicts_and_preserves_newer_bytes() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("restore.txt");
    std::fs::write(&file, "v1").unwrap();
    let service = FileService::default();
    let expected = revision_from(&service, &file);
    std::fs::write(&file, "newer-external-restore").unwrap();

    let error = service
        .apply_byte_intent(MutationIntent::restore(&file, expected), b"old-checkpoint")
        .expect_err("stale restore must conflict");
    assert!(matches!(
        error,
        MutationError::Conflict(ref conflict) if conflict.intent == MutationIntentKind::Restore
    ));
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "newer-external-restore"
    );
}

#[test]
fn mutation_receipt_records_intent_before_and_after_revision() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("receipt.txt");
    std::fs::write(&file, "before").unwrap();
    let service = FileService::default();
    let before = revision_from(&service, &file);

    let receipt = service
        .apply_byte_intent(
            MutationIntent::update(&file, before.clone()),
            b"after-longer",
        )
        .unwrap();

    assert_eq!(receipt.intent, MutationIntentKind::Update);
    assert_eq!(receipt.path, file);
    assert_eq!(receipt.before.as_ref(), Some(&before));
    let after = receipt
        .after
        .as_ref()
        .expect("successful update has after revision");
    assert_ne!(after, &before);
    assert_eq!(service.mutation_receipts().unwrap().last(), Some(&receipt));
}

/// The lease is one for the whole program, so the other tests' writes to disk come first on a slow one.
const STARTS_WITHIN: std::time::Duration = std::time::Duration::from_secs(30);

#[test]
fn exclusive_workspace_restore_blocks_ordinary_edit_and_records_generation() {
    use std::sync::mpsc;
    use std::time::Duration;

    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("shared.txt");
    std::fs::write(&file, "v1").unwrap();
    let restore_service = FileService::new();
    let edit_service = FileService::new();
    let expected = revision_from(&edit_service, &file);
    let (restore_entered_tx, restore_entered_rx) = mpsc::channel();
    let (release_restore_tx, release_restore_rx) = mpsc::channel();
    let restore_root = root.path().to_path_buf();
    let restore_file = file.clone();
    let restore_thread = std::thread::spawn(move || {
        restore_service.with_exclusive_workspace_restore(
            &restore_root,
            WorkspaceRestoreProvenance {
                checkpoint_id: "checkpoint-1".to_string(),
                commit_oid: "commit-1".to_string(),
            },
            || {
                restore_entered_tx.send(()).unwrap();
                release_restore_rx.recv().unwrap();
                std::fs::write(&restore_file, "restored")
                    .map_err(|error| format!("test restore write: {error}"))?;
                Ok(())
            },
        )
    });
    restore_entered_rx.recv_timeout(STARTS_WITHIN).unwrap();

    let (edit_started_tx, edit_started_rx) = mpsc::channel();
    let (edit_done_tx, edit_done_rx) = mpsc::channel();
    let edit_file = file.clone();
    let edit_thread = std::thread::spawn(move || {
        edit_started_tx.send(()).unwrap();
        let result = edit_service
            .apply_byte_intent(
                MutationIntent::update(&edit_file, expected),
                b"ordinary-edit",
            )
            .map(|_| ());
        edit_done_tx.send(result).unwrap();
    });
    edit_started_rx.recv_timeout(STARTS_WITHIN).unwrap();
    assert!(
        edit_done_rx
            .recv_timeout(Duration::from_millis(100))
            .is_err(),
        "ordinary edit completed while exclusive restore lease was held"
    );

    release_restore_tx.send(()).unwrap();
    let (_, receipt) = restore_thread.join().unwrap().unwrap();
    let edit_result = edit_done_rx.recv_timeout(STARTS_WITHIN).unwrap();
    edit_thread.join().unwrap();

    assert!(matches!(
        edit_result,
        Err(MutationError::Conflict(ref conflict)) if conflict.intent == MutationIntentKind::Update
    ));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "restored");
    assert!(receipt.succeeded);
    assert_eq!(receipt.provenance.checkpoint_id, "checkpoint-1");
    assert_eq!(receipt.provenance.commit_oid, "commit-1");
    assert_eq!(receipt.after.generation, receipt.before.generation + 1);
    assert_ne!(receipt.before.revision, receipt.after.revision);
    assert!(receipt.before.observation_error.is_none());
    assert!(receipt.after.observation_error.is_none());
}

#[test]
fn a_file_with_a_cut_line_is_not_refused_with_advice_to_read_it_again() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("long.txt");
    std::fs::write(&file, format!("a\n{}\n", "x".repeat(3_000))).unwrap();
    let service = FileService::default();
    service.record_read(&file, false).unwrap();

    let refusal = service
        .expected_revision_from_receipt(&file, false, None)
        .map(drop)
        .unwrap_err()
        .to_string();

    assert!(refusal.contains("line 2 is longer"), "{refusal}");
    assert!(refusal.contains("old_string"), "{refusal}");
}

#[cfg(unix)]
#[test]
fn write_with_receipt_preserves_unix_mode() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("script.sh");
    std::fs::write(&file, "#!/bin/sh\necho old\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o750)).unwrap();

    let service = FileService::default();
    service.record_read(&file, true).unwrap();
    service
        .write_with_receipt_intent(
            MutationIntentKind::Update,
            &file,
            b"#!/bin/sh\necho new\n",
            false,
        )
        .unwrap();

    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o750);
}

/// A folder checked for a write and then replaced with a link: nothing may land behind the link.
mod swapped_folder {
    use super::*;
    use crate::path_access::{enforce_path_deny, PathAccess};
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};

    #[cfg(unix)]
    fn link(target: &Path, at: &Path) {
        std::os::unix::fs::symlink(target, at).unwrap();
    }

    /// A junction needs no privilege, unlike a symlink.
    #[cfg(windows)]
    fn link(target: &Path, at: &Path) {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(at)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    struct Scene {
        _base: tempfile::TempDir,
        ctx: ToolContext,
        outside: PathBuf,
        file: PathBuf,
    }

    fn scene(mode: PermissionMode) -> Scene {
        let base = tempfile::tempdir().unwrap();
        let (workspace, outside) = (base.path().join("work"), base.path().join("outside"));
        std::fs::create_dir_all(workspace.join("sub")).unwrap();
        std::fs::create_dir(&outside).unwrap();
        // The same text on both sides, so that the content checks alone cannot tell them apart.
        std::fs::write(workspace.join("sub/a.txt"), "same").unwrap();
        std::fs::write(outside.join("a.txt"), "same").unwrap();
        let file = workspace.join("sub/a.txt");
        let ctx = ToolContext::new("sess", workspace, mode, WorkspaceTrust::Trusted);
        Scene {
            _base: base,
            ctx,
            outside,
            file,
        }
    }

    impl Scene {
        fn swap(&self) {
            let folder = self.file.parent().unwrap();
            std::fs::rename(folder, folder.with_file_name("aside")).unwrap();
            link(&self.outside, folder);
        }

        fn outside_is_untouched(&self) {
            let names: Vec<_> = std::fs::read_dir(&self.outside)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert_eq!(names, ["a.txt"]);
            let text = std::fs::read_to_string(self.outside.join("a.txt")).unwrap();
            assert_eq!(text, "same");
        }
    }

    #[test]
    fn no_change_follows_the_link() {
        for mode in [PermissionMode::Ask, PermissionMode::Bypass] {
            let scene = scene(mode);
            let new = scene.file.with_file_name("new.txt");
            let folder = scene.file.with_file_name("made");
            let elsewhere = scene.ctx.workspace_root.join("moved.txt");
            for path in [&scene.file, &new, &folder, &elsewhere] {
                enforce_path_deny(&scene.ctx, path, PathAccess::Write).unwrap();
            }
            scene.swap();
            let service = &scene.ctx.file_service;
            let now = || revision_from(service, &scene.file);
            assert!(service
                .apply_byte_intent(MutationIntent::update(&scene.file, now()), b"changed")
                .is_err());
            assert!(service
                .apply_byte_intent(MutationIntent::create(&new), b"new")
                .is_err());
            assert!(service
                .create_directory_with_intent(MutationIntent::create(&folder))
                .is_err());
            assert!(service
                .move_with_intent(MutationIntent::move_path(
                    &scene.file,
                    &elsewhere,
                    now(),
                    ExpectedPreimage::Missing,
                ))
                .is_err());
            assert!(service
                .delete_with_intent(MutationIntent::delete(&scene.file, now()), false)
                .is_err());
            assert!(service.read_approved(&scene.file).is_err());
            scene.outside_is_untouched();
        }
    }

    #[test]
    fn a_swap_before_the_check_is_refused_by_the_check() {
        let scene = scene(PermissionMode::Ask);
        scene.swap();
        for access in [PathAccess::Read, PathAccess::Write] {
            assert!(enforce_path_deny(&scene.ctx, &scene.file, access).is_err());
        }
    }

    #[test]
    fn a_link_inside_the_workspace_still_works() {
        let scene = scene(PermissionMode::Ask);
        let alias = scene.ctx.workspace_root.join("alias");
        link(scene.file.parent().unwrap(), &alias);
        let file = alias.join("a.txt");
        enforce_path_deny(&scene.ctx, &file, PathAccess::Write).unwrap();
        let service = &scene.ctx.file_service;
        assert_eq!(service.read_approved_text(&file).unwrap(), "same");
        let expected = revision_from(service, &file);
        service
            .apply_byte_intent(MutationIntent::update(&file, expected), b"changed")
            .unwrap();
        assert_eq!(std::fs::read_to_string(&scene.file).unwrap(), "changed");
    }
}
