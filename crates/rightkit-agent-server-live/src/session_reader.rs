//! The read side of a session that a route handler holds in place of the whole daemon state.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use rightkit_agent_engine_core::FoldedTrajectory;
use rightkit_agent_engine_protocol::TranscriptMessage;
use rightkit_agent_server_log::{lock_recover, SharedStorage};
use rightkit_agent_server_session::context_fold::{self, FoldError, FoldRequest};
use rightkit_agent_server_session::side_question::{self, SideQuestionError};

use crate::live_session::LiveSession;

#[derive(Clone)]
pub struct SessionReader {
    sessions: Arc<Mutex<HashMap<String, Arc<LiveSession>>>>,
    storage: Option<SharedStorage>,
    database_path: String,
}

impl SessionReader {
    pub fn new(
        sessions: Arc<Mutex<HashMap<String, Arc<LiveSession>>>>,
        storage: Option<SharedStorage>,
        database_path: String,
    ) -> Self {
        Self {
            sessions,
            storage,
            database_path,
        }
    }

    /// Every live session.
    pub fn list(&self) -> Vec<Arc<LiveSession>> {
        lock_recover(&self.sessions, "sessions")
            .values()
            .cloned()
            .collect()
    }

    /// The durable store, when this daemon has one.
    pub fn storage(&self) -> Option<&SharedStorage> {
        self.storage.as_ref()
    }

    fn live(&self, session_id: &str) -> Option<Arc<LiveSession>> {
        lock_recover(&self.sessions, "sessions")
            .get(session_id)
            .cloned()
    }

    pub async fn fold(
        &self,
        session_id: &str,
        request: FoldRequest,
    ) -> Result<FoldedTrajectory, FoldError> {
        let session = self.live(session_id).ok_or(FoldError::MissingSession)?;
        context_fold::fold(session.context_fold_tx.as_ref(), request).await
    }

    pub async fn side_question(
        &self,
        session_id: &str,
        question: &str,
    ) -> Result<String, SideQuestionError> {
        let question = side_question::checked_question(question)?;
        let session = self
            .live(session_id)
            .ok_or(SideQuestionError::MissingSession)?;
        side_question::ask(session.side_question_tx.as_ref(), question).await
    }

    pub async fn read_fold(
        &self,
        session_id: &str,
        archive_ref: &str,
    ) -> Result<Vec<TranscriptMessage>, FoldError> {
        context_fold::read_fold(
            self.live(session_id).is_some(),
            self.storage.as_ref(),
            &self.database_path,
            session_id,
            archive_ref,
        )
        .await
    }
}
