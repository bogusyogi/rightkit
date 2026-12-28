//! What a paired phone may do over the device link, and the phone-to-computer upload state.
//!
//! The host decides WHICH method names exist and what they say; this module holds the policy and
//! the bookkeeping that do not depend on any one app:
//!
//! * [`PhoneError`], the refusal with a stable code;
//! * [`Mode`], [`Settings`], [`Access`], [`Change`] and the per-device [`PolicyStore`] (`read`
//!   allow or deny, `send` allow, ask or deny, and the separate `admin` switch), kept in one JSON
//!   file bound per device to the pairing it was written for;
//! * [`Asks`]: sends held for the owner, answered by an owner-gated call or timed out;
//! * [`Inbox`], [`Sink`] and [`UploadTable`]: multi-file uploads from a phone, one file at a time,
//!   in order, with retry-safe chunks, idle clean-up and slot limits;
//! * [`SendDedup`]: the same client message id from the same device returns the first answer.
//!
//! No chat text, name or message id is logged here.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Longest message text a phone may send, in bytes.
pub const SEND_TEXT_MAX: usize = 16 * 1024;
/// How long a held send waits for the owner.
pub const ASK_WAIT: Duration = Duration::from_secs(60);
const ASKS_MAX: usize = 8;
const SENT_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const SENT_CAP: usize = 500;

/// Longest `send.text` text, in bytes (the Send small path is 64 KB with its envelope).
pub const SEND_ITEM_TEXT_MAX: usize = 48 * 1024;
/// Raw bytes in one `send.files.chunk` (base64 makes it 4/3 larger, under the 256 KB line).
/// 160 KiB raw is 218,456 base64 characters, so a chunk request stays under MeshLink's 256 KiB request cap with room for the
/// JSON envelope (the phone sends slashes unescaped).
pub const FILES_CHUNK_BYTES: usize = 160 * 1024;
/// Saved paths returned by `send.files.end`; the rest are counted, not listed.
const SAVED_SAMPLE: usize = 20;
/// Most bytes one `send.files.begin` may announce. The computer cannot tell a relayed path from
/// a direct one on this service, so the 25 MB relay cap is the phone's to keep (it sees the path
/// state); this is the absolute ceiling for any path.
pub const FILES_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Most files in one `send.files.begin`.
pub const FILES_MAX_COUNT: u64 = 20_000;
/// The relayed per-transfer cap (`rightkit-mesh` caps.rs, D7), advertised to the phone.
pub const FILES_RELAY_MAX_BYTES: u64 = 25 * 1024 * 1024;
/// Open uploads per phone, and across all phones.
const UPLOADS_PER_DEVICE: usize = 2;
const UPLOADS_MAX: usize = 8;
/// An upload with no request for this long is abandoned: its partial file is deleted.
const UPLOAD_IDLE: Duration = Duration::from_secs(5 * 60);
const REL_PATH_MAX: usize = 1024;
const REL_COMPONENTS_MAX: usize = 8;
const REL_COMPONENT_MAX: usize = 255;
const PREVIEW_NAMES_MAX: usize = 8;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

// ---- errors ------------------------------------------------------------------------------

/// A refusal with a stable code; one type shared with rightkit-owner-approvals.
pub use rightkit_owner_approvals::PhoneError;

/// A required string parameter: trimmed, non-empty and at most 256 bytes.
pub fn str_param<'a>(params: &'a Value, key: &str) -> Result<&'a str, PhoneError> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or_else(|| PhoneError::invalid(format!("missing param `{key}`")))
}

/// `clientMsgId`: 8 to 64 of `A-Za-z0-9_-`.
pub fn client_id(params: &Value) -> Result<&str, PhoneError> {
    let client = str_param(params, "clientMsgId")?;
    if !(8..=64).contains(&client.len())
        || !client
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(PhoneError::invalid(
            "`clientMsgId` is 8 to 64 letters, digits, - or _",
        ));
    }
    Ok(client)
}

// ---- policy ------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Allow,
    Ask,
    Deny,
}

impl Mode {
    pub fn parse(word: &str) -> Option<Mode> {
        match word {
            "allow" => Some(Mode::Allow),
            "ask" => Some(Mode::Ask),
            "deny" => Some(Mode::Deny),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Allow => "allow",
            Mode::Ask => "ask",
            Mode::Deny => "deny",
        }
    }
}

/// The settings the host reads for each request.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// The master switch. Default on (inert until a phone is paired).
    pub enabled: bool,
    /// The default read mode for a new phone. Allow or Deny; anything else is Deny.
    pub read: Mode,
    /// The default send mode for a new phone. Default Ask.
    pub send: Mode,
}

impl Settings {
    /// From the published setting values; a missing or unknown word is the documented default.
    pub fn from_words(enabled: Option<bool>, read: Option<&str>, send: Option<&str>) -> Self {
        let read = match read.and_then(Mode::parse) {
            None => Mode::Allow,
            Some(Mode::Allow) => Mode::Allow,
            // "ask" is not a reading mode; fail closed.
            Some(_) => Mode::Deny,
        };
        Self {
            enabled: enabled.unwrap_or(true),
            read,
            send: send.and_then(Mode::parse).unwrap_or(Mode::Ask),
        }
    }
}

/// What one phone may do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    pub read: Mode,
    pub send: Mode,
}

/// A change to one of a device's two modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Keep,
    /// Remove the override: the settings' default applies.
    Default,
    Set(Mode),
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Override {
    /// The pairing the entry was written for; a different pairing ignores it.
    pairing_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    read: Option<Mode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    send: Option<Mode>,
    /// `admin.*`: only `allow` lets this phone approve privileged commands. No entry, no field, or
    /// an unreadable file is deny; there is no settings default for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    admin: Option<Mode>,
    /// The phone's terminal: only `allow` lets this phone open an SSH tunnel to this computer.
    /// Same rule as `admin`: never a default, never implied by pairing or chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    terminal: Option<Mode>,
    /// Remote desktop: only `allow` lets this phone see and ask to control this computer's screen.
    /// Same rule as `admin`: never a default, never implied by pairing or chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    desktop: Option<Mode>,
    /// Remote desktop through the owner's relay: only `allow`; never a default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    desktop_relay: Option<Mode>,
}

