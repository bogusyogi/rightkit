use super::*;
use crate::file_service::LARGE_FILE_BYTES;
use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};

fn ctx(root: &Path) -> ToolContext {
    ToolContext::new(
        "file-service-test",
        root,
        PermissionMode::Bypass,
        WorkspaceTrust::Trusted,
    )
}

#[tokio::test]
async fn the_workspace_folder_itself_is_never_deleted() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("a")).unwrap();
    std::fs::write(root.path().join("kept.txt"), "kept").unwrap();
    for path in [".", "./", "a/.."] {
        let args = json!({"operation": "delete", "path": path, "recursive": true});
        let result = FileLifecycleTool.execute(args, &ctx(root.path())).await;
        assert!(result.is_error, "{path}: {}", result.content);
    }
    assert!(root.path().join("kept.txt").exists());
}

#[tokio::test]
async fn copy_over_a_non_utf8_destination_says_undo_cannot_restore_it() {
    let root = tempfile::tempdir().unwrap();
    let ctx = ctx(root.path());
    std::fs::write(root.path().join("source.txt"), "new").unwrap();
    let destination = root.path().join("dest.bin");
    std::fs::write(&destination, [0xff_u8, 0xfe, 0x00]).unwrap();
    ctx.file_service.record_read(&destination, true).unwrap();
    let copy = FileLifecycleTool
            .execute(
                json!({"operation":"copy", "path":"source.txt", "destination":"dest.bin", "overwrite":true}),
                &ctx,
            )
            .await;
    assert!(!copy.is_error, "{}", copy.content);
    assert!(
        copy.content.contains("Undo cannot restore"),
        "{}",
        copy.content
    );
}

#[tokio::test]
async fn file_service_typed_lifecycle_round_trip() {
    let root = tempfile::tempdir().unwrap();
    let ctx = ctx(root.path());
    let tool = FileLifecycleTool;
    let mkdir = tool
        .execute(json!({"operation":"mkdir", "path":"dir"}), &ctx)
        .await;
    assert!(!mkdir.is_error, "{}", mkdir.content);
    std::fs::write(root.path().join("dir/source.txt"), "one").unwrap();

    let copy = tool
        .execute(
            json!({"operation":"copy", "path":"dir/source.txt", "destination":"copy.txt"}),
            &ctx,
        )
        .await;
    assert!(!copy.is_error, "{}", copy.content);
    assert_eq!(
        std::fs::read_to_string(root.path().join("copy.txt")).unwrap(),
        "one"
    );

    let moved = tool
        .execute(
            json!({"operation":"move", "path":"copy.txt", "destination":"moved.txt"}),
            &ctx,
        )
        .await;
    assert!(!moved.is_error, "{}", moved.content);
    assert!(!root.path().join("copy.txt").exists());

    let stat = tool
        .execute(json!({"operation":"stat", "path":"moved.txt"}), &ctx)
        .await;
    assert!(!stat.is_error, "{}", stat.content);
    assert_eq!(
        serde_json::from_str::<Value>(&stat.content).unwrap()["kind"],
        "file"
    );

    let trashed = tool
        .execute(json!({"operation":"trash", "path":"moved.txt"}), &ctx)
        .await;
    assert!(!trashed.is_error, "{}", trashed.content);
    assert!(!root.path().join("moved.txt").exists());
}

#[tokio::test]
async fn file_service_overwrite_requires_fresh_complete_receipt() {
    let root = tempfile::tempdir().unwrap();
    let ctx = ctx(root.path());
    std::fs::write(root.path().join("source.txt"), "new").unwrap();
    let destination = root.path().join("destination.txt");
    std::fs::write(&destination, "old").unwrap();
    let args = json!({
        "operation":"copy",
        "path":"source.txt",
        "destination":"destination.txt",
        "overwrite":true
    });
    let refused = FileLifecycleTool.execute(args.clone(), &ctx).await;
    assert!(refused.is_error);
    assert!(refused.content.contains("read the complete current file"));
    ctx.file_service.record_read(&destination, true).unwrap();
    let copied = FileLifecycleTool.execute(args, &ctx).await;
    assert!(!copied.is_error, "{}", copied.content);
    assert_eq!(std::fs::read_to_string(destination).unwrap(), "new");
}

