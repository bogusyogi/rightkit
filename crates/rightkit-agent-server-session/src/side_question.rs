//! One read-only side question put to a running session.

use std::time::Duration;

use tokio::sync::{
    mpsc::{self, error::TrySendError},
    oneshot,
};

use crate::live_commands::SideQuestionCommand;

pub const MAX_QUESTION_BYTES: usize = 16 * 1024;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug)]
pub enum SideQuestionError {
    InvalidQuestion,
    MissingSession,
    NoChannel,
    Busy,
    ClosedChannel,
    Timeout,
    Engine(String),
}

/// The question as the engine takes it: trimmed, not empty and within the size limit.
pub fn checked_question(question: &str) -> Result<String, SideQuestionError> {
    let question = question.trim();
    if question.is_empty() || question.len() > MAX_QUESTION_BYTES {
        return Err(SideQuestionError::InvalidQuestion);
    }
    Ok(question.to_string())
}

/// Ask a live session one side question, through the channel its engine task reads.
pub async fn ask(
    sender: Option<&mpsc::Sender<SideQuestionCommand>>,
    question: String,
) -> Result<String, SideQuestionError> {
    let sender = sender.ok_or(SideQuestionError::NoChannel)?;
    let (response, receiver) = oneshot::channel();
    sender
        .try_send(SideQuestionCommand { question, response })
        .map_err(|error| match error {
            TrySendError::Full(_) => SideQuestionError::Busy,
            TrySendError::Closed(_) => SideQuestionError::ClosedChannel,
        })?;
    tokio::time::timeout(ANSWER_TIMEOUT, receiver)
        .await
        .map_err(|_| SideQuestionError::Timeout)?
        .map_err(|_| SideQuestionError::ClosedChannel)?
        .map_err(SideQuestionError::Engine)
}
