//! A question the owner types at this computer: the task that answers it, its message in the owner's thread and the
//! answer kept there when the task ends.

use rightkit_agent_task_contract::act_params::MAX_REQUEST_BYTES;
use rightkit_agent_task_contract::device::DEVICE_REF_SCHEMA_VERSION;
use rightkit_agent_task_contract::engine_source::local_platform;
use rightkit_agent_task_contract::{DeviceRef, DirectRequest};
use rightkit_job_queue::{JobError, JobResult};
use serde_json::{json, Value};

use crate::owner_thread::{self, OwnerThread};
use crate::{job_error, FinishedTask, Journal};

/// The host's names and words for these questions.
pub struct OwnerQuestions {
    /// The task kind of a question typed here.
    pub kind: &'static str,
    /// Its idempotency key is this and the request id.
    pub key_prefix: &'static str,
    /// The chat its intent names.
    pub chat: &'static str,
    pub policy_ref: &'static str,
    /// The task kind of a question from a phone.
    pub phone_kind: &'static str,
    /// How the conversation id of a phone question that belongs to the thread starts.
    pub phone_conversations: &'static str,
    /// The author id of the answers.
    pub agent: &'static str,
    pub no_device: &'static str,
    pub wrong_task: &'static str,
}

/// One question. `show`: it is posted to the thread as the owner's message.
pub struct Question<'a> {
    pub request_id: &'a str,
    pub prompt: &'a str,
    pub show: bool,
}

impl OwnerQuestions {
    /// Submits the question, and returns the journal's receipt.
    pub fn post(
        &self,
        journal: &Journal,
        thread: &OwnerThread,
        device: impl FnOnce() -> Option<String>,
        question: &Question<'_>,
    ) -> JobResult<Value> {
        let device_id = device();
        let envelope = DirectRequest {
            kind: self.kind,
            key_prefix: self.key_prefix,
            request_id: question.request_id,
            chat: self.chat,
            prompt: question.prompt,
            policy_ref: self.policy_ref,
            owner_subject: owner_thread::OWNER_PERSON,
            device: DeviceRef {
                schema_version: DEVICE_REF_SCHEMA_VERSION,
                device_id: device_id.clone().unwrap_or_default(),
                platform: local_platform(),
                display_name: None,
            },
        }
        .into_envelope()
        .map_err(job_error)?;
        let device_id = device_id.ok_or_else(|| JobError::new("no_device_id", self.no_device))?;
        let mut body = serde_json::to_value(envelope)
            .map_err(|error| JobError::bad_input(error.to_string()))?;
        body["params"] = json!({ "schema_version": 1, "reply": "text" });
        let message = if question.show {
            Some(thread.post(
                owner_thread::person(),
                &question.request_id.to_ascii_lowercase(),
                &device_id,
                question.prompt.trim(),
                None,
            )?)
        } else {
            None
        };
        let receipt = journal.submit(&body)?;
        if let (Some(message), Some(task_id)) = (message, receipt["task_id"].as_str()) {
            thread.bind(journal.owner_epoch(), &message.message, task_id, &device_id)?;
        }
        Ok(receipt)
    }

    /// Asks again for the task that ended waiting on `request_id`: `note`, then the owner's `answer` as data, cut to the
    /// limit. The id follows from the request's, so one answer asks once.
    pub fn ask_again(
        &self,
        journal: &Journal,
        thread: &OwnerThread,
        device: impl FnOnce() -> Option<String>,
        request_id: &str,
        note: &str,
        answer: &Value,
    ) -> JobResult<Value> {
        let text = format!("{note}\n\n{answer}");
        let question = Question {
            request_id: &owner_thread::derived_message_id(request_id),
            prompt: &text[..text.floor_char_boundary(MAX_REQUEST_BYTES)],
            show: false,
        };
        self.post(journal, thread, device, &question)
    }

    /// The state and answer text of a question typed here; any other task is refused.
    pub fn result(&self, journal: &Journal, task_id: &str) -> JobResult<Value> {
        let task = journal.status(task_id)?;
        if task["kind"] != self.kind
            || !task["idempotency_key"]
                .as_str()
                .is_some_and(|key| key.starts_with(self.key_prefix))
        {
            return Err(JobError::new("wrong_task", self.wrong_task));
        }
        let reply = journal.result(task_id)?;
        Ok(json!({
            "task_id": reply["task_id"],
            "status": reply["status"],
            "finished": reply["finished"],
            "result": reply["result"]["text"].as_str().map(|text| json!({ "text": text })),
            "error": reply["error"],
        }))
    }

    /// Keeps the answer of a task that succeeded, when it answers a question typed here or a phone's question of the
    /// thread. `warn` hears a failure as `(event, detail)`.
    pub fn keep_answer(
        &self,
        thread: &OwnerThread,
        task: &FinishedTask<'_>,
        device: impl FnOnce() -> Option<String>,
        warn: impl Fn(&str, Value),
    ) {
        let Some(envelope) = task.envelope else {
            return;
        };
        let typed = task.kind == self.kind;
        let from_phone = task.kind == self.phone_kind
            && envelope
                .conversation_id
                .starts_with(self.phone_conversations);
        if !typed && !from_phone {
            return;
        }
        let failed =
            |event: &str, code: &str| warn(event, json!({ "task": task.id, "code": code }));
        let view = match task.journal.result(task.id) {
            Ok(view) => view,
            Err(error) => return failed("thread.reply_failed", &error.code),
        };
        let Some(answer) = view["result"]["text"].as_str() else {
            return failed("thread.reply_failed", "no_text");
        };
        if typed && !envelope.idempotency_key.starts_with(self.key_prefix) {
            return;
        }
        let Some(device) = device() else {
            return;
        };
        if let Err(error) = thread.keep_reply(self.agent, task.id, &device, answer) {
            let event = if typed {
                "thread.reply_failed"
            } else {
                "thread.keep_failed"
            };
            failed(event, &error.code);
        }
    }
}