#[tokio::test]
async fn file_service_batch_preflight_prevents_partial_mutation() {
    let root = tempfile::tempdir().unwrap();
    let result = FileLifecycleTool
        .execute(
            json!({
                "operation":"batch",
                "operations":[
                    {"operation":"mkdir", "path":"would-have-existed"},
                    {"operation":"copy", "path":"missing", "destination":"out"}
                ]
            }),
            &ctx(root.path()),
        )
        .await;
    assert!(result.is_error);
    assert!(!root.path().join("would-have-existed").exists());
}

/// ENG-19: `stat` flags a binary file instead of silently reporting it
/// as an ordinary text file.
#[tokio::test]
async fn file_service_stat_flags_binary_content() {
    let root = tempfile::tempdir().unwrap();
    let ctx = ctx(root.path());
    std::fs::write(root.path().join("blob.bin"), [0u8, 1, 2, 3, 0, 5]).unwrap();
    std::fs::write(root.path().join("plain.txt"), "hello world\n").unwrap();

    let binary_stat = FileLifecycleTool
        .execute(json!({"operation":"stat", "path":"blob.bin"}), &ctx)
        .await;
    assert!(!binary_stat.is_error, "{}", binary_stat.content);
    assert_eq!(
        serde_json::from_str::<Value>(&binary_stat.content).unwrap()["isBinary"],
        true
    );

    let text_stat = FileLifecycleTool
        .execute(json!({"operation":"stat", "path":"plain.txt"}), &ctx)
        .await;
    assert!(!text_stat.is_error, "{}", text_stat.content);
    assert_eq!(
        serde_json::from_str::<Value>(&text_stat.content).unwrap()["isBinary"],
        false
    );
}

/// ENG-19: `stat` flags files above the large-file threshold as
/// `oversized` so callers know to route to a capped preview.
#[tokio::test]
async fn file_service_stat_flags_oversized_files() {
    let root = tempfile::tempdir().unwrap();
    let ctx = ctx(root.path());
    std::fs::write(
        root.path().join("big.txt"),
        vec![b'a'; (LARGE_FILE_BYTES + 1) as usize],
    )
    .unwrap();

    let stat = FileLifecycleTool
        .execute(json!({"operation":"stat", "path":"big.txt"}), &ctx)
        .await;
    assert!(!stat.is_error, "{}", stat.content);
    assert_eq!(
        serde_json::from_str::<Value>(&stat.content).unwrap()["oversized"],
        true
    );
}

#[cfg(unix)]
#[tokio::test]
async fn file_service_rejects_symlink_mutation_and_escape() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret"), "secret").unwrap();
    symlink(outside.path().join("secret"), root.path().join("link")).unwrap();
    let result = FileLifecycleTool
        .execute(
            json!({"operation":"copy", "path":"link", "destination":"copy"}),
            &ctx(root.path()),
        )
        .await;
    assert!(result.is_error);
    assert!(result.content.contains("symlink") || result.content.contains("escapes"));
    assert!(!root.path().join("copy").exists());
}

#[tokio::test]
async fn deleting_a_test_reports_the_removed_test() {
    use crate::harness_options::test_switches::force;
    let _on = force(&["test_flag"]);
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("example.rs");
    std::fs::write(&path, "#[test]\nfn works() {\n    assert!(true);\n}\n").unwrap();
    let result = FileLifecycleTool
        .execute(
            json!({"operation":"delete","path":"example.rs"}),
            &ctx(root.path()),
        )
        .await;
    assert!(!result.is_error, "{}", result.content);
    assert!(!path.exists());
    assert!(
        result.content.contains("`works`: removed"),
        "{}",
        result.content
    );
}
