//! The phone alert worker of a resident host: which phone a finished task belongs to, item alerts
//! and their delivery record, approval escalation, watched chat replies, and the pass that runs
//! them with panic containment. Titles, the bundle id, the files and every read of the host's
//! state are the host's values.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use super::{
    alert_error_code, deliver as send_with_retry, item_alert_result, ApprovalsAlerts, ChatSource,
    Environment, FileTokenStore, Outcome, PhoneAlert, PhoneAlertSender, Registration, ReplyWatch,
    ReplyWatches, SenderSlot, Unreadable,
};

/// How often the pass runs.
pub const PASS_EVERY: Duration = Duration::from_secs(30);

const CHAT_WATCH_MAX: usize = 64;
const CHAT_WATCH_MS: u64 = 6 * 60 * 60 * 1000;

/// What marks a chat's newest reply: its time in ms and its length.
pub type ReplyMark = (Option<u64>, usize);

/// A chat a phone asked to hear back from.
pub type ChatWatch = ReplyWatch<ReplyMark>;

/// The alert titles.
pub struct AlertTitles {
    pub item: &'static str,
    pub urgent: &'static str,
    pub answer: &'static str,
    pub answer_failed: &'static str,
    pub request_done: &'static str,
    pub request_failed: &'static str,
    pub approval: &'static str,
    pub chat: &'static str,
    pub act_done: &'static str,
    pub act_failed: &'static str,
}

/// An item alert owed to a phone.
pub struct OwedPhoneAlert {
    pub device_id: String,
    pub item_id: String,
    pub urgent: bool,
}

/// What the host gives the worker.
pub struct PhoneAlertsHost {
    pub bundle_id: &'static str,
    pub titles: AlertTitles,
    pub ask_thread: &'static str,
    pub act_thread: &'static str,
    pub tokens_file: fn() -> PathBuf,
    pub approvals_file: fn() -> PathBuf,
    pub warn: fn(&str, Value),
    /// Whether item alerts are sent elsewhere for now.
    pub paused: fn() -> bool,
    /// The item alerts owed to these phones.
    pub route: fn(&[String]) -> Result<Vec<OwedPhoneAlert>, String>,
    /// An item alert reached a phone: `(item_id, device_id)`.
    pub delivered: fn(&str, &str),
    /// The ids of the approvals waiting now.
    pub waiting: fn() -> Vec<String>,
    pub computer_in_use: fn() -> bool,
    /// Told how each step of a pass ended.
    pub ended: fn(&str, std::thread::Result<()>),
    pub chats: &'static (dyn ChatSource<ReplyMark> + Sync),
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The worker and its state. One per process, in a `static`.
pub struct PhoneAlerts {
    host: PhoneAlertsHost,
    store: OnceLock<FileTokenStore>,
    sender: OnceLock<SenderSlot>,
    approvals: OnceLock<ApprovalsAlerts>,
    watches: ReplyWatches<ReplyMark>,
    said: AtomicBool,
}

impl PhoneAlerts {
    pub const fn new(host: PhoneAlertsHost) -> Self {
        Self {
            host,
            store: OnceLock::new(),
            sender: OnceLock::new(),
            approvals: OnceLock::new(),
            watches: ReplyWatches::new(CHAT_WATCH_MAX, CHAT_WATCH_MS),
            said: AtomicBool::new(false),
        }
    }

    /// The registered device tokens.
    pub fn tokens(&self) -> &FileTokenStore {
        self.store.get_or_init(|| {
            let warn = self.host.warn;
            FileTokenStore::new((self.host.tokens_file)())
                .with_unreadable_hook(move || warn("push.tokens_unreadable", json!({})))
        })
    }

    /// Registers the token a phone reported and returns the reply ([`super::registration_reply`]).
    pub fn register_reply(
        &self,
        device_id: &str,
        params: &Value,
    ) -> Result<Value, super::RegisterRefusal> {
        super::registration_reply(params, self.host.bundle_id, |token, environment| {
            self.register(device_id, token, environment)
        })
    }

    pub fn register(
        &self,
        device_id: &str,
        token: String,
        environment: Environment,
    ) -> Result<bool, String> {
        self.tokens().put(
            device_id,
            Registration {
                token,
                environment,
                bundle_id: self.host.bundle_id.to_string(),
                registered_ms: now_ms(),
            },
        )
    }

    pub fn forget(&self, device_id: &str) {
        self.tokens().remove(device_id, None);
    }

    pub fn has_token(&self, device_id: &str) -> bool {
        self.tokens().has(device_id)
    }

    fn warn(&self, event: &str, detail: Value) {
        (self.host.warn)(event, detail);
    }

    fn alert(&self, title: &str, item_id: &str) -> Result<PhoneAlert, &'static str> {
        PhoneAlert::new(title, item_id).map_err(|error| alert_error_code(&error))
    }

