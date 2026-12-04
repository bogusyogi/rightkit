//! Thread and message records: one conversation per person, shared by every computer and the phone, in
//! one order.
//!
//! A message carries the computer it came from, who wrote it, its place in the thread and the task it
//! opened or continued. The thread hands out the order numbers ([`Thread::next_message`]); a retried post
//! with the same `message_id` is the same message, so it is never recorded twice.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::principal::{IdError, PersonScope, check_id};

/// Version of the [`Thread`] record.
pub const THREAD_SCHEMA_VERSION: u32 = 1;
/// Version of the [`Message`] record.
pub const MESSAGE_SCHEMA_VERSION: u32 = 1;
/// Vocabulary version for [`AuthorKind`].
pub const AUTHOR_KIND_SCHEMA_VERSION: u32 = 1;
/// Longest message body, in bytes.
pub const MAX_MESSAGE_BODY_BYTES: usize = 65_536;

/// Who wrote a message. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthorKind {
    /// The person, from any computer or the phone.
    Person,
    /// The agent (a primary agent or a specialist; `author_id` says which).
    Agent,
    /// The engine, for a notice that is neither the person's nor the agent's.
    System,
}

/// Who wrote one message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageAuthor {
    pub kind: AuthorKind,
    /// The person id, the agent id or the system component.
    pub author_id: String,
}

/// The conversation of one person. One thread per owner: `thread_id` is [`thread_id_for`] of the scope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub schema_version: u32,
    pub thread_id: String,
    pub scope: PersonScope,
    /// Order number of the last message; 0 before the first.
    pub last_order: u64,
    pub created_at_ms: u64,
}

/// One message in a thread.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub schema_version: u32,
    pub thread_id: String,
    /// Stable id chosen by the origin before it posts. A retry with the same id is the same message.
    pub message_id: String,
    /// Place in the thread, starting at 1 with no gaps, given by the thread.
    pub order: u64,
    pub scope: PersonScope,
    /// Id of the computer the message was written on.
    pub origin_device: String,
    pub author: MessageAuthor,
    pub body: String,
    /// The task this message opened or continued, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    pub created_at_ms: u64,
}

/// Why a thread or message is refused.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ThreadError {
    #[error("{0}")]
    Id(#[from] IdError),
    #[error("the message body must be 1 to 65536 bytes")]
    Body,
    #[error("the message belongs to another person's thread")]
    WrongThread,
    #[error("message order must follow the thread's last order")]
    Order,
}

/// The id of a person's thread: one per person, the same on every computer.
pub fn thread_id_for(scope: &PersonScope) -> String {
    let digest = rightkit_crypto::hex_encode(&rightkit_crypto::sha256(
        format!("rightkit.thread.v1\0{}", scope.person_id).as_bytes(),
    ));
    format!("thr_{}", &digest[..32])
}

impl Thread {
    pub fn new(scope: PersonScope, now_ms: u64) -> Self {
        Self {
            schema_version: THREAD_SCHEMA_VERSION,
            thread_id: thread_id_for(&scope),
            scope,
            last_order: 0,
            created_at_ms: now_ms,
        }
    }

    /// Records the next message: validates it, gives it the next order number and advances the thread.
    /// The thread is unchanged when it refuses.
    pub fn next_message(
        &mut self,
        message_id: &str,
        origin_device: &str,
        author: MessageAuthor,
        body: &str,
        task_id: Option<String>,
        now_ms: u64,
    ) -> Result<Message, ThreadError> {
        check_id("message_id", message_id)?;
        check_id("origin_device", origin_device)?;
        check_id("author_id", &author.author_id)?;
        if let Some(task) = &task_id {
            check_id("task_id", task)?;
        }
        if body.trim().is_empty() || body.len() > MAX_MESSAGE_BODY_BYTES {
            return Err(ThreadError::Body);
        }
        let order = self.last_order + 1;
        self.last_order = order;
        Ok(Message {
            schema_version: MESSAGE_SCHEMA_VERSION,
            thread_id: self.thread_id.clone(),
            message_id: message_id.to_string(),
            order,
            scope: self.scope.clone(),
            origin_device: origin_device.to_string(),
            author,
            body: body.to_string(),
            task_id,
            created_at_ms: now_ms,
        })
    }
}

impl Message {
    /// Checks a message read back from a store against its thread: same thread, same person, a
    /// well-formed body and an order the thread has reached.
    pub fn validate_in(&self, thread: &Thread) -> Result<(), ThreadError> {
        if self.thread_id != thread.thread_id || !self.scope.same_person(&thread.scope) {
            return Err(ThreadError::WrongThread);
        }
        check_id("message_id", &self.message_id)?;
        check_id("origin_device", &self.origin_device)?;
        check_id("author_id", &self.author.author_id)?;
        if self.body.trim().is_empty() || self.body.len() > MAX_MESSAGE_BODY_BYTES {
            return Err(ThreadError::Body);
        }
        if self.order == 0 || self.order > thread.last_order {
            return Err(ThreadError::Order);
        }
        Ok(())
    }
}
