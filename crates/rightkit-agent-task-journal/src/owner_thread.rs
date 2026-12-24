//! The owner's one thread over the journal database: posting and reading messages, linking a
//! message to the task it opened, and listing tasks with their links.

use std::path::PathBuf;
use std::time::Duration;

use rightkit_agent_task_contract::task::TASK_LINKS_SCHEMA_VERSION;
use rightkit_agent_task_contract::thread::MAX_MESSAGE_BODY_BYTES;
use rightkit_agent_task_contract::{
    AuthorKind, Claim, ClaimHolder, ClaimTerm, Message, MessageAuthor, PersonScope, TaskLinks,
};
use rightkit_job_queue::rusqlite::Connection;
use rightkit_job_queue::{JobError, JobResult};
use serde_json::{json, Value};

use crate::{
    automation_stop, begin_task, changes_since, get_task_links, get_thread, link_message_task,
    now_ms, post_message, read_messages, Journal, NewMessage, PostedMessage, TaskError,
    COLLECTION_TASK,
};

pub const OWNER_PERSON: &str = "owner";
const BUSY: Duration = Duration::from_secs(5);
const CLAIM_TTL_MS: u64 = 3_600_000;
const MEMBERSHIP_REVISION_UNSET: u64 = 0;
const MESSAGE_ID_MAX: usize = 128;
const PAGE_DEFAULT: u64 = 50;
const PAGE_MAX: u64 = 200;

pub fn scope() -> PersonScope {
    PersonScope::new(OWNER_PERSON, None)
}

pub fn person() -> MessageAuthor {
    MessageAuthor {
        kind: AuthorKind::Person,
        author_id: OWNER_PERSON.to_string(),
    }
}

pub fn agent(id: &str) -> MessageAuthor {
    MessageAuthor {
        kind: AuthorKind::Agent,
        author_id: id.to_string(),
    }
}

pub fn plain_message_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MESSAGE_ID_MAX
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

pub fn fresh_message_id() -> JobResult<String> {
    let mut bytes = [0u8; 16];
    rightkit_crypto::random_fill(&mut bytes).map_err(|_| {
        JobError::new(
            "entropy_unavailable",
            "the system random source could not be read",
        )
    })?;
    Ok(format!("m-{}", rightkit_crypto::hex_encode(&bytes)))
}

