//! What a mailbox item is, and what a collected one does: who may have left it, which methods are
//! taken late, and whether it is done, answered or tried again.

use std::marker::PhantomData;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use rightkit_fs::digest::hex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::identity::{PeerInfo, PeerTrust};
use crate::queue::{LogLevel, MailQueue, QueueHost, Taken};
use crate::small_item::{HELD, NO_SCREEN, UNSUPPORTED};
use crate::{KeyStore, KeysUnreadable, MeshError, SealedKeyStore, SyncMesh};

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

/// What the host supplies to a [`Mail`].
pub trait MailNames {
    /// The queue's state file, under the root given to [`Mail::new`].
    const STATE_FILE: &'static str;
    /// How long the mailbox keeps an item.
    const KEPT_MS: u64;
    fn error_code(error: &MeshError) -> &'static str;
    fn log(level: LogLevel, event: &'static str, fields: Value);
}

/// Open the sealed pair-key file. An unreadable file is logged and the store starts empty.
pub fn open_keys<N: MailNames>(
    path: std::path::PathBuf,
    domain: &[u8],
    record: [u8; 16],
    seed: &[u8; 32],
) -> SealedKeyStore {
    let (store, unreadable) = SealedKeyStore::open(path, domain, record, seed);
    if let Some(reason) = unreadable {
        let reason = match reason {
            KeysUnreadable::Sealed(error) => N::error_code(&error).to_string(),
            KeysUnreadable::Read(kind) => kind.to_string(),
        };
        N::log(
            LogLevel::Error,
            "device.mailbox.keys_unreadable",
            json!({ "reason": reason }),
        );
    }
    store
}

fn encode(item: &MailItem) -> Result<Vec<u8>, MeshError> {
    serde_json::to_vec(item).map_err(|e| MeshError::Store(e.to_string()))
}

fn receipt(seq: u64, verdict: u8) -> (&'static str, Vec<u8>) {
    let item = MailItem::Receipt { seq, verdict };
    (item.kind(), encode(&item).unwrap_or_default())
}

/// [`MailItem`]s as JSON over a [`MailQueue`].
pub struct Mail<N: MailNames> {
    queue: MailQueue,
    trust: Arc<dyn PeerTrust>,
    names: PhantomData<fn() -> N>,
}

impl<N: MailNames> Mail<N> {
    pub fn new(
        mesh: Arc<SyncMesh>,
        trust: Arc<dyn PeerTrust>,
        keys: Arc<dyn KeyStore>,
        root: &Path,
    ) -> Mail<N> {
        let host = QueueHost {
            eligible: own_computer_platform,
            receipt,
            error_code: N::error_code,
            log: N::log,
            kept_ms: N::KEPT_MS,
        };
        Mail {
            queue: MailQueue::new(mesh, trust.clone(), keys, root.join(N::STATE_FILE), host),
            trust,
            names: PhantomData,
        }
    }

    pub fn deposit(&self, to: &[u8; 32], item: &MailItem) -> Result<u64, MeshError> {
        self.queue.deposit(to, item.kind(), &encode(item)?)
    }

    pub fn deposit_unless(
        &self,
        to: &[u8; 32],
        item: &MailItem,
        done: impl FnOnce() -> bool,
    ) -> Result<Option<u64>, MeshError> {
        self.queue
            .deposit_unless(to, item.kind(), &encode(item)?, done)
    }

    pub fn woke(&self) {
        self.queue.woke();
    }

    /// One queue round. An item that cannot be read is done.
    pub fn round(&self, handle: &dyn Fn(&PeerInfo, MailItem) -> Taken) -> bool {
        let members = self.trust.members();
        self.queue.round(
            &members,
            &|from, bytes| match serde_json::from_slice::<MailItem>(bytes) {
                Ok(item) => (item.kind(), handle(from, item)),
                Err(_) => ("unreadable", Taken::Done),
            },
        )
    }
}

/// The process's current [`Mail`].
pub struct MailSlot<N: MailNames>(Mutex<Option<Arc<Mail<N>>>>);

impl<N: MailNames> MailSlot<N> {
    pub const fn new() -> MailSlot<N> {
        MailSlot(Mutex::new(None))
    }

    fn lock(&self) -> MutexGuard<'_, Option<Arc<Mail<N>>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set(&self, mail: Option<Arc<Mail<N>>>) {
        *self.lock() = mail;
    }

    /// The mail, only while its mailbox is configured.
    pub fn current(&self) -> Option<Arc<Mail<N>>> {
        self.lock().clone().filter(|mail| mail.queue.ready())
    }

    pub fn forget(&self, peer: &[u8; 32]) {
        let Some(mail) = self.lock().clone() else {
            return;
        };
        mail.queue.forget(peer);
    }
}

impl<N: MailNames> Default for MailSlot<N> {
    fn default() -> Self {
        Self::new()
    }
}