impl Override {
    fn says_something(&self) -> bool {
        self.read.is_some()
            || self.send.is_some()
            || self.admin.is_some()
            || self.terminal.is_some()
            || self.desktop.is_some()
            || self.desktop_relay.is_some()
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PolicyFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    devices: BTreeMap<String, Override>,
    /// The owner's signaling Worker (`host` or `host:port`); no default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    relay_worker: Option<String>,
}

/// The per-device policy file (`phone-access.json` beside the registry in the Pulse host).
pub struct PolicyStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl PolicyStore {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    fn load(&self) -> Result<PolicyFile, PhoneError> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
                PhoneError::retry(
                    "policy_unreadable",
                    "the phone access file could not be read",
                )
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PolicyFile::default()),
            Err(_) => Err(PhoneError::retry(
                "policy_unreadable",
                "the phone access file could not be read",
            )),
        }
    }

    /// What this pairing may do: its entry when the entry belongs to this pairing, else the
    /// settings' defaults. An unreadable policy file is an error, never "allow".
    pub fn access_for(
        &self,
        device_id: &str,
        pairing_id: &str,
        settings: &Settings,
    ) -> Result<Access, PhoneError> {
        let file = self.load()?;
        let entry = file
            .devices
            .get(device_id)
            .filter(|o| o.pairing_id == pairing_id);
        Ok(Access {
            read: entry.and_then(|o| o.read).unwrap_or(settings.read),
            send: entry.and_then(|o| o.send).unwrap_or(settings.send),
        })
    }

    /// Owner call: change a paired phone's modes. Reading takes allow or deny only.
    pub fn set_access(
        &self,
        device_id: &str,
        pairing_id: &str,
        read: Change,
        send: Change,
    ) -> Result<(), PhoneError> {
        if read == Change::Set(Mode::Ask) {
            return Err(PhoneError::invalid("reading is allow or deny"));
        }
        let _guard = lock(&self.lock);
        let mut file = self.load()?;
        file.version = 1;
        let mut entry = match file.devices.remove(device_id) {
            Some(o) if o.pairing_id == pairing_id => o,
            _ => Override {
                pairing_id: pairing_id.to_string(),
                ..Override::default()
            },
        };
        let apply = |slot: &mut Option<Mode>, change: Change| match change {
            Change::Keep => {}
            Change::Default => *slot = None,
            Change::Set(mode) => *slot = Some(mode),
        };
        apply(&mut entry.read, read);
        apply(&mut entry.send, send);
        if entry.says_something() {
            file.devices.insert(device_id.to_string(), entry);
        }
        self.write(&file)
    }

    /// Owner call: let one paired phone approve privileged commands (`allow`) or stop it
    /// (`false`). Never a default and never inherited: each phone is switched on by itself.
    /// Writes the policy only; the host does what else a switch-off means (revoking the phone's
    /// approval key, cancelling its approved commands).
    pub fn set_admin(
        &self,
        device_id: &str,
        pairing_id: &str,
        allow: bool,
    ) -> Result<(), PhoneError> {
        let _guard = lock(&self.lock);
        let mut file = self.load()?;
        file.version = 1;
        let mut entry = match file.devices.remove(device_id) {
            Some(o) if o.pairing_id == pairing_id => o,
            _ => Override {
                pairing_id: pairing_id.to_string(),
                ..Override::default()
            },
        };
        entry.admin = allow.then_some(Mode::Allow);
        if entry.says_something() {
            file.devices.insert(device_id.to_string(), entry);
        }
        self.write(&file)
    }

    /// True only when the owner switched `admin` on for this pairing. A policy file that cannot
    /// be read is false.
    pub fn admin_allowed(&self, device_id: &str, pairing_id: &str) -> bool {
        self.load().is_ok_and(|file| {
            file.devices
                .get(device_id)
                .filter(|o| o.pairing_id == pairing_id)
                .is_some_and(|o| o.admin == Some(Mode::Allow))
        })
    }

    /// Owner call: let one paired phone open this computer's remote desktop, or stop it.
    pub fn set_desktop(
        &self,
        device_id: &str,
        pairing_id: &str,
        allow: bool,
    ) -> Result<(), PhoneError> {
        let _guard = lock(&self.lock);
        let mut file = self.load()?;
        file.version = 1;
        let mut entry = match file.devices.remove(device_id) {
            Some(o) if o.pairing_id == pairing_id => o,
            _ => Override {
                pairing_id: pairing_id.to_string(),
                ..Override::default()
            },
        };
        entry.desktop = allow.then_some(Mode::Allow);
        if entry.says_something() {
            file.devices.insert(device_id.to_string(), entry);
        }
        self.write(&file)
    }

    /// True only when the owner switched `desktop` on for this pairing. A policy file that cannot
    /// be read is false.
    pub fn desktop_allowed(&self, device_id: &str, pairing_id: &str) -> bool {
        self.load().is_ok_and(|file| {
            file.devices
                .get(device_id)
                .filter(|o| o.pairing_id == pairing_id)
                .is_some_and(|o| o.desktop == Some(Mode::Allow))
        })
    }

    /// Owner call: let one paired phone's remote desktop use the owner's relay, or stop it.
    pub fn set_desktop_relay(
        &self,
        device_id: &str,
        pairing_id: &str,
        allow: bool,
    ) -> Result<(), PhoneError> {
        let _guard = lock(&self.lock);
        let mut file = self.load()?;
        file.version = 1;
        let mut entry = match file.devices.remove(device_id) {
            Some(o) if o.pairing_id == pairing_id => o,
            _ => Override {
                pairing_id: pairing_id.to_string(),
                ..Override::default()
            },
        };
        entry.desktop_relay = allow.then_some(Mode::Allow);
        if entry.says_something() {
            file.devices.insert(device_id.to_string(), entry);
        }
        self.write(&file)
    }

    /// True only when the owner switched the relay on for this pairing.
    pub fn desktop_relay_allowed(&self, device_id: &str, pairing_id: &str) -> bool {
        self.load().is_ok_and(|file| {
            file.devices
                .get(device_id)
                .filter(|o| o.pairing_id == pairing_id)
                .is_some_and(|o| o.desktop_relay == Some(Mode::Allow))
        })
    }

    /// Owner call: the signaling Worker's address, or `None` to remove it. `https://` and a
    /// trailing slash are dropped; anything else that is not `host` or `host:port` is refused.
    pub fn set_relay_worker(&self, address: Option<&str>) -> Result<(), PhoneError> {
        let address = address
            .map(|a| {
                a.trim()
                    .trim_start_matches("https://")
                    .trim_end_matches('/')
            })
            .filter(|a| !a.is_empty());
        if address.is_some_and(|a| {
            !a.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
        }) {
            return Err(PhoneError::invalid("the address is a host name"));
        }
        let _guard = lock(&self.lock);
        let mut file = self.load()?;
        file.version = 1;
        file.relay_worker = address.map(str::to_ascii_lowercase);
        self.write(&file)
    }

    /// The Worker's address, or none.
    pub fn relay_worker(&self) -> Option<String> {
        self.load().ok().and_then(|file| file.relay_worker)
    }

    /// Owner call: let one paired phone open a terminal on this computer, or stop it.
    pub fn set_terminal(
        &self,
        device_id: &str,
        pairing_id: &str,
        allow: bool,
    ) -> Result<(), PhoneError> {
        let _guard = lock(&self.lock);
        let mut file = self.load()?;
        file.version = 1;
        let mut entry = match file.devices.remove(device_id) {
            Some(o) if o.pairing_id == pairing_id => o,
            _ => Override {
                pairing_id: pairing_id.to_string(),
                ..Override::default()
            },
        };
        entry.terminal = allow.then_some(Mode::Allow);
        if entry.says_something() {
            file.devices.insert(device_id.to_string(), entry);
        }
        self.write(&file)
    }

    /// True only when the owner switched `terminal` on for this pairing. A policy file that cannot
    /// be read is false.
    pub fn terminal_allowed(&self, device_id: &str, pairing_id: &str) -> bool {
        self.load().is_ok_and(|file| {
            file.devices
                .get(device_id)
                .filter(|o| o.pairing_id == pairing_id)
                .is_some_and(|o| o.terminal == Some(Mode::Allow))
        })
    }

    fn write(&self, file: &PolicyFile) -> Result<(), PhoneError> {
        let bytes = serde_json::to_vec_pretty(file)
            .map_err(|e| PhoneError::new("policy_unwritable", e.to_string()))?;
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        rightkit_fs::atomic_write_with_options(
            &self.path,
            rightkit_fs::AtomicWriteOptions {
                privacy: rightkit_fs::Privacy::OwnerOnlyUnixInheritWindows,
                ..Default::default()
            },
            |file| std::io::Write::write_all(file, &bytes),
        )
        .map_err(|e| PhoneError::retry("policy_unwritable", e.to_string()))
    }
}

