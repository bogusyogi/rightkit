//! Files Chat keeps under `<the host app state dir>/chat`: per-chat inboxes
//! (JSON lines with a read cursor), linked computers (`links.json`),
//! registered chats, the hub's heartbeat, the last send/receive times
//! (`activity.json`, which owner app rings pulse on), the duplicate journal
//! (`journal.jsonl`), the per-chat delivery record (`delivered/`), persisted reply routes and
//! the outbound retry queue.
//!
//! Every replacement is a temporary file renamed into place; appends and
//! read-modify-write cycles happen under a lock. The lock is RightKit's `FileLock` on a
//! per-target lock file: an operating-system advisory lock (a POSIX record lock on unix,
//! `LockFileEx` on Windows) that the kernel drops when the holder dies, so nothing is ever
//! stolen and the lock file is never deleted. Folders are created 0o700 and files 0o600 on unix, files are opened
//! without following links, and on Windows a link or reparse point is refused.

use super::envelope::Envelope;
use super::envelope::now_ms;
use super::links::Link;
use super::receipts::Update;
use rightkit_fs::FileLock;
use rightkit_fs::FsError;
use rightkit_fs::LockOptions;
use rightkit_fs::digest::sha256_bytes;
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs;
use std::io;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

/// Per-inbox size cap; the oldest messages go first.
pub const INBOX_CAP_BYTES: u64 = 10 * 1024 * 1024;

/// A hub that has not written its heartbeat for this long counts as stopped.
pub const RELAY_STALE_MS: u64 = 30_000;

/// How often an unchanged relay heartbeat is rewritten: a third of `RELAY_STALE_MS`.
pub const RELAY_HEARTBEAT_MS: u64 = 10_000;

/// The last relay heartbeat this process wrote: (file, alias) and its `ts`.
pub static LAST_RELAY_WRITE: std::sync::Mutex<Option<((PathBuf, String), u64)>> =
    std::sync::Mutex::new(None);

/// The duplicate journal keeps this many entries; the oldest are dropped.
pub const JOURNAL_CAP: usize = 10_000;

/// Receipt updates kept per sending chat; the oldest are dropped.
pub const RECEIPT_CAP: usize = 500;

/// Receipt lists kept at most; past it the least recently written are removed.
pub const RECEIPT_FILES_CAP: usize = 500;

/// A receipt list not written for this long is removed.
pub const RECEIPT_FILE_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

/// The chats that have been handed a host app Chat message (a JSON set of chat ids).
pub const CHATS_MET_FILE: &str = "chats-met.json";

/// Refused held message ids kept per chat.
pub const REFUSED_CAP: usize = 1_000;

/// At most this many undelivered replies wait in the outbound queue.
pub const OUTBOUND_CAP: usize = 1_000;

/// Reply routes older than this are forgotten.
pub const ROUTE_TTL: Duration = Duration::from_secs(30 * 24 * 3600);

/// Reply route files kept at most, by count. Past it the least recently written go first. At the
/// Mac's rate (about 410 a day) the 30-day TTL binds at about 12,000 files, so this only caps a burst.
pub const ROUTE_MAX_FILES: usize = 10_000;

/// Reply route bytes kept at most (file lengths summed). A route is about 1 KB, so this binds
/// near the count cap and only bounds a burst of unusually large routes; the oldest go first.
pub const ROUTE_MAX_BYTES: u64 = 32 * 1024 * 1024;

/// The most of `policy.json` the offline-reply proof reads (`Store::claude_homes_bounded`).
pub const POLICY_HOMES_MAX_BYTES: u64 = 1024 * 1024;

/// The reply-routes folder is scanned for expired routes at most this often.
pub const ROUTE_PRUNE_EVERY: Duration = Duration::from_secs(10 * 60);

/// Messages remembered per receiving chat in its delivery record (`begin_delivery`); the
/// oldest go first.
pub const DELIVERED_CAP: usize = 2_000;

