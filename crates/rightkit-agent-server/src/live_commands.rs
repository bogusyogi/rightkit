//! Requests delivered to a running session. The live task owns the response channels.
//! Both the task and the reader resolve archives relative to the session database.

use std::path::{Path as FsPath, PathBuf};

#[derive(Debug)]
pub struct ContextFoldCommand {
    pub subtask_id: String,
    pub start_marker: String,
    pub end_marker: String,
    pub summary: String,
    pub response: tokio::sync::oneshot::Sender<
        Result<
            rightkit_agent_engine_core::FoldedTrajectory,
            rightkit_agent_engine_core::ContextFoldError,
        >,
    >,
}

/// A side question handed to the live engine task, which answers it between turns.
#[derive(Debug)]
pub struct SideQuestionCommand {
    pub question: String,
    pub response: tokio::sync::oneshot::Sender<Result<String, String>>,
}

pub(crate) fn session_fold_archive_dir(
    database_path: &str,
    session_id: &str,
) -> Result<PathBuf, String> {
    let database = FsPath::new(database_path);
    let parent = database
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(|| "context-fold archive root is unavailable".to_string())?;
    Ok(rightkit_agent_engine_core::session_archive_dir(
        &parent.join("context-folds"),
        session_id,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_directory_uses_the_database_parent() {
        let database = FsPath::new("workspace").join("state.db");
        let expected = rightkit_agent_engine_core::session_archive_dir(
            &FsPath::new("workspace").join("context-folds"),
            "session",
        );
        assert_eq!(
            session_fold_archive_dir(database.to_str().unwrap(), "session").unwrap(),
            expected
        );
        assert!(session_fold_archive_dir("state.db", "session").is_err());
    }
}