// ---- asks (held sends) -------------------------------------------------------------------

/// A send held for the owner, as the host describes it. The preview is already redacted.
#[derive(Clone, Debug)]
pub struct AskCard {
    pub device_id: String,
    pub device_name: String,
    pub chat: String,
    pub chat_name: String,
    pub preview: String,
    pub created_ms: u64,
}

struct Card {
    id: String,
    card: AskCard,
    decision: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Allowed,
    Declined,
    TimedOut,
    /// Too many sends are already waiting for the owner.
    Busy,
}

/// Sends held for the owner. The owner UI reads [`Asks::pending`] and answers with
/// [`Asks::answer`] (owner-gated calls).
#[derive(Default)]
pub struct Asks {
    cards: Mutex<Vec<Card>>,
    wake: Condvar,
    counter: AtomicU64,
}

impl Asks {
    /// Hold `card` until the owner answers or `wait` runs out.
    pub fn ask(&self, card: AskCard, wait: Duration) -> Answer {
        let id = format!(
            "ask-{}-{}",
            now_ms(),
            self.counter.fetch_add(1, Ordering::Relaxed)
        );
        {
            let mut cards = lock(&self.cards);
            if cards.len() >= ASKS_MAX {
                return Answer::Busy;
            }
            cards.push(Card {
                id: id.clone(),
                card,
                decision: None,
            });
        }
        let deadline = Instant::now() + wait;
        let mut cards = lock(&self.cards);
        let outcome = loop {
            match cards.iter().find(|c| c.id == id) {
                Some(card) => {
                    if let Some(allow) = card.decision {
                        break if allow {
                            Answer::Allowed
                        } else {
                            Answer::Declined
                        };
                    }
                }
                None => break Answer::Declined,
            }
            let now = Instant::now();
            if now >= deadline {
                break Answer::TimedOut;
            }
            cards = self
                .wake
                .wait_timeout(cards, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        };
        cards.retain(|c| c.id != id);
        outcome
    }

    /// The sends waiting for the owner. Carries a text preview: serve it to the owner UI only.
    pub fn pending(&self) -> Vec<Value> {
        lock(&self.cards)
            .iter()
            .filter(|c| c.decision.is_none())
            .map(|c| {
                json!({
                    "askId": c.id,
                    "deviceId": c.card.device_id,
                    "deviceName": c.card.device_name,
                    "chat": c.card.chat,
                    "chatName": c.card.chat_name,
                    "preview": c.card.preview,
                    "createdAtMs": c.card.created_ms,
                })
            })
            .collect()
    }

    /// The owner's answer. False when no undecided ask has that id (answered, or timed out).
    pub fn answer(&self, ask_id: &str, allow: bool) -> bool {
        let found = {
            let mut cards = lock(&self.cards);
            match cards
                .iter_mut()
                .find(|c| c.id == ask_id && c.decision.is_none())
            {
                Some(card) => {
                    card.decision = Some(allow);
                    true
                }
                None => false,
            }
        };
        if found {
            self.wake.notify_all();
        }
        found
    }
}

// ---- the caller --------------------------------------------------------------------------

/// The paired device that sent a request, as the registry knows it.
#[derive(Clone, Debug)]
pub struct Caller {
    pub device_id: String,
    pub pairing_id: String,
    /// The label the phone chose for itself (display only; the host passes it through).
    pub name: String,
    /// The registry's platform word (`ios`).
    pub platform: String,
}

// ---- send de-duplication -----------------------------------------------------------------

enum SentState {
    Pending,
    Done(Value),
}

struct Sent {
    at: Instant,
    state: SentState,
}

/// Remembers sends by (device id, client id) for 24 hours, in memory (a restart forgets them): a
/// repeat returns the first answer instead of sending again.
#[derive(Default)]
pub struct SendDedup {
    sent: Mutex<HashMap<(String, String), Sent>>,
}

impl SendDedup {
    /// `Some(answer)` for an id already sent (returned again, not sent again); `None` after
    /// marking a new one in flight.
    pub fn begin(&self, key: &(String, String)) -> Result<Option<Value>, PhoneError> {
        let mut sent = lock(&self.sent);
        sent.retain(|_, entry| entry.at.elapsed() < SENT_TTL);
        if let Some(entry) = sent.get(key) {
            return match &entry.state {
                SentState::Done(value) => {
                    let mut again = value.clone();
                    if let Some(object) = again.as_object_mut() {
                        object.insert("deduplicated".to_string(), json!(true));
                    }
                    Ok(Some(again))
                }
                SentState::Pending => Err(PhoneError::retry(
                    "in_progress",
                    "this message is still being sent",
                )),
            };
        }
        if sent.len() >= SENT_CAP {
            let oldest = sent
                .iter()
                .min_by_key(|(_, entry)| entry.at)
                .map(|(k, _)| k.clone());
            if let Some(oldest) = oldest {
                sent.remove(&oldest);
            }
        }
        sent.insert(
            key.clone(),
            Sent {
                at: Instant::now(),
                state: SentState::Pending,
            },
        );
        Ok(None)
    }

