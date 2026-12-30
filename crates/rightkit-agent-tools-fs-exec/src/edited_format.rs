//! Facade: the implementation is `rightkit_agent_tools_fs::edited_format`, launching rustfmt here
//! through the shell's sandbox adapter.

use std::path::Path;

pub use rightkit_agent_tools_fs::edited_format::*;

/// Check the Rust files among `files`; others are left out. Runs rustfmt in the workspace's sandbox.
pub async fn check_edited_format(workspace_root: &Path, files: &[EditedFile]) -> FormatReport {
    check_edited_format_with(
        &crate::shell::NativeCommandSandboxAdapter,
        workspace_root,
        files,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_file_that_is_not_rust_is_left_out() {
        let root = tempfile::tempdir().unwrap();
        let files = [EditedFile {
            path: root.path().join("a.toml"),
            before: None,
        }];
        assert_eq!(
            check_edited_format(root.path(), &files).await,
            FormatReport::default()
        );
    }
}
