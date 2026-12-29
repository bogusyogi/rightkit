//! This computer's chats as the reply source of a phone alert worker
//! (`rightkit_notifications::push::PhoneAlerts`).

use crate::chat::read::ReadError;
use crate::chat::read::Role;
use crate::chat::read::locate;
use crate::chat::read::read_turns;
use crate::chat::roster::local_sessions;
use crate::chat::store::Store;
use rightkit_notifications::push::ChatSource;
use rightkit_notifications::push::ReplyMark;
use rightkit_notifications::push::Unreadable;

/// Reads the chat store and the transcripts. `unavailable` is told why the store would not open.
pub struct StoreReplies {
    pub unavailable: fn(String),
}

impl ChatSource<ReplyMark> for StoreReplies {
    fn newest_reply(&self, chat: &str) -> Result<Option<ReplyMark>, Unreadable> {
        let (kind, id) = match chat.split_once(':') {
            Some((kind, id)) => (Some(kind), id),
            None => (None, chat),
        };
        let (kind, path) = match locate(kind, id) {
            Ok(found) => found,
            Err(ReadError::NotFound) => return Ok(None),
            Err(_) => return Err(Unreadable),
        };
        let read = read_turns(&kind, &path, 1).map_err(|_| Unreadable)?;
        Ok(read
            .turns
            .last()
            .filter(|turn| turn.role == Role::Assistant)
            .map(|turn| (turn.ts_ms, turn.text.len())))
    }

    fn busy_chats(&self) -> Option<Vec<String>> {
        let store = match Store::open_default() {
            Ok(store) => store,
            Err(error) => {
                (self.unavailable)(error.to_string());
                return None;
            }
        };
        Some(
            local_sessions(&store)
                .into_iter()
                .filter(|session| session.status == "busy")
                .map(|session| format!("{}:{}", session.kind, session.id))
                .collect(),
        )
    }
}