    /// Record the answer of a send that finished.
    pub fn finish(&self, key: &(String, String), value: Value) {
        lock(&self.sent).insert(
            key.clone(),
            Sent {
                at: Instant::now(),
                state: SentState::Done(value),
            },
        );
    }

    /// Forget a send that failed, so a retry sends again.
    pub fn forget(&self, key: &(String, String)) {
        lock(&self.sent).remove(key);
    }
}

// ---- skill installs ----------------------------------------------------------------------

/// The method a paired phone calls to install a skill on this computer.
pub const SKILL_INSTALL_METHOD: &str = "skills.install";
/// Longest skill text a phone may offer, in bytes.
pub const SKILL_CONTENT_MAX: usize = 128 * 1024;
/// How long a skill install waits for the owner at the computer.
pub const SKILL_APPROVAL_WAIT: Duration = Duration::from_secs(60);
const SKILL_SLUG_MAX: usize = 128;
const SKILL_DESCRIPTION_MAX: usize = 1024;
const SKILL_TAGS_MAX: usize = 16;

/// A skill a phone asks this computer to install, checked for shape and size only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillOffer {
    pub slug: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub content: String,
}

impl SkillOffer {
    /// `{slug, content, name?, description?, tags?}`.
    pub fn parse(params: &Value) -> Result<Self, PhoneError> {
        let slug = str_param(params, "slug")?;
        if slug.len() > SKILL_SLUG_MAX
            || slug.starts_with('.')
            || !slug
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err(PhoneError::invalid("`slug` is letters, digits, -, _ or ."));
        }
        let content = params
            .get("content")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| PhoneError::invalid("missing param `content`"))?;
        if content.len() > SKILL_CONTENT_MAX {
            return Err(PhoneError::new("too_large", "the skill is too large"));
        }
        let optional = |key: &str, max: usize| match params.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) if text.len() <= max => Ok(Some(text.clone())),
            Some(_) => Err(PhoneError::invalid(format!(
                "`{key}` is at most {max} bytes of text"
            ))),
        };
        let tags: Vec<String> = match params.get("tags") {
            None | Some(Value::Null) => Vec::new(),
            Some(tags) => serde_json::from_value(tags.clone())
                .map_err(|_| PhoneError::invalid("`tags` is a list of text"))?,
        };
        if tags.len() > SKILL_TAGS_MAX || tags.iter().any(|tag| tag.len() > SKILL_SLUG_MAX) {
            return Err(PhoneError::invalid("`tags` is too long"));
        }
        Ok(Self {
            slug: slug.to_string(),
            name: optional("name", SKILL_SLUG_MAX)?,
            description: optional("description", SKILL_DESCRIPTION_MAX)?,
            tags,
            content: content.to_string(),
        })
    }

    /// Everything the owner allows: the name, description and tags reach the model too, so they
    /// are shown above the text when the phone sent any.
    fn preview(&self) -> String {
        let mut head = String::new();
        if let Some(name) = &self.name {
            head.push_str(&format!("name: {name}\n"));
        }
        if let Some(description) = &self.description {
            head.push_str(&format!("description: {description}\n"));
        }
        if !self.tags.is_empty() {
            head.push_str(&format!("tags: {}\n", self.tags.join(", ")));
        }
        if head.is_empty() {
            return self.content.clone();
        }
        format!("{head}\n{}", self.content)
    }
}

/// The host's own install pipeline. It runs only after the owner allowed the offer, and applies
/// the same validation as an install made at the computer.
pub trait SkillInstaller: Send + Sync {
    fn install(&self, from: &Caller, offer: &SkillOffer) -> Result<Value, PhoneError>;
}

/// [`SKILL_INSTALL_METHOD`]: every install is held for the owner at the computer. No policy mode
/// or setting skips the question.
#[derive(Default)]
pub struct SkillInstalls {
    dedup: SendDedup,
}

impl SkillInstalls {
    /// Hold the offer on `asks` (the owner UI shows the whole skill text as the preview) for up
    /// to `wait`, then install it. `params` carries `clientMsgId`, so a retry asks once.
    pub fn install(
        &self,
        asks: &Asks,
        installer: &dyn SkillInstaller,
        caller: &Caller,
        params: &Value,
        wait: Duration,
    ) -> Result<Value, PhoneError> {
        let client = client_id(params)?;
        let offer = SkillOffer::parse(params)?;
        let key = (caller.device_id.clone(), client.to_string());
        if let Some(answer) = self.dedup.begin(&key)? {
            return Ok(answer);
        }
        let card = AskCard {
            device_id: caller.device_id.clone(),
            device_name: caller.name.clone(),
            chat: SKILL_INSTALL_METHOD.to_string(),
            chat_name: offer.slug.clone(),
            preview: offer.preview(),
            created_ms: now_ms(),
        };
        let done = match asks.ask(card, wait) {
            Answer::Allowed => installer.install(caller, &offer),
            Answer::Declined => Err(PhoneError::new(
                "declined",
                "the install was declined on the computer",
            )),
            Answer::TimedOut => Err(PhoneError::retry(
                "approval_timeout",
                "nobody answered on the computer",
            )),
            Answer::Busy => Err(PhoneError::retry(
                "busy",
                "too many requests are waiting on the computer",
            )),
        };
        match &done {
            Ok(value) => self.dedup.finish(&key, value.clone()),
            Err(_) => self.dedup.forget(&key),
        }
        done
    }
}

// ---- phone to computer: uploads ----------------------------------------------------------

/// Where a phone's items land. Implemented by the host over its own receive handling; this module
/// owns the upload bookkeeping.
pub trait Inbox: Send + Sync + 'static {
    /// Deliver one text. `id` is stable for a retry. May wait for the owner (an accept card).
    fn text(&self, from: &Caller, id: &str, text: &str) -> Result<(), PhoneError>;
    /// Announce a batch (may wait for the owner). Returns the batch id, which names the upload.
    fn begin(
        &self,
        from: &Caller,
        count: usize,
        total: u64,
        preview: &[String],
    ) -> Result<String, PhoneError>;
    /// Start one file of an accepted batch. `rel` is already validated; the inbox still
    /// sanitizes it, saves below its own folder and never overwrites.
    fn open(
        &self,
        from: &Caller,
        batch: &str,
        rel: &str,
        size: u64,
    ) -> Result<Box<dyn Sink>, PhoneError>;
    /// The phone stopped (cancel, error or idle) before the batch finished: close its transfer.
    fn abandon(&self, device_id: &str, batch: &str);
}