/// A delivery record entry older than this is forgotten.
pub const DELIVERED_MAX_AGE_MS: u64 = 7 * 24 * 3600 * 1000;

/// A delivery still marked in progress after this long is taken as abandoned even when a
/// process with its pid runs (the pid was reused).
pub const DELIVERY_IN_PROGRESS_MAX_MS: u64 = 5 * 60 * 1000;

/// When this computer last sent or received a chat message, and how many so far.
/// The hub publishes it; owner app pulses the Send ring for a few seconds after either.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    #[serde(default)]
    pub sent_ms: u64,
    #[serde(default)]
    pub received_ms: u64,
    #[serde(default)]
    pub sent: u64,
    #[serde(default)]
    pub received: u64,
    /// The receipt state word (`delivered`, `held`, ...) of the latest send or receive.
    #[serde(default)]
    pub last_outcome: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InboxEntry {
    /// Position in this inbox, growing by one for every message.
    pub seq: u64,
    /// When this computer received it (ms).
    pub received: u64,
    pub env: Envelope,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Cursor {
    /// Highest `seq` already read.
    #[serde(default)]
    pub read: u64,
    /// The `seq` the next message gets.
    #[serde(default)]
    pub next: u64,
}

/// A chat's receipt bookkeeping: what it has read, and what a hook notice already named.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReceiptCursor {
    /// Highest receipt `seq` the chat has read.
    #[serde(default)]
    pub read: u64,
    /// Highest receipt `seq` a hook notice has already named.
    #[serde(default)]
    pub announced: u64,
    /// When the last hook notice went out (ms); 0 when none has.
    #[serde(default)]
    pub notice_ms: u64,
}

/// Unread messages of a chat, and how many unread ones the size cap has dropped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UnreadDetail {
    pub unread: usize,
    /// Messages evicted by the inbox cap before they were read (all time).
    pub evicted: u64,
}

/// What the duplicate journal says about a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// Never seen from that origin.
    New,
    /// Seen with the same content.
    Duplicate,
    /// Seen with this id but different content.
    Conflict,
    /// The journal could not be read or written, so the message could not be recorded: the
    /// caller must not accept it (the sender retries the same id), or a retry could be delivered twice.
    Unavailable,
}

/// Where a reply to a delivered message goes: the sender's chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyRoute {
    /// The id of the message that was delivered here.
    pub msg_id: String,
    /// The sending computer's name.
    pub from_device: String,
    /// The sending chat.
    pub from_session: String,
    /// The chat here that received it (a reply must come from it).
    pub to_session: String,
    /// That chat's name when it was routed (empty for routes made before names were kept).
    #[serde(default)]
    pub to_name: String,
    pub created_ms: u64,
    /// The registry device id of the sender: the paired device the engine stamped
    /// (`Envelope::mesh`), or the device link that is an ssh sender's twin; `"local"` for a chat on
    /// this computer (`confirm::LOCAL_SENDER`); `None` when it cannot be resolved (an ssh link with
    /// no device-link twin, or a route saved before this field existed).
    /// `chat::confirm` reads the sender's role from the registry by this id.
    #[serde(default)]
    pub mesh_device_id: Option<String>,
    #[serde(default)]
    pub payload_hash: String,
    /// The process id of the Claude chat here that received it. On its own it proves
    /// nothing (pids are reused); it counts only together with `to_start`. `None` for a route
    /// saved before this field or for a chat that is not Claude.
    #[serde(default)]
    pub to_pid: Option<u32>,
    /// The receiving process's recorded start (`procStart` of its registry file) when the route
    /// was saved. A chat whose session id changed (compaction, resume) in that same live process
    /// is the same chat only when pid AND start both match the proven caller. `None` (no start
    /// recorded, or a route saved before this field) is never accepted as a successor.
    #[serde(default)]
    pub to_start: Option<String>,
    /// The receiving chat's working folder when the route was saved. With `to_name`, it is the
    /// chat identity a restarted session is matched by (`chat::route_restarted`, #793). `None`
    /// for a route saved before this field.
    #[serde(default)]
    pub to_cwd: Option<String>,
    /// The message was sent notify-only (`Envelope::notify`): it takes no reply.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub notify: bool,
}

