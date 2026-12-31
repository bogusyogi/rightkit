//! Recoverable context folds: the request to a running session and the archive read.

use std::time::Duration;

use rightkit_agent_engine_core::{ContextFoldError, FoldedTrajectory};
use rightkit_agent_engine_protocol::TranscriptMessage;
use rightkit_agent_server_log::SharedStorage;
use serde::Deserialize;
use tokio::sync::{mpsc, oneshot};

use crate::live_commands::{session_fold_archive_dir, ContextFoldCommand};

const FOLD_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FoldRequest {
    pub subtask_id: String,
    pub start_marker: String,
    pub end_marker: String,
    pub summary: String,
}

#[derive(Debug)]
pub enum FoldError {
    MissingSession,
    NoChannel,
    ClosedChannel,
    Timeout,
    ArchiveDirectory,
    ReadTask,
    Engine(ContextFoldError),
}

/// Ask a live session to fold, through the channel its engine task reads.
pub async fn fold(
    sender: Option<&mpsc::Sender<ContextFoldCommand>>,
    request: FoldRequest,
) -> Result<FoldedTrajectory, FoldError> {
    let sender = sender.ok_or(FoldError::NoChannel)?;
    let (response, receiver) = oneshot::channel();
    sender
        .send(ContextFoldCommand {
            subtask_id: request.subtask_id,
            start_marker: request.start_marker,
            end_marker: request.end_marker,
            summary: request.summary,
            response,
        })
        .await
        .map_err(|_| FoldError::ClosedChannel)?;

    tokio::time::timeout(FOLD_TIMEOUT, receiver)
        .await
        .map_err(|_| FoldError::Timeout)?
        .map_err(|_| FoldError::ClosedChannel)?
        .map_err(FoldError::Engine)
}

/// Read a fold archive of a session that is live or still stored.
pub async fn read_fold(
    live: bool,
    storage: Option<&SharedStorage>,
    database_path: &str,
    session_id: &str,
    archive_ref: &str,
) -> Result<Vec<TranscriptMessage>, FoldError> {
    // Session existence is checked before any archive read. A caller cannot use
    // this read as an oracle for deleted or foreign-session archive content.
    let exists = if live {
        true
    } else if let Some(storage) = storage {
        let storage = storage.clone();
        let id = session_id.to_string();
        tokio::task::spawn_blocking(move || {
            storage
                .blocking_lock()
                .get_session(&id)
                .ok()
                .flatten()
                .is_some()
        })
        .await
        .unwrap_or(false)
    } else {
        false
    };
    if !exists {
        return Err(FoldError::MissingSession);
    }

    let dir = session_fold_archive_dir(database_path, session_id)
        .map_err(|_| FoldError::ArchiveDirectory)?;
    let archive_ref = archive_ref.to_string();
    tokio::task::spawn_blocking(move || {
        rightkit_agent_engine_core::read_folded_trajectory(&dir, &archive_ref)
    })
    .await
    .map_err(|_| FoldError::ReadTask)?
    .map_err(FoldError::Engine)
}