/// One incoming file. `finish` publishes it and returns where it was saved; `abort` deletes the
/// partial file.
pub trait Sink: Send {
    fn write(&mut self, chunk: &[u8]) -> Result<(), PhoneError>;
    fn finish(self: Box<Self>) -> Result<String, PhoneError>;
    fn abort(self: Box<Self>);
}

struct Current {
    index: u64,
    size: u64,
    written: u64,
    sink: Box<dyn Sink>,
}

struct Upload {
    device_id: String,
    batch: String,
    count: u64,
    total: u64,
    /// The sizes of the files opened so far, added up; never above `total`.
    announced: u64,
    next_index: u64,
    current: Option<Current>,
    saved: Vec<String>,
    ended: bool,
    touched: Instant,
    timing: ChunkTiming,
}

/// Where the time of one transfer's serial chunk calls went: in this computer's handler, or
/// between an answer and the next call (the round trip and the phone's own work).
#[derive(Default)]
struct ChunkTiming {
    calls: u64,
    bytes: u64,
    host: Duration,
    between: Duration,
    first: Option<Instant>,
    last: Option<Instant>,
}

impl ChunkTiming {
    fn note(&mut self, arrived: Instant, answered: Instant, bytes: u64) {
        self.calls += 1;
        self.bytes += bytes;
        self.host += answered.saturating_duration_since(arrived);
        if let Some(last) = self.last {
            self.between += arrived.saturating_duration_since(last);
        }
        self.first.get_or_insert(arrived);
        self.last = Some(answered);
    }

    fn summary(&self) -> Value {
        let ms = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        let wall = match (self.first, self.last) {
            (Some(first), Some(last)) => last.saturating_duration_since(first),
            _ => Duration::ZERO,
        };
        json!({
            "chunkCalls": self.calls,
            "chunkBytes": self.bytes,
            "wallMs": ms(wall),
            "hostMs": ms(self.host),
            "betweenMs": ms(self.between),
        })
    }
}

impl Upload {
    /// Delete the partial file and close the computer's transfer card.
    fn abort(&mut self, inbox: Option<&Arc<dyn Inbox>>) {
        if let Some(current) = self.current.take() {
            current.sink.abort();
        }
        if !self.ended
            && let Some(inbox) = inbox
        {
            inbox.abandon(&self.device_id, &self.batch);
        }
    }
}

/// Open `send.files` uploads, keyed by (device id, batch id).
type Uploads = HashMap<(String, String), Arc<Mutex<Upload>>>;

/// The upload state of every phone: the [`Inbox`], the open uploads and the begin slots.
#[derive(Default)]
pub struct UploadTable {
    inbox: Mutex<Option<Arc<dyn Inbox>>>,
    uploads: Mutex<Uploads>,
    /// Devices whose `begin` is waiting on the owner (an accept card). Each one holds an upload
    /// slot from the busy check until its batch is in `uploads` or the begin failed.
    opening: Mutex<Vec<String>>,
}

impl UploadTable {
    /// Where uploads deliver.
    pub fn set_inbox(&self, inbox: Arc<dyn Inbox>) {
        *lock(&self.inbox) = Some(inbox);
    }

    /// The inbox, when one was set.
    pub fn inbox(&self) -> Option<Arc<dyn Inbox>> {
        lock(&self.inbox).clone()
    }

    fn require_inbox(&self) -> Result<Arc<dyn Inbox>, PhoneError> {
        self.inbox()
            .ok_or_else(|| PhoneError::new("not_built", "this build cannot receive from phones"))
    }