/// The Claude process a local sender's chat ran in when it delivered a message: its pid and the
/// start its registry file recorded, checked against the live process when it was read. Kept with
/// the route of that message only (`Store::save_reply_route_from`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SenderProcess {
    pub pid: u32,
    pub start: String,
    #[serde(default)]
    pub domain: Option<String>,
}

/// A chat that is not discovered from disk (Codex, or Claude without a
/// session file) and registered here; also the chats of a hook harness (Muse) that
/// `<cli> chat hook` registers on every hook run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisteredSession {
    pub id: String,
    /// "claude", "codex" or a hook harness ("muse").
    pub kind: String,
    pub name: String,
    pub cwd: String,
    /// The registering process; the chat is gone when it is.
    pub pid: u32,
    pub updated: u64,
}

/// What the hub says about itself while its chat runs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayStatus {
    pub pid: u32,
    pub ts: u64,
    /// This computer's name, as chats are shown (`"<chat> on <alias>"`).
    pub alias: String,
}

/// What a receiving chat's delivery record says about a message (`Store::begin_delivery`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delivery {
    /// Not delivered to this chat before: it is now marked in progress, and the caller delivers
    /// it and then calls `finish_delivery` (or `forget_delivery` when nothing was kept).
    New,
    /// Delivered or kept before. `msg_id` is the message's id, `state` and `detail` the receipt
    /// it got then.
    Done {
        msg_id: String,
        state: String,
        detail: String,
    },
    /// Being delivered right now by a running process.
    InProgress { msg_id: String },
    /// This id was delivered to this chat with other content.
    Conflict,
}

/// One message in a receiving chat's delivery record.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeliveryRecord {
    pub id: String,
    /// `payload_hash` of the envelope.
    pub h: String,
    pub ts: u64,
    /// The receipt state word; empty while the delivery is in progress.
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub detail: String,
    /// The process delivering it, while in progress.
    #[serde(default)]
    pub pid: u32,
}

/// Length and modification time of the journal file, `None` when it cannot be read.
pub type JournalStat = Option<(u64, Option<std::time::SystemTime>)>;

/// The journal lines this process last read or wrote, with the file stat they match.
pub struct JournalCache {
    pub path: PathBuf,
    pub stat: JournalStat,
    pub lines: Vec<JournalLine>,
}

pub static JOURNAL_CACHE: std::sync::Mutex<Option<JournalCache>> = std::sync::Mutex::new(None);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalLine {
    pub o: String,
    pub id: String,
    pub h: String,
    pub ts: u64,
}