/// The id a message derived from `seed` always has, in the form of a UUID.
pub fn derived_message_id(seed: &str) -> String {
    let digest = rightkit_crypto::sha256(seed.as_bytes());
    let hex = rightkit_crypto::hex_encode(&digest[..16]);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// `text` cut at a character boundary to what one message may hold.
pub fn cap_message(text: &str) -> &str {
    &text[..text.floor_char_boundary(MAX_MESSAGE_BODY_BYTES)]
}

/// The `after` and `limit` of a paged read.
pub fn page_params(params: &Value) -> JobResult<(u64, usize)> {
    let number = |key: &str, fallback: u64| -> JobResult<u64> {
        match params.get(key) {
            None | Some(Value::Null) => Ok(fallback),
            Some(value) => value.as_u64().ok_or_else(|| {
                JobError::bad_input(format!("param `{key}` must be a whole number"))
            }),
        }
    };
    let after = number("after", 0)?;
    let limit = number("limit", PAGE_DEFAULT)?.clamp(1, PAGE_MAX);
    Ok((after, usize::try_from(limit).unwrap_or(1)))
}

fn unavailable(error: impl std::fmt::Display) -> JobError {
    JobError::new("records_unavailable", error.to_string())
}

fn first_text(value: &Value, keys: &[&str]) -> Option<String> {
    match value {
        Value::Object(map) => {
            for key in keys {
                if let Some(Value::String(text)) = map.get(*key) {
                    if !text.is_empty() {
                        return Some(text.clone());
                    }
                }
            }
            map.values().find_map(|inner| first_text(inner, keys))
        }
        Value::Array(items) => items.iter().find_map(|inner| first_text(inner, keys)),
        _ => None,
    }
}

/// The thread in the journal database at one path. Each call opens its own connection.
pub struct OwnerThread {
    db: PathBuf,
}

impl OwnerThread {
    pub fn new(db: PathBuf) -> OwnerThread {
        OwnerThread { db }
    }

    pub fn with<T>(&self, run: impl FnOnce(&Connection) -> JobResult<T>) -> JobResult<T> {
        let conn = Connection::open(&self.db).map_err(unavailable)?;
        conn.busy_timeout(BUSY).map_err(unavailable)?;
        run(&conn)
    }

    pub fn post(
        &self,
        author: MessageAuthor,
        message_id: &str,
        device: &str,
        body: &str,
        task_id: Option<&str>,
    ) -> JobResult<PostedMessage> {
        let new = NewMessage {
            message_id: message_id.to_string(),
            origin_device: device.to_string(),
            author,
            body: body.to_string(),
            task_id: task_id.map(str::to_string),
        };
        self.with(|conn| post_message(conn, &scope(), &new, now_ms()))
    }

    /// [`OwnerThread::post`] for a copy of a question or an answer: blank text writes nothing and
    /// long text is cut to one message.
    pub fn keep(
        &self,
        author: MessageAuthor,
        message_id: &str,
        device: &str,
        text: &str,
        task_id: Option<&str>,
    ) -> JobResult<()> {
        if text.trim().is_empty() {
            return Ok(());
        }
        self.post(author, message_id, device, cap_message(text), task_id)
            .map(|_| ())
    }

    /// Keeps the answer of a finished task; the id follows from the task's.
    pub fn keep_reply(
        &self,
        agent_id: &str,
        task_id: &str,
        device: &str,
        text: &str,
    ) -> JobResult<()> {
        let reply_id = format!("reply-{task_id}");
        self.keep(agent(agent_id), &reply_id, device, text, Some(task_id))
    }

    /// Keeps the question a phone asked, not yet linked to its task.
    pub fn keep_phone_question(
        &self,
        task_id: &str,
        device: &str,
        question: &str,
    ) -> JobResult<()> {
        self.keep(
            person(),
            &format!("phone-{task_id}"),
            device,
            question,
            None,
        )
    }

    /// Keeps a question and its answer that no task ran for. Each is kept even when the other fails; `failed` hears it.
    pub fn keep_exchange(
        &self,
        agent_id: &str,
        message_id: &str,
        device: &str,
        question: &str,
        answer: &str,
        failed: impl Fn(JobError),
    ) {
        if let Err(error) = self.keep(person(), message_id, device, question, None) {
            failed(error);
        }
        let reply_id = format!("{message_id}-reply");
        if let Err(error) = self.keep(agent(agent_id), &reply_id, device, answer, None) {
            failed(error);
        }
    }

    /// [`keep_exchange`](Self::keep_exchange) under a fresh message id, for a question answered
    /// while agent requests are on, on a computer that has a device id. `on` is the switch.
    pub fn keep_fresh_exchange(
        &self,
        agent_id: &str,
        on: bool,
        device: impl FnOnce() -> Option<String>,
        question: &str,
        answer: &str,
        failed: impl Fn(JobError),
    ) {
        if !on {
            return;
        }
        let Some(device) = device() else {
            return;
        };
        match fresh_message_id() {
            Ok(id) => self.keep_exchange(agent_id, &id, &device, question, answer, failed),
            Err(error) => failed(error),
        }
    }

    /// Refuses with `stopped` while the owner has stopped all automation, and when that cannot be read.
    pub fn require_not_stopped(&self, stopped: &str) -> Result<(), TaskError> {
        match self.with(automation_stop) {
            Ok(stop) if !stop.stopped => Ok(()),
            Ok(_) => Err(TaskError::new("automation_stopped", stopped)),
            Err(error) => Err(error.into()),
        }
    }

    /// Links `message` to the task it opened and, the first time, records the task's links and
    /// the originating computer's claim on it.
    pub fn bind(
        &self,
        epoch: u64,
        message: &Message,
        task_id: &str,
        device: &str,
    ) -> JobResult<()> {
        self.with(|conn| {
            link_message_task(
                conn,
                &message.thread_id,
                &message.message_id,
                task_id,
                device,
                now_ms(),
            )?;
            if get_task_links(conn, task_id)?.is_some() {
                return Ok(());
            }
            let links = TaskLinks {
                schema_version: TASK_LINKS_SCHEMA_VERSION,
                task_id: task_id.to_string(),
                scope: message.scope.clone(),
                origin_device: device.to_string(),
                runner: None,
                thread_id: Some(message.thread_id.clone()),
                message_id: Some(message.message_id.clone()),
                run_profile: None,
                owner: None,
            };
            let claim = Claim::originated(
                task_id,
                message.scope.clone(),
                ClaimHolder {
                    device_id: device.to_string(),
                    always_on: false,
                },
                ClaimTerm {
                    generation: epoch,
                    membership_revision: MEMBERSHIP_REVISION_UNSET,
                    now_ms: u64::try_from(now_ms()).unwrap_or(0),
                    ttl_ms: CLAIM_TTL_MS,
                },
            );
            begin_task(conn, &links, &claim, now_ms())?;
            Ok(())
        })
    }

    /// One page of the thread: `thread_id`, `device_id`, `last_order` and `messages`.
    pub fn read(&self, params: &Value, device: impl Fn() -> Option<String>) -> JobResult<Value> {
        let (after, limit) = page_params(params)?;
        self.with(|conn| {
            let Some(thread) = get_thread(conn, &scope())? else {
                return Ok(json!({
                    "thread_id": Value::Null,
                    "device_id": device(),
                    "last_order": 0,
                    "messages": [],
                }));
            };
            let messages = read_messages(conn, &thread.thread_id, after, limit)?;
            Ok(json!({
                "thread_id": thread.thread_id,
                "device_id": device(),
                "last_order": thread.last_order,
                "messages": messages,
            }))
        })
    }

    /// Posts a message a client asked for: `text`, `author` (`person` or `agent`), `authorId` and
    /// `messageId`.
    pub fn post_from_params(
        &self,
        params: &Value,
        device: impl FnOnce() -> JobResult<String>,
    ) -> JobResult<Value> {
        let text = params
            .get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| JobError::bad_input("`text` is required"))?;
        if text.len() > MAX_MESSAGE_BODY_BYTES {
            return Err(JobError::bad_input("`text` is too long for one message"));
        }
        let device = device()?;
        let author = match params
            .get("author")
            .and_then(Value::as_str)
            .unwrap_or("person")
        {
            "person" => person(),
            "agent" => {
                let id = params
                    .get("authorId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| JobError::bad_input("an agent message needs `authorId`"))?;
                agent(id)
            }
            _ => return Err(JobError::bad_input("`author` is `person` or `agent`")),
        };
        let message_id = match params.get("messageId").and_then(Value::as_str) {
            Some(id) if plain_message_id(id) => id.to_string(),
            Some(_) => return Err(JobError::bad_input("`messageId` is not a plain id")),
            None => fresh_message_id()?,
        };
        let posted = self.post(author, &message_id, &device, text, None)?;
        Ok(json!({ "message": posted.message, "duplicate": posted.duplicate }))
    }

    /// One page of changed tasks: each with its title, state, links and the journal's view.
    pub fn task_list(&self, journal: &Journal, params: &Value) -> JobResult<Value> {
        let (after, limit) = page_params(params)?;
        let rows = self.with(|conn| changes_since(conn, COLLECTION_TASK, after, limit))?;
        let mut next = after;
        let mut tasks = Vec::new();
        for row in rows {
            next = row.change_seq;
            let Some(links) = row.body else {
                continue;
            };
            let task = journal.status(&row.record_id).ok();
            let text = task
                .as_ref()
                .and_then(|t| first_text(t, &["goal", "title", "quote"]));
            let state = task.as_ref().and_then(|t| {
                ["state", "status"]
                    .iter()
                    .find_map(|key| t.get(*key).and_then(Value::as_str))
                    .map(str::to_owned)
            });
            tasks.push(json!({
                "id": row.record_id,
                "title": text,
                "goal": text,
                "state": state,
                "links": links,
                "task": task,
            }));
        }
        Ok(json!({ "tasks": tasks, "next": next }))
    }
}