    /// `send.files.begin`.
    pub fn begin(&self, caller: &Caller, params: &Value) -> Result<Value, PhoneError> {
        let inbox = self.require_inbox()?;
        let count = params
            .get("count")
            .and_then(Value::as_u64)
            .filter(|n| (1..=FILES_MAX_COUNT).contains(n))
            .ok_or_else(|| {
                PhoneError::invalid(format!("`count` is 1 to {FILES_MAX_COUNT} files"))
            })?;
        let total = params
            .get("totalBytes")
            .and_then(Value::as_u64)
            .ok_or_else(|| PhoneError::invalid("missing param `totalBytes`"))?;
        if total > FILES_MAX_BYTES {
            return Err(PhoneError::new(
                "too_large",
                format!("a transfer is at most {FILES_MAX_BYTES} bytes"),
            ));
        }
        let mut preview = Vec::new();
        if let Some(names) = params.get("names") {
            let names = names
                .as_array()
                .ok_or_else(|| PhoneError::invalid("`names` is a list"))?;
            for name in names.iter().take(PREVIEW_NAMES_MAX) {
                let name = name
                    .as_str()
                    .ok_or_else(|| PhoneError::invalid("`names` holds strings"))?;
                preview.push(valid_rel_path(name)?);
            }
        }
        // The busy check and the slot are one step: `inbox.begin` may wait for the owner (an Ask
        // card), so a second begin meanwhile must count this one, or each would open its own card.
        {
            let uploads = lock(&self.uploads);
            let mut opening = lock(&self.opening);
            let mine = uploads
                .keys()
                .filter(|(d, _)| *d == caller.device_id)
                .count()
                + opening.iter().filter(|d| **d == caller.device_id).count();
            if mine >= UPLOADS_PER_DEVICE || uploads.len() + opening.len() >= UPLOADS_MAX {
                return Err(PhoneError::retry(
                    "busy",
                    "this computer is already receiving from this phone",
                ));
            }
            opening.push(caller.device_id.clone());
        }
        // The slot is released on every way out of `inbox.begin`, a panic included, and only once
        // the uploads lock is held, so the upload (if any) replaces it in one step.
        struct Reserved<'a> {
            opening: &'a Mutex<Vec<String>>,
            device: &'a str,
        }
        impl Drop for Reserved<'_> {
            fn drop(&mut self) {
                let mut opening = lock(self.opening);
                if let Some(at) = opening.iter().position(|d| d == self.device) {
                    opening.remove(at);
                }
            }
        }
        let (begun, mut uploads) = {
            let _reserved = Reserved {
                opening: &self.opening,
                device: &caller.device_id,
            };
            let begun = inbox.begin(caller, count as usize, total, &preview);
            (begun, lock(&self.uploads))
        };
        let batch = begun?;
        let upload = Upload {
            device_id: caller.device_id.clone(),
            batch: batch.clone(),
            count,
            total,
            announced: 0,
            next_index: 0,
            current: None,
            saved: Vec::new(),
            ended: false,
            touched: Instant::now(),
            timing: ChunkTiming::default(),
        };
        uploads.insert(
            (caller.device_id.clone(), batch.clone()),
            Arc::new(Mutex::new(upload)),
        );
        drop(uploads);
        Ok(json!({
            "transferId": batch,
            "chunkBytes": FILES_CHUNK_BYTES,
            "maxBytes": FILES_MAX_BYTES,
        }))
    }

    fn find(
        &self,
        caller: &Caller,
        params: &Value,
    ) -> Result<(String, Arc<Mutex<Upload>>), PhoneError> {
        let id = str_param(params, "transferId")?.to_string();
        let found = lock(&self.uploads)
            .get(&(caller.device_id.clone(), id.clone()))
            .cloned()
            .ok_or_else(|| PhoneError::new("not_found", "no such transfer, or it expired"))?;
        Ok((id, found))
    }

    /// Drop an upload and delete its partial file.
    fn drop_upload(&self, caller: &Caller, id: &str, upload: &Arc<Mutex<Upload>>) {
        lock(upload).abort(lock(&self.inbox).as_ref());
        lock(&self.uploads).remove(&(caller.device_id.clone(), id.to_string()));
    }

    /// `send.files.chunk`.
    pub fn chunk(&self, caller: &Caller, params: &Value) -> Result<Value, PhoneError> {
        let arrived = Instant::now();
        let (id, upload) = self.find(caller, params)?;
        let (bytes, answer) = self.store_chunk(caller, params, &id, &upload)?;
        lock(&upload).timing.note(arrived, Instant::now(), bytes);
        Ok(answer)
    }

    /// The bytes a chunk call carried and its answer.
    fn store_chunk(
        &self,
        caller: &Caller,
        params: &Value,
        id: &str,
        upload: &Arc<Mutex<Upload>>,
    ) -> Result<(u64, Value), PhoneError> {
        let inbox = self.require_inbox()?;
        let index = params
            .get("index")
            .and_then(Value::as_u64)
            .ok_or_else(|| PhoneError::invalid("missing param `index`"))?;
        let offset = params
            .get("offset")
            .and_then(Value::as_u64)
            .ok_or_else(|| PhoneError::invalid("missing param `offset`"))?;
        let data = params
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| PhoneError::invalid("missing param `data`"))?;
        if data.len() > FILES_CHUNK_BYTES.div_ceil(3) * 4 {
            return Err(PhoneError::new("too_large", "a chunk is too large"));
        }
        let bytes = rightkit_crypto::base64_decode(data)
            .map_err(|_| PhoneError::invalid("`data` is not valid base64"))?;
        if bytes.len() > FILES_CHUNK_BYTES {
            return Err(PhoneError::new("too_large", "a chunk is too large"));
        }

        let received = bytes.len() as u64;
        let mut up = lock(upload);
        up.touched = Instant::now();
        if up.ended {
            return Err(PhoneError::invalid("the transfer has ended"));
        }
        // A retry of the chunk that finished a file whose answer was lost.
        if index < up.next_index {
            return Ok((
                received,
                json!({ "written": offset.saturating_add(received), "fileDone": true, "duplicate": true }),
            ));
        }
        if up.current.is_none() {
            if index != up.next_index || index >= up.count {
                return Err(PhoneError::invalid("files go in order, one at a time"));
            }
            let rel = valid_rel_path(
                params
                    .get("relPath")
                    .and_then(Value::as_str)
                    .ok_or_else(|| PhoneError::invalid("a file's first chunk names `relPath`"))?,
            )?;
            let size = params
                .get("size")
                .and_then(Value::as_u64)
                .ok_or_else(|| PhoneError::invalid("a file's first chunk gives `size`"))?;
            if offset != 0 {
                return Err(PhoneError::invalid("a file starts at offset 0"));
            }
            let Some(announced) = up
                .announced
                .checked_add(size)
                .filter(|sum| *sum <= up.total)
            else {
                drop(up);
                self.drop_upload(caller, id, upload);
                return Err(PhoneError::invalid(
                    "the files are larger than the announced total",
                ));
            };
            let batch = up.batch.clone();
            match inbox.open(caller, &batch, &rel, size) {
                Ok(sink) => {
                    up.announced = announced;
                    up.current = Some(Current {
                        index,
                        size,
                        written: 0,
                        sink,
                    });
                }
                Err(e) => {
                    drop(up);
                    self.drop_upload(caller, id, upload);
                    return Err(e);
                }
            }
        }
        let outcome = {
            let current = up.current.as_mut().expect("a file is open");
            if current.index != index {
                return Err(PhoneError::invalid("finish the current file first"));
            }
            let len = bytes.len() as u64;
            if offset < current.written {
                // A retry of a chunk already stored (its answer was lost).
                if offset + len <= current.written {
                    return Ok((
                        received,
                        json!({ "written": current.written, "fileDone": false, "duplicate": true }),
                    ));
                }
                return Err(PhoneError::new(
                    "bad_offset",
                    format!("expected offset {}", current.written),
                ));
            }
            if offset != current.written {
                return Err(PhoneError::new(
                    "bad_offset",
                    format!("expected offset {}", current.written),
                ));
            }
            if current.written + len > current.size {
                Err(PhoneError::invalid("more bytes than the file's `size`"))
            } else {
                current.sink.write(&bytes).map(|()| {
                    current.written += len;
                    current.written
                })
            }
        };
        match outcome {
            Err(e) => {
                drop(up);
                self.drop_upload(caller, id, upload);
                Err(e)
            }
            Ok(written) => {
                let done = up.current.as_ref().is_some_and(|c| written == c.size);
                if done {
                    let current = up.current.take().expect("a file is open");
                    match current.sink.finish() {
                        Ok(path) => {
                            up.saved.push(path);
                            up.next_index += 1;
                        }
                        Err(e) => {
                            drop(up);
                            self.drop_upload(caller, id, upload);
                            return Err(e);
                        }
                    }
                }
                Ok((received, json!({ "written": written, "fileDone": done })))
            }
        }
    }

    /// `send.files.end`.
    pub fn end(&self, caller: &Caller, params: &Value) -> Result<Value, PhoneError> {
        let (id, upload) = self.find(caller, params)?;
        let mut up = lock(&upload);
        up.touched = Instant::now();
        if !up.ended {
            if up.current.is_some() || up.next_index != up.count {
                drop(up);
                self.drop_upload(caller, &id, &upload);
                return Err(PhoneError::new(
                    "incomplete",
                    "the transfer ended before every file arrived; files already saved stay, the unfinished one was deleted",
                ));
            }
            up.ended = true;
        }
        // The answer must fit MeshLink's 256 KiB response cap whatever the file count: the count, the shared folder and at
        // most SAVED_SAMPLE paths (the phone shows one result line, not a list).
        let folder = common_parent(&up.saved);
        let sample: Vec<&String> = up.saved.iter().take(SAVED_SAMPLE).collect();
        Ok(json!({
            "saved": sample,
            "count": up.saved.len(),
            "folder": folder,
            "timing": up.timing.summary(),
        }))
    }

    /// `send.files.cancel`.
    pub fn cancel(&self, caller: &Caller, params: &Value) -> Result<Value, PhoneError> {
        if let Ok((id, upload)) = self.find(caller, params) {
            self.drop_upload(caller, &id, &upload);
        }
        Ok(json!({ "cancelled": true }))
    }

    /// Abandon uploads nobody has touched for `UPLOAD_IDLE`: partial files are deleted and the
    /// transfer cards closed. Runs on each phone request and from the host's device-link loop,
    /// so an upload whose phone vanished is cleared without another request.
    pub fn sweep(&self) {
        let stale: Vec<Arc<Mutex<Upload>>> = {
            let mut uploads = lock(&self.uploads);
            let keys: Vec<_> = uploads
                .iter()
                .filter(|(_, u)| {
                    // A busy upload (its lock held by a request) is not idle.
                    u.try_lock()
                        .is_ok_and(|u| u.touched.elapsed() > UPLOAD_IDLE)
                })
                .map(|(k, _)| k.clone())
                .collect();
            keys.iter().filter_map(|k| uploads.remove(k)).collect()
        };
        let inbox = lock(&self.inbox).clone();
        for upload in stale {
            lock(&upload).abort(inbox.as_ref());
        }
    }
}