/// One on/off switch of Chat, by the name the CLI and a host set it with.
pub struct Switch {
    pub key: &'static str,
    /// The setter's name, for log lines.
    pub setter: &'static str,
    /// Its name in the host's status object, and its value there while the store does not open.
    pub status: Option<(&'static str, bool)>,
    pub read: fn(&Store) -> bool,
    pub write: fn(&Store, bool) -> io::Result<()>,
}

pub static SWITCHES: [Switch; 12] = [
    Switch {
        key: "enabled",
        setter: "set_chat_enabled",
        status: None,
        read: Store::chat_enabled,
        write: Store::set_chat_enabled,
    },
    Switch {
        key: "terminalChats",
        setter: "set_terminal_chats",
        status: Some(("terminalChats", true)),
        read: Store::terminal_chats,
        write: Store::set_terminal_chats,
    },
    Switch {
        key: "claudeProfiles",
        setter: "set_claude_profiles",
        status: Some(("chatClaudeProfiles", true)),
        read: Store::claude_profiles,
        write: Store::set_claude_profiles,
    },
    Switch {
        key: "museChats",
        setter: "set_muse_chats",
        status: Some(("chatMuse", true)),
        read: Store::muse_chats,
        write: Store::set_muse_chats,
    },
    Switch {
        key: "stampUserWords",
        setter: "set_stamp_user_words",
        status: Some(("stampUserWords", true)),
        read: Store::stamp_user_words,
        write: Store::set_stamp_user_words,
    },
    Switch {
        key: "codexWakeIdle",
        setter: "set_codex_wake_idle",
        status: Some(("codexWakeIdle", true)),
        read: Store::codex_wake_idle,
        write: Store::set_codex_wake_idle,
    },
    Switch {
        key: "claudeWakeIdle",
        setter: "set_claude_wake_idle",
        status: Some(("claudeWakeIdle", true)),
        read: Store::claude_wake_idle,
        write: Store::set_claude_wake_idle,
    },
    Switch {
        key: "museWakeIdle",
        setter: "set_muse_wake_idle",
        status: Some(("museWakeIdle", true)),
        read: Store::muse_wake_idle,
        write: Store::set_muse_wake_idle,
    },
    Switch {
        key: "codexAppDelivery",
        setter: "set_codex_app_delivery",
        status: None,
        read: Store::codex_app_delivery,
        write: Store::set_codex_app_delivery,
    },
    Switch {
        key: "codexHiddenDelivery",
        setter: "set_codex_hidden_delivery",
        status: Some(("codexHiddenDelivery", false)),
        read: Store::codex_hidden_delivery,
        write: Store::set_codex_hidden_delivery,
    },
    Switch {
        key: "chatReceiptNotices",
        setter: "set_receipt_notices",
        status: Some(("chatReceiptNotices", false)),
        read: Store::receipt_notices,
        write: Store::set_receipt_notices,
    },
    Switch {
        key: "chatSocketFallback",
        setter: "set_socket_fallback",
        status: Some(("chatSocketFallback", true)),
        read: Store::socket_fallback,
        write: Store::set_socket_fallback,
    },
];

impl Switch {
    pub fn of(key: &str) -> Option<&'static Switch> {
        SWITCHES.iter().find(|switch| switch.key == key)
    }
}

pub const POLICY_FLAGS: [&str; 11] = [
    "enabled",
    "claudeHookDelivery",
    "terminalChats",
    "claudeProfiles",
    "codexWakeIdle",
    "claudeWakeIdle",
    "museWakeIdle",
    "codexAppDelivery",
    "codexHiddenDelivery",
    "chatReceiptNotices",
    "chatSocketFallback",
];

/// The window in which a host app Claude plugin hook run counts as "hooks running" when
/// `claudeHookDelivery` is absent. Same as `deliver_codex`'s `HOOKS_RUNNING_WITHIN` (7 days).
pub const CLAUDE_HOOK_RUNNING_WITHIN_SECS: u64 = 7 * 24 * 3600;

/// What `policy.json` holds right now.
pub enum PolicyFile {
    /// No file: each switch has its documented default.
    Absent,
    /// A JSON object.
    Object(serde_json::Map<String, serde_json::Value>),
    /// Present but not an object, or not readable (a link, a permission error): every switch is off.
    Untrusted,
}

/// What identifies one state of `policy.json` on disk: length, modification time (ns) and, on unix,
/// device and inode (every publish is an atomic rename, so it changes the inode as well).
pub type PolicyStamp = (u64, u128, u64, u64);

/// A stamp younger than this is not trusted to tell two writes apart (a coarse file-system clock can
/// give two writes in one tick the same length and time): such a read is not kept.
pub const POLICY_STAMP_SETTLE: Duration = Duration::from_secs(2);

/// How many `policy.json` paths are kept (one entry each; the chat store has one root, tests a few).
pub const POLICY_CACHE_PATHS: usize = 8;