    /// [`Self::alert`], logging why one was skipped.
    fn alert_or_warn(&self, title: &str, item_id: &str) -> Option<PhoneAlert> {
        match self.alert(title, item_id) {
            Ok(alert) => Some(alert),
            Err(code) => {
                self.warn("push.alert_skipped", json!({ "reason": code }));
                None
            }
        }
    }

    fn sender_slot(&self) -> &SenderSlot {
        self.sender.get_or_init(|| {
            let warn = self.host.warn;
            SenderSlot::new(move || warn("push.not_configured", json!({})))
        })
    }

    pub fn set_sender(&self, sender: Arc<dyn PhoneAlertSender>) {
        self.sender_slot().set(sender);
    }

    fn deliver(&self, device_id: &str, alert: &PhoneAlert) -> Outcome {
        let sender = self.sender_slot().get();
        send_with_retry(self.tokens(), &*sender, device_id, alert, &|reason| {
            self.warn("push.rejected", json!({ "reason": reason }));
        })
    }

    fn deliver_on_thread(&'static self, name: &str, device_id: String, alert: PhoneAlert) {
        let spawned = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                self.deliver(&device_id, &alert);
            });
        if let Err(error) = spawned {
            self.warn("push.thread_failed", json!({ "error": error.to_string() }));
        }
    }

    /// A task finished. Only one a phone asked for (`phone-ask:` or `phone-act:` idempotency key)
    /// is alerted, to that phone.
    pub fn ask_finished(&'static self, idempotency_key: &str, task_id: &str, succeeded: bool) {
        let titles = &self.host.titles;
        let (rest, word, title_done, title_failed) =
            if let Some(rest) = idempotency_key.strip_prefix("phone-ask:") {
                (rest, "ask", titles.answer, titles.answer_failed)
            } else if let Some(rest) = idempotency_key.strip_prefix("phone-act:") {
                (rest, "act", titles.request_done, titles.request_failed)
            } else {
                return;
            };
        let Some((device_id, _client)) = rest.rsplit_once(':') else {
            return;
        };
        let device_id = device_id.to_string();
        let item = format!("{word}:{task_id}");
        let title = if succeeded { title_done } else { title_failed };
        let Some(alert) = self.alert_or_warn(title, &item) else {
            return;
        };
        if self.tokens().get(&device_id).is_none() {
            return;
        }
        self.deliver_on_thread(self.host.ask_thread, device_id, alert);
    }

    /// An action the phone `phone_id` asked for ended.
    pub fn act_finished(&'static self, phone_id: &str, item_id: &str, succeeded: bool) {
        if self.tokens().get(phone_id).is_none() {
            return;
        }
        let title = if succeeded {
            self.host.titles.act_done
        } else {
            self.host.titles.act_failed
        };
        let Some(alert) = self.alert_or_warn(title, item_id) else {
            return;
        };
        self.deliver_on_thread(self.host.act_thread, phone_id.to_string(), alert);
    }

    fn item_title(&self, urgent: bool) -> &'static str {
        if urgent {
            self.host.titles.urgent
        } else {
            self.host.titles.item
        }
    }

    pub fn send_item_alert(
        &self,
        device_id: &str,
        item_id: &str,
        urgent: bool,
    ) -> Result<(), String> {
        let alert = self
            .alert(self.item_title(urgent), item_id)
            .map_err(|code| code.to_string())?;
        item_alert_result(self.deliver(device_id, &alert))
    }

    fn items_pass(&self, phones: &[String]) {
        self.tokens().retain(phones);
        if (self.host.paused)() {
            return;
        }
        let holding: Vec<String> = phones
            .iter()
            .filter(|id| self.tokens().has(id))
            .cloned()
            .collect();
        let owed = match (self.host.route)(&holding) {
            Ok(owed) => owed,
            Err(error) => {
                self.warn("push.pass_failed", json!({ "message": error }));
                return;
            }
        };
        for owed_alert in owed {
            let built = match self.alert(self.item_title(owed_alert.urgent), &owed_alert.item_id) {
                Ok(built) => built,
                Err(code) => {
                    if !self.said.swap(true, Ordering::SeqCst) {
                        self.warn("push.alert_skipped", json!({ "reason": code }));
                    }
                    continue;
                }
            };
            if self.deliver(&owed_alert.device_id, &built) == Outcome::Delivered {
                (self.host.delivered)(&owed_alert.item_id, &owed_alert.device_id);
            }
        }
    }

    fn approvals_pass(&self, phones: &[String]) {
        let waiting = (self.host.waiting)();
        let now = i64::try_from(now_ms() / 1000).unwrap_or(i64::MAX);
        let approvals = self
            .approvals
            .get_or_init(|| ApprovalsAlerts::new((self.host.approvals_file)()));
        approvals.deliver_due(&waiting, now, self.host.computer_in_use, |id| {
            let Ok(built) = self.alert(self.host.titles.approval, id) else {
                return false;
            };
            let mut delivered = false;
            for phone in phones.iter().filter(|p| self.tokens().has(p)) {
                if self.deliver(phone, &built) == Outcome::Delivered {
                    delivered = true;
                }
            }
            delivered
        });
    }

    /// Runs one chat send for a phone. The watch for the reply is prepared before `send`, when the
    /// chat is on a `computer` and the phone asked for it, and added only when the send succeeds.
    ///
    /// # Errors
    ///
    /// What `send` answers.
    pub fn around_chat_send<E>(
        &self,
        computer: Option<&str>,
        phone: &str,
        params: &Value,
        send: impl FnOnce() -> Result<Value, E>,
    ) -> Result<Value, E> {
        watched(
            || computer.and_then(|computer| self.chat_send_starts(computer, phone, params)),
            send,
            |watch, sent| self.chat_sent(watch, sent),
        )
    }

    /// The watch to add once the send has happened, when the phone asked to hear the reply.
    fn chat_send_starts(&self, computer: &str, phone: &str, params: &Value) -> Option<ChatWatch> {
        if params["notifyReply"].as_bool() != Some(true) {
            return None;
        }
        let chat = params["chat"].as_str()?;
        match self
            .watches
            .begin(self.host.chats, computer, phone, chat, now_ms())
        {
            Ok(watch) => Some(watch),
            Err(Unreadable) => {
                self.warn("push.alert_skipped", json!({ "reason": "chat_unreadable" }));
                None
            }
        }
    }

    /// The send answered `sent`.
    fn chat_sent(&self, mut watch: ChatWatch, sent: &Value) {
        if sent["deduplicated"].as_bool() == Some(true)
            || matches!(sent["state"].as_str(), Some("refused" | "unsupported"))
        {
            return;
        }
        if let Some(chat) = sent["chat"].as_str() {
            watch.chat = chat.to_string();
        }
        self.watches.add(watch);
    }

    /// The phone read a chat and was answered `answer`.
    pub fn chat_read(&self, phone: &str, answer: &Value) {
        let Some(chat) = answer["chat"].as_str() else {
            return;
        };
        let Some(turn) = answer["turns"].as_array().and_then(|turns| turns.last()) else {
            return;
        };
        if turn["role"] != "assistant" {
            return;
        }
        self.watches.read(self.host.chats, phone, chat, |reply| {
            turn["tsMs"].as_u64() == reply.0
        });
    }

    fn chats_pass(&self, phones: &[String]) {
        self.watches
            .pass(self.host.chats, now_ms(), phones, |watch| {
                let item = format!("chat:{}:{}", watch.computer, watch.chat);
                match self.alert_or_warn(self.host.titles.chat, &item) {
                    Some(built) => self.deliver(&watch.phone, &built) == Outcome::Retry,
                    None => false,
                }
            });
    }

    fn step(&self, name: &str, step: impl FnOnce()) {
        (self.host.ended)(
            name,
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(step)),
        );
    }

    /// The pass, every [`PASS_EVERY`] on the caller's thread until `stop`; `phones` answers the
    /// paired phones, or `None` to skip a pass.
    pub fn run(&self, phones: impl Fn() -> Option<Vec<String>>, stop: impl Fn() -> bool) {
        let mut idle = PASS_EVERY;
        loop {
            while idle > Duration::ZERO {
                if stop() {
                    return;
                }
                rightkit_wait::named("push run pause").settle(Duration::from_secs(1));
                idle = idle.saturating_sub(Duration::from_secs(1));
            }
            idle = PASS_EVERY;
            if let Some(phones) = phones() {
                self.step("push_pass", || self.items_pass(&phones));
                self.step("approvals_pass", || self.approvals_pass(&phones));
                self.step("chats_pass", || self.chats_pass(&phones));
            }
        }
    }
}