/// A relative path from a phone, refused (not repaired) when it could leave the save folder or
/// is not a plain `a/b/c.ext`: no absolute path, drive letter, `..`, `.`, empty part, NUL or other
/// control character, backslash, over-long part or too many parts. Returns it `/`-joined. The
/// inbox then sanitizes each part again for the host OS (reserved Windows names and characters).
pub fn valid_rel_path(raw: &str) -> Result<String, PhoneError> {
    let bad = |why: &str| PhoneError::invalid(format!("a file path {why}"));
    if raw.is_empty() || raw.len() > REL_PATH_MAX {
        return Err(bad("is empty or too long"));
    }
    if raw.chars().any(|c| c.is_control() || c == '\\') {
        return Err(bad("holds a control character or a backslash"));
    }
    if raw.starts_with('/') {
        return Err(bad("must be relative"));
    }
    let parts: Vec<&str> = raw.split('/').collect();
    if parts.len() > REL_COMPONENTS_MAX {
        return Err(bad("is nested too deeply"));
    }
    for part in &parts {
        if part.is_empty() || *part == "." || *part == ".." {
            return Err(bad("holds an empty, `.` or `..` part"));
        }
        if part.len() > REL_COMPONENT_MAX {
            return Err(bad("has a part that is too long"));
        }
        if part.trim().is_empty() || part.ends_with(' ') || part.ends_with('.') {
            return Err(bad("has a part that is blank or ends with a space or dot"));
        }
    }
    let first = parts[0].as_bytes();
    if first.len() >= 2 && first[0].is_ascii_alphabetic() && first[1] == b':' {
        return Err(bad("must not start with a drive letter"));
    }
    Ok(raw.to_string())
}

/// The deepest folder every saved path shares (by path components), or None for no paths.
fn common_parent(paths: &[String]) -> Option<String> {
    let mut parts: Option<Vec<std::path::Component<'_>>> = None;
    for path in paths {
        let parent: Vec<_> = std::path::Path::new(path).parent()?.components().collect();
        parts = Some(match parts {
            None => parent,
            Some(prev) => prev
                .iter()
                .zip(parent.iter())
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| *a)
                .collect(),
        });
    }
    let parts = parts?;
    (!parts.is_empty()).then(|| {
        parts
            .iter()
            .collect::<std::path::PathBuf>()
            .display()
            .to_string()
    })
}

#[cfg(test)]
mod skill_install_tests {
    use super::*;

    struct Recorder(Mutex<Vec<SkillOffer>>);

    impl SkillInstaller for Recorder {
        fn install(&self, _from: &Caller, offer: &SkillOffer) -> Result<Value, PhoneError> {
            lock(&self.0).push(offer.clone());
            Ok(json!({ "slug": offer.slug }))
        }
    }

    fn phone() -> Caller {
        Caller {
            device_id: "device".into(),
            pairing_id: "pairing".into(),
            name: "Phone".into(),
            platform: "ios".into(),
        }
    }