/// The parsed `policy.json` per path, reused while its stamp is unchanged. Every switch check read the
/// file again, and the chat hub checks several switches on every five-second scan (#444: repeated opens
/// in a 10 s sample of the installed Mac engine). Pattern of `muse.rs` `index_stamp` (82f3d649).
pub static POLICY_CACHE: std::sync::Mutex<Vec<(PathBuf, PolicyStamp, std::sync::Arc<PolicyFile>)>> =
    std::sync::Mutex::new(Vec::new());

/// `policy.json` storage for `rightkit_app_settings::Store::with_backend`. A plain `FileBackend` is not
/// equivalent: this keeps the chat store's own admission and publication.
/// - Admission: the file is read through `read_bytes` (a link is refused, `O_NOFOLLOW` on unix) and the folder
///   is made owner-only with `secure_chain` first; the lock file is refused when it is a link.
/// - Publication: `atomic_write_with_options` with `Privacy::OwnerOnlyUnixInheritWindows`, as `write_json`.
/// - Exclusion: the cross-process `policy.lock` (the file the setters locked before), held across read, edit and publish.
/// - A file that is missing loads as "nothing stored". One that is not JSON or not an object loads as every
///   switch OFF (`POLICY_FLAGS`), so a write keeps everything else off plus the one key it sets (fail closed).
///   A read failure other than not-found is an error, so the write is refused.
/// - Revision: a flat file keeps none. `load` reports 0 and `patch` returns `revision + 1`; nothing passes an
///   expected revision to this store, so no compare-and-set is relied on (a later `update_at` would never conflict).
pub struct PolicyBackend {
    pub path: PathBuf,
}

impl PolicyBackend {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn read(
        &self,
    ) -> Result<Option<rightkit_app_settings::Stored>, rightkit_app_settings::Error> {
        let bytes = match read_bytes(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let values = match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(serde_json::Value::Object(values)) => values,
            // Not JSON, or not an object: every switch off, nothing else kept.
            _ => POLICY_FLAGS
                .iter()
                .map(|key| ((*key).to_string(), serde_json::Value::Bool(false)))
                .collect(),
        };
        Ok(Some(rightkit_app_settings::Stored {
            version: None,
            namespace: None,
            values,
            revision: 0,
            needs_rewrite: false,
        }))
    }
}

impl rightkit_app_settings::SettingsBackend for PolicyBackend {
    fn load(&self) -> Result<Option<rightkit_app_settings::Stored>, rightkit_app_settings::Error> {
        self.read()
    }

    fn patch(
        &self,
        edit: &mut dyn FnMut(
            Option<&rightkit_app_settings::Stored>,
        )
            -> Result<rightkit_app_settings::Edit, rightkit_app_settings::Error>,
    ) -> Result<Option<u64>, rightkit_app_settings::Error> {
        if let Some(parent) = self.path.parent() {
            secure_chain(parent)?;
        }
        let _guard = lock_target(&self.path)?;
        let current = self.read()?;
        match edit(current.as_ref())? {
            rightkit_app_settings::Edit::Keep => Ok(None),
            rightkit_app_settings::Edit::Commit(doc) => {
                let bytes = serde_json::to_vec(&doc.values)?;
                rightkit_fs::atomic_write_with_options(
                    &self.path,
                    rightkit_fs::AtomicWriteOptions {
                        privacy: rightkit_fs::Privacy::OwnerOnlyUnixInheritWindows,
                        ..Default::default()
                    },
                    |file| io::Write::write_all(file, &bytes),
                )
                .map_err(io::Error::from)?;
                Ok(Some(doc.revision + 1))
            }
        }
    }
}

// ---- locks -------------------------------------------------------------------

/// Held until dropped; RightKit releases the lock when the guard drops or the process dies.
pub struct LockFile {
    pub _guard: FileLock,
}

#[derive(Debug, Clone)]
pub struct Store {
    pub root: PathBuf,
    pub inbox_cap: u64,
}

mod files;

pub use files::*;

mod store_impl;
