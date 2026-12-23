//! What a mailbox item is, and what a collected one does: who may have left it, which methods are
//! taken late, and whether it is done, answered or tried again.

use rightkit_fs::digest::hex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::identity::PeerInfo;
use crate::queue::Taken;
use crate::small_item::{HELD, NO_SCREEN, UNSUPPORTED};

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum MailItem {
    Small { body: Value },
    Chat { method: String, params: Value },
    Link { method: String, params: Value },
    Receipt { seq: u64, verdict: u8 },
}

impl MailItem {
    pub fn kind(&self) -> &'static str {
        match self {
            MailItem::Small { .. } => "small",
            MailItem::Chat { .. } => "chat",
            MailItem::Link { .. } => "link",
            MailItem::Receipt { .. } => "receipt",
        }
    }
}

/// Only the owner's own computers use the mailbox: never a guest or a phone.
pub fn own_computer_platform(peer: &PeerInfo) -> bool {
    !peer.guest && !matches!(peer.platform.as_str(), "ios" | "android")
}

/// The host's method names that may arrive late.
#[derive(Clone, Copy, Debug)]
pub struct MailMethods<'a> {
    pub link: &'a [&'a str],
    pub chat: &'a [&'a str],
    /// The chat method whose sender is told how it ended.
    pub deliver: &'a str,
}

#[derive(Debug)]
pub struct MailRefusal {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

pub enum ChatTaken {
    /// No record of the sender.
    UnknownDevice,
    /// The device list cannot be read now.
    Unreadable,
    Served(Result<Value, MailRefusal>),
}

/// What routing reaches in the host.
pub trait MailHost {
    /// Take a small item and give its verdict.
    fn take_small(&self, from: &PeerInfo, body: &[u8]) -> u8;
    /// The receiver's verdict on an item this computer left.
    fn settled(&self, device_id: &str, seq: u64, verdict: u8);
    fn link(&self, endpoint_hex: &str, method: &str, params: &Value) -> Result<(), MailRefusal>;
    fn chat(&self, device_id: &str, method: &str, request: &Value) -> ChatTaken;
    /// A late delivery ended with `answer`.
    fn delivered(&self, params: &Value, answer: &Value);
    fn refused(&self, device_id: &str, method: &str, code: &str);
}

pub fn route(
    from: &PeerInfo,
    item: MailItem,
    methods: &MailMethods<'_>,
    host: &impl MailHost,
) -> Taken {
    if !own_computer_platform(from) {
        return Taken::Done;
    }
    match item {
        MailItem::Small { body } if body["t"] != "text" => Taken::Answer(UNSUPPORTED),
        MailItem::Small { body } => match host.take_small(from, body.to_string().as_bytes()) {
            HELD | NO_SCREEN => Taken::Later,
            verdict => Taken::Answer(verdict),
        },
        MailItem::Receipt { seq, verdict } => {
            host.settled(&from.device_id, seq, verdict);
            Taken::Done
        }
        MailItem::Link { method, params } => {
            if !methods.link.contains(&method.as_str()) {
                return Taken::Done;
            }
            match host.link(&hex(&from.endpoint), &method, &params) {
                Ok(()) => Taken::Done,
                Err(error) if error.retryable => Taken::Later,
                Err(error) => {
                    host.refused(&from.device_id, &method, &error.code);
                    Taken::Done
                }
            }
        }
        MailItem::Chat { method, params } => {
            if !methods.chat.contains(&method.as_str()) {
                return Taken::Done;
            }
            let request = json!({ "params": params });
            let answer = match host.chat(&from.device_id, &method, &request) {
                ChatTaken::UnknownDevice => return Taken::Done,
                ChatTaken::Unreadable => return Taken::Later,
                ChatTaken::Served(Ok(answer)) => answer,
                ChatTaken::Served(Err(error)) if error.retryable => return Taken::Later,
                ChatTaken::Served(Err(error)) => {
                    host.refused(&from.device_id, &method, &error.code);
                    json!({ "status": "refused", "detail": error.message })
                }
            };
            if method == methods.deliver {
                host.delivered(&request["params"], &answer);
            }
            Taken::Done
        }
    }
}