    fn answered(asks: &Asks, allow: bool) {
        for _ in 0..1000 {
            if let Some(card) = asks.pending().first() {
                assert_eq!(card["chatName"], "notes");
                assert_eq!(card["preview"], "# Notes");
                assert!(asks.answer(card["askId"].as_str().expect("id"), allow));
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no card was raised");
    }

    #[test]
    fn a_skill_installs_only_after_the_owner_allows_it() {
        let (asks, installs) = (Asks::default(), SkillInstalls::default());
        let installed = Recorder(Mutex::new(Vec::new()));
        let params = json!({"clientMsgId": "install-01", "slug": "notes", "content": "# Notes"});
        let call = || {
            installs.install(
                &asks,
                &installed,
                &phone(),
                &params,
                Duration::from_secs(10),
            )
        };

        let declined = std::thread::scope(|scope| {
            let waiting = scope.spawn(call);
            answered(&asks, false);
            waiting.join().expect("thread")
        });
        assert_eq!(declined.expect_err("declined").code, "declined");
        assert!(lock(&installed.0).is_empty());

        let allowed = std::thread::scope(|scope| {
            let waiting = scope.spawn(call);
            answered(&asks, true);
            waiting.join().expect("thread")
        });
        assert_eq!(allowed.expect("allowed")["slug"], "notes");
        // A retry answers from the first install without asking again.
        assert_eq!(call().expect("retry")["deduplicated"], true);
        assert_eq!(lock(&installed.0).len(), 1);
    }

    #[test]
    fn the_owner_sees_the_metadata_that_is_installed() {
        let offer = SkillOffer::parse(
            &json!({"slug": "notes", "description": "Takes notes", "content": "# Notes"}),
        )
        .expect("offer");
        assert_eq!(offer.preview(), "description: Takes notes\n\n# Notes");
    }

    #[test]
    fn an_unanswered_or_escaping_offer_installs_nothing() {
        let (asks, installs) = (Asks::default(), SkillInstalls::default());
        let installed = Recorder(Mutex::new(Vec::new()));
        let call = |slug: &str| {
            let params = json!({"clientMsgId": "install-02", "slug": slug, "content": "# Notes"});
            installs.install(
                &asks,
                &installed,
                &phone(),
                &params,
                Duration::from_millis(20),
            )
        };
        assert_eq!(call("../notes").expect_err("slug").code, "invalid_request");
        assert_eq!(
            call("notes").expect_err("unanswered").code,
            "approval_timeout"
        );
        assert!(lock(&installed.0).is_empty());
    }
}

#[cfg(test)]
mod upload_total_tests {
    use super::*;

    struct Null;

    impl Sink for Null {
        fn write(&mut self, _chunk: &[u8]) -> Result<(), PhoneError> {
            Ok(())
        }
        fn finish(self: Box<Self>) -> Result<String, PhoneError> {
            Ok("saved".into())
        }
        fn abort(self: Box<Self>) {}
    }

    impl Inbox for Null {
        fn text(&self, _from: &Caller, _id: &str, _text: &str) -> Result<(), PhoneError> {
            Ok(())
        }
        fn begin(
            &self,
            _from: &Caller,
            _count: usize,
            _total: u64,
            _preview: &[String],
        ) -> Result<String, PhoneError> {
            Ok("batch".into())
        }
        fn open(
            &self,
            _from: &Caller,
            _batch: &str,
            _rel: &str,
            _size: u64,
        ) -> Result<Box<dyn Sink>, PhoneError> {
            Ok(Box::new(Null))
        }
        fn abandon(&self, _device_id: &str, _batch: &str) {}
    }

    #[test]
    fn the_files_of_a_transfer_together_stay_within_the_announced_total() {
        let caller = Caller {
            device_id: "device".into(),
            pairing_id: "pairing".into(),
            name: "Phone".into(),
            platform: "ios".into(),
        };
        let uploads = UploadTable::default();
        uploads.set_inbox(Arc::new(Null));
        uploads
            .begin(&caller, &json!({"count": 2, "totalBytes": 10}))
            .unwrap();
        let file = |index: u64| {
            uploads.chunk(
                &caller,
                &json!({
                    "transferId": "batch", "index": index, "offset": 0,
                    "relPath": format!("{index}.txt"), "size": 10, "data": "eHh4eHh4eHh4eA==",
                }),
            )
        };
        assert!(file(0).is_ok());
        assert!(file(1).is_err());
    }

    #[test]
    fn chunk_time_splits_into_this_computer_and_the_wait_between_calls() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut timing = ChunkTiming::default();
        timing.note(at(0), at(5), 100);
        timing.note(at(105), at(110), 50);
        assert_eq!(
            timing.summary(),
            json!({"chunkCalls": 2, "chunkBytes": 150, "wallMs": 110, "hostMs": 10, "betweenMs": 100})
        );
    }
}

#[cfg(test)]
mod hold_tests {
    use super::*;

    #[test]
    fn a_repeated_send_is_not_sent_again_and_a_failed_one_may_be_retried() {
        let dedup = SendDedup::default();
        let key = ("device".to_string(), "message-01".to_string());
        assert_eq!(dedup.begin(&key).expect("new"), None);
        assert_eq!(
            dedup.begin(&key).expect_err("in flight").code,
            "in_progress"
        );
        dedup.forget(&key);
        assert_eq!(dedup.begin(&key).expect("after a failure"), None);
        dedup.finish(&key, json!({"state": "sent"}));
        assert_eq!(
            dedup.begin(&key).expect("repeat"),
            Some(json!({"state": "sent", "deduplicated": true}))
        );
        let other = ("other".to_string(), key.1.clone());
        assert_eq!(dedup.begin(&other).expect("another device"), None);
    }

    #[test]
    fn no_more_sends_are_held_than_the_owner_can_be_shown() {
        let asks = Asks::default();
        let card = || AskCard {
            device_id: "device".into(),
            device_name: "Phone".into(),
            chat: "chat".into(),
            chat_name: "notes".into(),
            preview: "hello".into(),
            created_ms: 0,
        };
        std::thread::scope(|scope| {
            let held: Vec<_> = (0..ASKS_MAX)
                .map(|_| scope.spawn(|| asks.ask(card(), Duration::from_secs(10))))
                .collect();
            for _ in 0..1000 {
                if asks.pending().len() == ASKS_MAX {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(asks.ask(card(), Duration::ZERO), Answer::Busy);
            for pending in asks.pending() {
                asks.answer(pending["askId"].as_str().expect("id"), false);
            }
            for waiting in held {
                assert_eq!(waiting.join().expect("thread"), Answer::Declined);
            }
        });
    }
}

#[cfg(test)]
mod terminal_scope_tests {
    use super::*;

    #[test]
    fn a_terminal_is_off_until_switched_on_for_this_pairing_and_chat_access_never_gives_it() {
        let dir = std::env::temp_dir().join(format!("rk-terminal-scope-{}", std::process::id()));
        let store = PolicyStore::new(dir.join("phone-access.json"));
        store
            .set_access(
                "phone",
                "p1",
                Change::Set(Mode::Allow),
                Change::Set(Mode::Allow),
            )
            .expect("chat access");
        store.set_admin("phone", "p1", true).expect("admin");
        assert!(!store.terminal_allowed("phone", "p1"));
        store.set_terminal("phone", "p1", true).expect("on");
        assert!(store.terminal_allowed("phone", "p1"));
        assert!(!store.terminal_allowed("phone", "p2"), "another pairing");
        store.set_terminal("phone", "p1", false).expect("off");
        assert!(!store.terminal_allowed("phone", "p1"));
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }
}

#[cfg(test)]
mod desktop_scope_tests {
    use super::*;

    #[test]
    fn remote_desktop_is_its_own_switch_and_off_until_set() {
        let dir = std::env::temp_dir().join(format!("rk-desktop-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let store = PolicyStore::new(dir.join("phone-access.json"));
        store.set_terminal("phone", "p1", true).expect("terminal");
        assert!(!store.desktop_allowed("phone", "p1"));
        store.set_desktop("phone", "p1", true).expect("on");
        assert!(store.desktop_allowed("phone", "p1"));
        assert!(!store.desktop_allowed("phone", "p2"), "another pairing");
        store.set_desktop("phone", "p1", false).expect("off");
        assert!(!store.desktop_allowed("phone", "p1"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