/// `prepare`, then `send`, then `arm` what was prepared only if the send succeeded.
fn watched<W, E>(
    prepare: impl FnOnce() -> Option<W>,
    send: impl FnOnce() -> Result<Value, E>,
    arm: impl FnOnce(W, &Value),
) -> Result<Value, E> {
    let watch = prepare();
    let sent = send()?;
    if let Some(watch) = watch {
        arm(watch, &sent);
    }
    Ok(sent)
}

#[cfg(test)]
mod send_order_tests {
    use super::*;
    use std::cell::RefCell;

    fn run(answer: Result<Value, ()>) -> (Result<Value, ()>, Vec<&'static str>) {
        let steps = RefCell::new(Vec::new());
        let sent = watched(
            || {
                steps.borrow_mut().push("prepare");
                Some(())
            },
            || {
                steps.borrow_mut().push("send");
                answer
            },
            |(), _| steps.borrow_mut().push("arm"),
        );
        (sent, steps.into_inner())
    }

    #[test]
    fn a_reply_watch_is_prepared_before_the_send_and_added_after_it_succeeds() {
        let (sent, steps) = run(Ok(Value::Null));
        assert!(sent.is_ok());
        assert_eq!(steps, ["prepare", "send", "arm"]);
        let (sent, steps) = run(Err(()));
        assert!(sent.is_err());
        assert_eq!(steps, ["prepare", "send"]);
    }
}
