//! The phone service: what a paired phone may ask of this computer. The host supplies the chats,
//! the settings, the browser and screen tools and its own names through [`PhoneHost`] and
//! [`PhoneNames`]; the access rules, approvals and privileged commands are decided here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rightkit_owner_approvals::admin_sig;
use serde_json::{Value, json};

use crate::chat_confirm::{APPROVAL_ID_PREFIX, ChatConfirms, ConfirmConfig, Submission};
use crate::phone_admin::{Admin, Elevator};
use crate::phone_attachment::HeldAttachment;
use crate::phone_typing;
use crate::policy::is_phone_platform;

pub use crate::phone_policy::{
    ASK_WAIT, Access, Answer, AskCard, Asks, Caller, Change, FILES_CHUNK_BYTES, FILES_MAX_BYTES,
    FILES_MAX_COUNT, FILES_RELAY_MAX_BYTES, Inbox, Mode, PolicyStore, SEND_ITEM_TEXT_MAX,
    SEND_TEXT_MAX, SendDedup, Settings, Sink, UploadTable, client_id, str_param,
};
pub use rightkit_owner_approvals::PhoneError;

pub const PROTOCOL_VERSION: u32 = 1;
pub const LINE_MAX: u64 = 256 * 1024;
pub const READ_TURNS_DEFAULT: usize = 20;
pub const READ_TURNS_MAX: usize = 50;
pub const READ_BYTES_MAX: usize = 128 * 1024;
pub const LIST_MAX: usize = 200;
const ASK_PREVIEW_CHARS: usize = 200;
const PLATFORMS: [&str; 2] = ["ios", "android"];

/// The names and values the host's phones and people already know.
#[derive(Clone, Copy, Debug)]
pub struct PhoneNames {
    /// The app's name in messages.
    pub app: &'static str,
    /// The setting that lets phones in, named in the refusal.
    pub enable_setting: &'static str,
    /// The command a refusal tells the owner to run to enrol a phone's key.
    pub enrol_command: &'static str,
    /// The local helper that types into a chat, named in fallback reasons.
    pub helper: &'static str,
    /// The methods `phone.hello` announces.
    pub methods: &'static [&'static str],
    pub confirm: ConfirmConfig,
    /// Domain tag of the command digest.
    pub command_hash_tag: &'static str,
    /// Environment variable that hands the password helper its nonce.
    pub askpass_env: &'static str,
    /// Word of the password prompt marker, `[<word> <nonce>]`.
    pub askpass_tag: &'static str,
    /// File name, beside the running program, of the program that hands sudo the password.
    pub askpass_program: &'static str,
    /// `$0` of a shell script run as `-c <code>`.
    pub script_name: &'static str,
    /// Name of the thread that runs an approved command.
    pub admin_thread: &'static str,
}

/// A chat on this computer that a message goes to.
pub struct ChatTarget {
    pub to: String,
    pub name: String,
}

/// What a browser method needs from the service, after the gate and the key check passed.
pub struct BrowserCall<'a> {
    pub device_id: &'a str,
    pub admin_root: &'a Path,
    pub nonces: &'a admin_sig::Nonces,
    pub phone: bool,
}

pub trait PhoneHost: Send + Sync + 'static {
    fn computer(&self) -> Result<String, PhoneError>;
    /// A device-supplied name made plain and cut to `max` characters.
    fn label(&self, text: &str, max: usize) -> String;
    /// Text with secrets removed.
    fn redact(&self, text: &str) -> String;
    /// Whether the owner's own phone may read every chat, not only the selected ones.
    fn owner_reads_all_chats(&self) -> bool;
    fn type_into_chat(&self) -> bool;
    fn chat_list(&self, offset: usize, limit: usize) -> Result<Value, PhoneError>;
    fn chat_read(
        &self,
        chat: &str,
        limit: usize,
        since_ms: Option<u64>,
        all: bool,
    ) -> Result<Value, PhoneError>;
    fn chat_lookup(&self, chat: &str) -> Result<ChatTarget, PhoneError>;
    fn chat_send(&self, caller: &Caller, to: &str, text: &str) -> Result<Value, PhoneError>;
    fn typing_job(&self, to: &str, name: &str, text: &str) -> Result<phone_typing::Job, String>;
    fn typed_receipt(&self, to: &str) -> Value;
    fn unknown_receipt(&self, to: &str, why: &str) -> Value;
    fn usage(&self) -> Value;
    fn browser_enabled(&self) -> bool;
    /// Refuses when the browser cannot be used here. Asked before the phone's key is checked.
    fn browser_gate(&self) -> Result<(), PhoneError>;
    fn browser(
        &self,
        call: &BrowserCall<'_>,
        method: &str,
        params: &Value,
    ) -> Result<Value, PhoneError>;
    /// A `spot.*` method. The caller's administrator access is already checked.
    fn spot(&self, method: &str, params: &Value) -> Result<Value, PhoneError>;
}

/// The caller in this computer's own records as the owner's phone: [`crate::policy::owner_phone`], for
/// this pairing. A pairing alone does not make a phone the owner's. A registry that cannot be read is "no".
fn is_owner_phone(admin_root: &Path, caller: &Caller) -> bool {
    if !PLATFORMS.contains(&caller.platform.as_str()) {
        return false;
    }
    let Ok(registry) = crate::registry::RegistryStore::new(admin_root.join("registry.json")).load()
    else {
        return false;
    };
    registry.devices.iter().any(|d| {
        d.device.device_id == caller.device_id
            && d.pairing_id == caller.pairing_id
            && crate::policy::owner_phone(d, admin_root)
    })
}

pub struct Phone {
    policy: PolicyStore,
    asks: Asks,
    typing: phone_typing::Typing,
    sent: SendDedup,
    uploads: UploadTable,
    pub(crate) admin: Arc<Admin>,
    pub(crate) elevator: Mutex<Arc<dyn Elevator>>,
    pub(crate) admin_root: PathBuf,
    pub(crate) computer_id: Mutex<String>,
    pub(crate) nonces: admin_sig::Nonces,
    browser_nonces: admin_sig::Nonces,
    pub(crate) confirms: ChatConfirms,
    attachments: Mutex<HashMap<String, HeldAttachment>>,
    pub(crate) offers: Mutex<HashMap<String, KeyOffer>>,
    pub(crate) host: Arc<dyn PhoneHost>,
    pub(crate) names: &'static PhoneNames,
}

pub(crate) struct KeyOffer {
    pub(crate) name: String,
    pub(crate) public_key: String,
    pub(crate) key_id: String,
    pub(crate) at: Instant,
}

pub(crate) const KEY_OFFER_KEEP: Duration = Duration::from_secs(10 * 60);

impl Phone {
    pub fn new(
        root: &Path,
        host: Arc<dyn PhoneHost>,
        names: &'static PhoneNames,
        elevator: Arc<dyn Elevator>,
    ) -> Phone {
        Phone {
            policy: PolicyStore::new(root.join("phone-access.json")),
            asks: Asks::default(),
            typing: phone_typing::Typing::new(names.helper),
            sent: SendDedup::default(),
            uploads: UploadTable::default(),
            admin: Arc::new(Admin {
                audit_path: root.join("admin-audit.jsonl"),
                ..Admin::default()
            }),
            elevator: Mutex::new(elevator),
            admin_root: root.to_path_buf(),
            computer_id: Mutex::new(String::new()),
            nonces: admin_sig::Nonces::new(root.join("admin-nonces.json")),
            browser_nonces: admin_sig::Nonces::new(root.join("browser-nonces.json")),
            confirms: ChatConfirms::new(root, names.confirm),
            attachments: Mutex::new(HashMap::new()),
            offers: Mutex::new(HashMap::new()),
            host,
            names,
        }
    }

    pub fn set_inbox(&self, inbox: Arc<dyn Inbox>) {
        self.uploads.set_inbox(inbox);
    }

    fn inbox(&self) -> Result<Arc<dyn Inbox>, PhoneError> {
        self.uploads.inbox().ok_or_else(|| {
            PhoneError::new(
                "not_built",
                format!(
                    "this build of {} cannot receive from phones",
                    self.names.app
                ),
            )
        })
    }

    pub fn asks(&self) -> &Asks {
        &self.asks
    }

    pub fn typing(&self) -> &phone_typing::Typing {
        &self.typing
    }

    fn owner_phone_all_chats(&self, caller: &Caller) -> bool {
        self.owner_phone(caller) && self.host.owner_reads_all_chats()
    }

    fn owner_phone(&self, caller: &Caller) -> bool {
        is_owner_phone(&self.admin_root, caller)
    }

    pub fn access_for(
        &self,
        device_id: &str,
        pairing_id: &str,
        settings: &Settings,
    ) -> Result<Access, PhoneError> {
        self.policy.access_for(device_id, pairing_id, settings)
    }

    pub fn set_access(
        &self,
        device_id: &str,
        pairing_id: &str,
        read: Change,
        send: Change,
    ) -> Result<(), PhoneError> {
        self.policy.set_access(device_id, pairing_id, read, send)
    }

    pub fn set_admin_access(
        &self,
        device_id: &str,
        pairing_id: &str,
        allow: bool,
    ) -> Result<(), PhoneError> {
        let written = self.policy.set_admin(device_id, pairing_id, allow);
        let mut revocation: Result<(), PhoneError> = Ok(());
        let mut stopped: Result<(), PhoneError> = Ok(());
        #[cfg(not(unix))]
        if allow && written.is_ok() {
            revocation = admin_sig::clear_local_revocation(&self.admin_root, device_id);
        }
        if !allow && written.is_ok() {
            revocation = admin_sig::revoke_device_local(&self.admin_root, device_id, now_ms());
            lock(&self.offers).remove(device_id);
            let elevator = lock(&self.elevator).clone();
            stopped = self
                .admin
                .switch_off(&*elevator, device_id, Some(pairing_id));
        }
        written.and(stopped).and(revocation)
    }

    /// The phone was unpaired: no command of it runs on. An error means one may still be running.
    pub fn unpaired(&self, device_id: &str) -> Result<(), PhoneError> {
        lock(&self.offers).remove(device_id);
        let elevator = lock(&self.elevator).clone();
        self.admin.switch_off(&*elevator, device_id, None)
    }

    pub fn admin_allowed(&self, device_id: &str, pairing_id: &str) -> bool {
        self.policy.admin_allowed(device_id, pairing_id)
    }

    /// Switch this phone's terminal on or off. Only the stored choice: the host that switches it
    /// off also closes the phone's connections, which ends an open terminal.
    pub fn set_terminal_access(
        &self,
        device_id: &str,
        pairing_id: &str,
        allow: bool,
    ) -> Result<(), PhoneError> {
        self.policy.set_terminal(device_id, pairing_id, allow)
    }

    pub fn terminal_allowed(&self, device_id: &str, pairing_id: &str) -> bool {
        self.policy.terminal_allowed(device_id, pairing_id)
    }

    /// Switch the relay for this phone's remote desktop.
    pub fn set_desktop_relay(
        &self,
        device_id: &str,
        pairing_id: &str,
        allow: bool,
    ) -> Result<(), PhoneError> {
        self.policy.set_desktop_relay(device_id, pairing_id, allow)
    }

    /// Whether the owner switched the relay on for this pairing.
    pub fn desktop_relay_allowed(&self, device_id: &str, pairing_id: &str) -> bool {
        self.policy.desktop_relay_allowed(device_id, pairing_id)
    }

    /// Set or remove the owner's signaling Worker address.
    pub fn set_relay_worker(&self, address: Option<&str>) -> Result<(), PhoneError> {
        self.policy.set_relay_worker(address)
    }

    /// The owner's signaling Worker address, or none.
    pub fn relay_worker(&self) -> Option<String> {
        self.policy.relay_worker()
    }

    /// Switch this phone's remote desktop on or off.
    pub fn set_desktop_access(
        &self,
        device_id: &str,
        pairing_id: &str,
        allow: bool,
    ) -> Result<(), PhoneError> {
        self.policy.set_desktop(device_id, pairing_id, allow)
    }

    /// Whether the owner switched remote desktop on for this pairing.
    pub fn desktop_allowed(&self, device_id: &str, pairing_id: &str) -> bool {
        self.policy.desktop_allowed(device_id, pairing_id)
    }

    pub fn handle(
        &self,
        caller: &Caller,
        settings: &Settings,
        request: &Value,
    ) -> Result<Value, PhoneError> {
        if !settings.enabled {
            return Err(PhoneError::new(
                "phone_off",
                format!(
                    "this computer does not serve phones ({} Settings, {})",
                    self.names.app, self.names.enable_setting
                ),
            ));
        }
        if !PLATFORMS.contains(&caller.platform.as_str()) {
            return Err(PhoneError::new(
                "forbidden",
                "this service is for paired phones",
            ));
        }
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        self.sweep_uploads();
        let empty = json!({});
        let params = request
            .get("params")
            .filter(|p| p.is_object())
            .unwrap_or(&empty);
        let access = self.access_for(&caller.device_id, &caller.pairing_id, settings)?;
        let need_read = || {
            if access.read == Mode::Allow {
                Ok(())
            } else {
                Err(PhoneError::new(
                    "denied",
                    "this computer does not let this phone read chats",
                ))
            }
        };
        match method {
            "phone.hello" => {
                let admin_unavailable = self.admin_elevator().err().map(|e| e.message);
                Ok(json!({
                    "version": PROTOCOL_VERSION,
                    "computer": self.host.computer().unwrap_or_else(|_| "Computer".to_string()),
                    "access": { "read": access.read.as_str(), "send": access.send.as_str() },
                    "methods": self.names.methods,
                    "browser": { "enabled": self.host.browser_enabled() },
                    "terminal": {
                        "allowed": self.terminal_allowed(&caller.device_id, &caller.pairing_id),
                    },
                    "admin": {
                        "allowed": self.admin_allowed(&caller.device_id, &caller.pairing_id),
                        "elevation": lock(&self.elevator).mode(),
                        "needsPassword": lock(&self.elevator).needs_password(),
                        "available": admin_unavailable.is_none(),
                        "signatureRequired": lock(&self.elevator).requires_signature(),
                        "keyEnrolled": admin_sig::enrolled_for(&self.admin_root, &caller.device_id).unwrap_or(false),
                        "unavailable": admin_unavailable,
                    },
                    "send": {
                        "textMaxBytes": SEND_ITEM_TEXT_MAX,
                        "chunkBytes": FILES_CHUNK_BYTES,
                        "maxBytes": FILES_MAX_BYTES,
                        "maxFiles": FILES_MAX_COUNT,
                        "relayMaxBytes": FILES_RELAY_MAX_BYTES,
                    },
                }))
            }
            "chat.list" => {
                need_read()?;
                let offset = match params.get("offset") {
                    None | Some(Value::Null) => 0,
                    Some(v) => v
                        .as_u64()
                        .ok_or_else(|| PhoneError::invalid("`offset` is 0 or more"))?
                        as usize,
                };
                let limit = match params.get("limit") {
                    None | Some(Value::Null) => LIST_MAX,
                    Some(v) => v
                        .as_u64()
                        .filter(|n| *n >= 1)
                        .ok_or_else(|| PhoneError::invalid("`limit` is 1 or more"))?
                        .min(LIST_MAX as u64) as usize,
                };
                self.host.chat_list(offset, limit)
            }
            "usage.read" => {
                need_read()?;
                Ok(self.host.usage())
            }
            "chat.read" => {
                need_read()?;
                let id = str_param(params, "chat")?;
                let limit = match params.get("limit") {
                    None | Some(Value::Null) => READ_TURNS_DEFAULT,
                    Some(v) => v
                        .as_u64()
                        .filter(|n| *n >= 1)
                        .ok_or_else(|| PhoneError::invalid("`limit` is 1 or more"))?
                        .min(READ_TURNS_MAX as u64) as usize,
                };
                let since_ms = match params.get("sinceMs") {
                    None | Some(Value::Null) => None,
                    Some(v) => Some(
                        v.as_u64()
                            .ok_or_else(|| PhoneError::invalid("`sinceMs` is a time in ms"))?,
                    ),
                };
                let all = self.owner_phone_all_chats(caller);
                self.host.chat_read(id, limit, since_ms, all)
            }
            "chat.send" => self.send(caller, &access, params),
            "send.text" => self.send_text(caller, params),
            "send.files.begin" => self.files_begin(caller, params),
            "send.files.chunk" => self.files_chunk(caller, params),
            "send.files.end" => self.files_end(caller, params),
            "send.files.cancel" => self.files_cancel(caller, params),
            "admin.pending" => self.admin_pending(caller),
            "admin.approve" => self.admin_approve(caller, params),
            "admin.deny" => self.admin_deny(caller, params),
            "admin.status" => self.admin_status(caller, params),
            "admin.challenge" => self.admin_challenge(caller, params),
            "admin.offerKey" => self.admin_offer_key(caller, params),
            "confirm.challenge" => self.confirm_challenge(caller, params, false),
            "confirm.approve" => self.confirm_approve(caller, params, false),
            "confirm.deny" => self.confirm_deny(caller, params, false),
            "approvals.pending" => self.approvals_pending(caller),
            "approvals.challenge" => self.confirm_challenge(caller, params, true),
            "approvals.approve" => {
                let answer = self.confirm_approve(caller, params, true);
                self.drop_settled_attachments();
                answer
            }
            "approvals.deny" => {
                let answer = self.confirm_deny(caller, params, true);
                self.drop_settled_attachments();
                answer
            }
            "approvals.attachment" => self.approvals_attachment(caller, params),
            "confirm.status" => {
                self.need_admin(caller)?;
                Ok(self.confirms.snapshot(str_param(params, "id")?))
            }
            browser if browser.starts_with("browser.") => self.browser(caller, browser, params),
            spot if spot.starts_with("spot.") => self.spot(caller, spot, params),
            "receive.list" | "receive.take" | "receive.ack" => {
                crate::phone_outbox::dispatch(caller, method, params).unwrap_or_else(|| {
                    Err(PhoneError::new("unknown_method", "unknown phone method"))
                })
            }
            _ => Err(PhoneError::new("unknown_method", "unknown phone method")),
        }
    }

    fn spot(&self, caller: &Caller, method: &str, params: &Value) -> Result<Value, PhoneError> {
        self.need_admin(caller)?;
        self.host.spot(method, params)
    }

    pub fn browser(
        &self,
        caller: &Caller,
        method: &str,
        params: &Value,
    ) -> Result<Value, PhoneError> {
        self.host.browser_gate()?;
        if !admin_sig::enrolled_for(&self.admin_root, &caller.device_id)? {
            return Err(self.not_enrolled());
        }
        let phone = is_phone_platform(&caller.platform);
        self.host.browser(
            &BrowserCall {
                device_id: &caller.device_id,
                admin_root: &self.admin_root,
                nonces: &self.browser_nonces,
                phone,
            },
            method,
            params,
        )
    }

    pub(crate) fn not_enrolled(&self) -> PhoneError {
        PhoneError::new(
            "key_not_enrolled",
            format!(
                "this device's approval key is not enrolled at this computer; run `{}` here",
                self.names.enrol_command
            ),
        )
    }

    fn send(&self, caller: &Caller, access: &Access, params: &Value) -> Result<Value, PhoneError> {
        let chat_id = str_param(params, "chat")?;
        let text = params
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| PhoneError::invalid("missing param `text`"))?;
        if text.trim().is_empty() {
            return Err(PhoneError::invalid("the message text is empty"));
        }
        if text.len() > SEND_TEXT_MAX {
            return Err(PhoneError::new(
                "too_large",
                format!("a message is at most {SEND_TEXT_MAX} bytes"),
            ));
        }
        let client = client_id(params)?;
        if access.send == Mode::Deny {
            return Err(PhoneError::new(
                "denied",
                "this computer does not let this phone send to chats",
            ));
        }
        let key = (caller.device_id.clone(), client.to_string());
        if let Some(done) = self.sent.begin(&key)? {
            return Ok(done);
        }
        let result = self.send_once(caller, access, chat_id, text);
        match &result {
            Ok(value) => self.sent.finish(&key, value.clone()),
            Err(_) => self.sent.forget(&key),
        }
        result
    }

    fn send_once(
        &self,
        caller: &Caller,
        access: &Access,
        chat_id: &str,
        text: &str,
    ) -> Result<Value, PhoneError> {
        let target = self.host.chat_lookup(chat_id)?;
        if access.send == Mode::Ask {
            let preview: String = self
                .host
                .redact(text)
                .chars()
                .take(ASK_PREVIEW_CHARS)
                .collect();
            let card = AskCard {
                device_id: caller.device_id.clone(),
                device_name: self.host.label(&caller.name, 40),
                chat: target.to.clone(),
                chat_name: self.host.redact(&target.name),
                preview,
                created_ms: now_ms(),
            };
            match self.asks.ask(card, ASK_WAIT) {
                Answer::Allowed => {}
                Answer::Declined => {
                    return Err(PhoneError::new(
                        "declined",
                        "the owner declined this message",
                    ));
                }
                Answer::TimedOut => {
                    return Err(PhoneError::retry(
                        "ask_timeout",
                        format!(
                            "the computer is waiting for you to approve it: open {} > Devices on the computer and tap Allow, or set this phone's Send to Allow",
                            self.names.app
                        ),
                    ));
                }
                Answer::Busy => {
                    return Err(PhoneError::retry(
                        "busy",
                        "too many messages are waiting for the owner",
                    ));
                }
            }
        }
        let mut not_typed = String::new();
        if self.owner_phone(caller) && self.host.type_into_chat() {
            match self.host.typing_job(&target.to, &target.name, text) {
                Ok(job) => match self.typing.run(job) {
                    phone_typing::Outcome::Typed => {
                        return Ok(self.host.typed_receipt(&target.to));
                    }
                    phone_typing::Outcome::Unknown(why) => {
                        return Ok(self.host.unknown_receipt(&target.to, &why));
                    }
                    phone_typing::Outcome::Fallback(why) => not_typed = why,
                },
                Err(why) => not_typed = why,
            }
        }
        let mut sent = self.host.chat_send(caller, &target.to, text)?;
        if !not_typed.is_empty() {
            let detail = sent["detail"].as_str().unwrap_or("").trim().to_string();
            sent["detail"] = json!(
                format!("{detail} Not typed into the chat as your own message: {not_typed}.")
                    .trim()
                    .to_string()
            );
            sent["typeFallback"] = json!(not_typed);
        }
        Ok(sent)
    }
}

impl Phone {
    fn send_text(&self, caller: &Caller, params: &Value) -> Result<Value, PhoneError> {
        let text = params
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| PhoneError::invalid("missing param `text`"))?;
        if text.trim().is_empty() {
            return Err(PhoneError::invalid("the text is empty"));
        }
        if text.len() > SEND_ITEM_TEXT_MAX {
            return Err(PhoneError::new(
                "too_large",
                format!("a text is at most {SEND_ITEM_TEXT_MAX} bytes"),
            ));
        }
        let client = client_id(params)?;
        let inbox = self.inbox()?;
        let key = (caller.device_id.clone(), format!("text:{client}"));
        if let Some(done) = self.sent.begin(&key)? {
            return Ok(done);
        }
        let id = {
            let digest = rightkit_fs::digest::sha256_bytes(
                format!("{}\n{client}", caller.device_id).as_bytes(),
            );
            format!("p{}", &digest[..40])
        };
        match inbox.text(caller, &id, text) {
            Ok(()) => {
                let value = json!({ "delivered": true, "bytes": text.len() });
                self.sent.finish(&key, value.clone());
                Ok(value)
            }
            Err(e) => {
                self.sent.forget(&key);
                Err(e)
            }
        }
    }

    fn files_begin(&self, caller: &Caller, params: &Value) -> Result<Value, PhoneError> {
        self.inbox()?;
        self.uploads.begin(caller, params)
    }

    fn files_chunk(&self, caller: &Caller, params: &Value) -> Result<Value, PhoneError> {
        self.uploads.chunk(caller, params)
    }

    fn files_end(&self, caller: &Caller, params: &Value) -> Result<Value, PhoneError> {
        self.uploads.end(caller, params)
    }

    fn files_cancel(&self, caller: &Caller, params: &Value) -> Result<Value, PhoneError> {
        self.uploads.cancel(caller, params)
    }

    pub fn sweep_uploads(&self) {
        self.uploads.sweep();
    }
}

impl Phone {
    fn confirm_challenge(
        &self,
        caller: &Caller,
        params: &Value,
        approval: bool,
    ) -> Result<Value, PhoneError> {
        self.need_admin(caller)?;
        let id = str_param(params, "id")?;
        Self::kind_ok(id, approval)?;
        if !admin_sig::enrolled_for(&self.admin_root, &caller.device_id)? {
            return Err(self.not_enrolled());
        }
        let computer = lock(&self.computer_id).clone();
        if computer.is_empty() {
            return Err(PhoneError::retry(
                "not_ready",
                "this computer's device identity is not ready; try again",
            ));
        }
        if !self.confirms.is_pending(id) {
            return Err(PhoneError::new(
                "not_found",
                "that request is gone, answered or expired",
            ));
        }
        let (nonce, expires) = self.nonces.issue(id, &caller.device_id, now_ms())?;
        Ok(json!({
            "id": id,
            "nonce": nonce,
            "expiresMs": expires,
            "computerDevice": computer,
            "phoneDevice": caller.device_id,
        }))
    }

    pub fn act_challenge(&self, caller: &Caller, request_id: &str) -> Result<Value, PhoneError> {
        self.need_admin(caller)?;
        if !admin_sig::enrolled_for(&self.admin_root, &caller.device_id)? {
            return Err(self.not_enrolled());
        }
        let computer = lock(&self.computer_id).clone();
        if computer.is_empty() {
            return Err(PhoneError::retry(
                "not_ready",
                "this computer's device identity is not ready; try again",
            ));
        }
        let (nonce, expires) = self.nonces.issue(request_id, &caller.device_id, now_ms())?;
        Ok(json!({
            "nonce": nonce,
            "expiresMs": expires,
            "computerDevice": computer,
            "phoneDevice": caller.device_id,
        }))
    }

    pub fn relay_challenge(&self, caller: &Caller, request_id: &str) -> Result<Value, PhoneError> {
        self.need_admin(caller)?;
        if !admin_sig::enrolled_for(&self.admin_root, &caller.device_id)? {
            return Err(self.not_enrolled());
        }
        let computer = lock(&self.computer_id).clone();
        if computer.is_empty() {
            return Err(PhoneError::retry(
                "not_ready",
                "this computer's device identity is not ready; try again",
            ));
        }
        let (nonce, expires) = self.nonces.issue_for(
            request_id,
            &caller.device_id,
            now_ms(),
            admin_sig::RELAY_TTL_MS,
        )?;
        Ok(json!({
            "nonce": nonce,
            "expiresMs": expires,
            "computerDevice": computer,
            "phoneDevice": caller.device_id,
        }))
    }

    pub fn relay_verify_here(
        &self,
        phone_id: &str,
        computer_id: &str,
        request_id: &str,
        payload_hash: &str,
        params: &Value,
    ) -> Result<String, PhoneError> {
        admin_sig::check_relay(
            &self.admin_root,
            &self.nonces,
            phone_id,
            computer_id,
            request_id,
            payload_hash,
            params,
            now_ms(),
        )
    }

    pub fn act_check(
        &self,
        caller: &Caller,
        request_id: &str,
        payload_hash: &str,
        params: &Value,
    ) -> Result<String, PhoneError> {
        self.need_admin(caller)?;
        let computer = lock(&self.computer_id).clone();
        admin_sig::check_inbox_act(
            &self.admin_root,
            &self.nonces,
            &caller.device_id,
            &computer,
            request_id,
            payload_hash,
            params,
            now_ms(),
        )
    }

    pub fn signed_check(
        &self,
        caller: &Caller,
        tag: &str,
        request_id: &str,
        payload_hash: &str,
        params: &Value,
    ) -> Result<String, PhoneError> {
        self.need_admin(caller)?;
        let computer = lock(&self.computer_id).clone();
        admin_sig::check_signed(
            tag,
            &self.admin_root,
            &self.nonces,
            &caller.device_id,
            &computer,
            request_id,
            payload_hash,
            params,
            now_ms(),
        )
    }

    fn confirm_approve(
        &self,
        caller: &Caller,
        params: &Value,
        approval: bool,
    ) -> Result<Value, PhoneError> {
        self.need_admin(caller)?;
        let id = str_param(params, "id")?;
        Self::kind_ok(id, approval)?;
        if approval && rightkit_owner_approvals::phone_challenge::one_time_answer(params)? == "deny"
        {
            self.confirms.deny(&caller.device_id, id)?;
            return Ok(json!({ "state": "denied" }));
        }
        let hash = str_param(params, "payloadHash")?;
        let computer = lock(&self.computer_id).clone();
        self.confirms.approve(
            &self.admin_root,
            &self.nonces,
            &computer,
            &caller.device_id,
            &caller.pairing_id,
            id,
            hash,
            params,
        )?;
        Ok(json!({ "state": "approved" }))
    }

    fn confirm_deny(
        &self,
        caller: &Caller,
        params: &Value,
        approval: bool,
    ) -> Result<Value, PhoneError> {
        self.need_admin(caller)?;
        let id = str_param(params, "id")?;
        Self::kind_ok(id, approval)?;
        self.confirms.deny(&caller.device_id, id)?;
        Ok(json!({ "state": "denied" }))
    }

    fn kind_ok(id: &str, approval: bool) -> Result<(), PhoneError> {
        if id.starts_with(APPROVAL_ID_PREFIX) == approval {
            Ok(())
        } else {
            Err(PhoneError::new(
                "not_found",
                "that request is gone, answered or expired",
            ))
        }
    }

    fn approvals_pending(&self, caller: &Caller) -> Result<Value, PhoneError> {
        self.need_admin(caller)?;
        self.drop_settled_attachments();
        Ok(json!({
            "computer": self.host.computer().unwrap_or_else(|_| "Computer".to_string()),
            "computerDevice": lock(&self.computer_id).clone(),
            "keyEnrolled": admin_sig::enrolled_for(&self.admin_root, &caller.device_id).unwrap_or(false),
            "approvals": self.confirms.approval_rows(),
        }))
    }

    fn drop_settled_attachments(&self) {
        lock(&self.attachments).retain(|id, _| self.confirms.is_pending(id));
    }

    fn approvals_attachment(&self, caller: &Caller, params: &Value) -> Result<Value, PhoneError> {
        self.need_admin(caller)?;
        self.drop_settled_attachments();
        let id = str_param(params, "id")?;
        let reference = str_param(params, "ref")?;
        let offset = params.get("offset").and_then(Value::as_u64).unwrap_or(0);
        let attachments = lock(&self.attachments);
        let Some(held) = attachments.get(id).filter(|h| h.reference() == reference) else {
            return Err(PhoneError::new(
                "not_found",
                "no file is held for that request",
            ));
        };
        held.chunk(offset)
    }

    pub fn approval_submit(
        &self,
        requester_device_id: &str,
        requester_name: &str,
        request_id: &str,
        operation: &Value,
        attachment: Option<Vec<u8>>,
    ) -> Result<Value, PhoneError> {
        if !admin_sig::any_enrolled(&self.admin_root) {
            return Err(self.none_enrolled());
        }
        let held = attachment
            .map(|bytes| HeldAttachment::new(operation, bytes))
            .transpose()?;
        let queued = self.confirms.submit_approval(
            requester_device_id,
            requester_name,
            request_id,
            operation,
        )?;
        if let (Some(held), Some(id)) = (held, queued["id"].as_str()) {
            lock(&self.attachments).insert(id.to_string(), held);
        }
        self.drop_settled_attachments();
        Ok(queued)
    }

    pub fn approval_status(
        &self,
        id: &str,
        operation: &Value,
        active: &dyn Fn(&str, &str) -> bool,
    ) -> Result<Value, PhoneError> {
        let status =
            self.confirms
                .approval_status(id, operation, active, &|phone, pairing, key| {
                    self.admin_allowed(phone, pairing)
                        && admin_sig::enrolled_key(&self.admin_root, phone, key)
                });
        self.drop_settled_attachments();
        status
    }

    pub fn confirm_submit(&self, request: Submission) -> Result<Value, PhoneError> {
        if !admin_sig::any_enrolled(&self.admin_root) {
            return Err(self.none_enrolled());
        }
        self.confirms.submit(request)
    }

    pub fn confirm_status(&self, id: &str, active: &dyn Fn(&str, &str) -> bool) -> Value {
        self.confirms.status(id, active, &|phone, pairing, key| {
            self.admin_allowed(phone, pairing)
                && admin_sig::enrolled_key(&self.admin_root, phone, key)
        })
    }

    pub(crate) fn none_enrolled(&self) -> PhoneError {
        PhoneError::new(
            "key_not_enrolled",
            format!(
                "no phone approval key is enrolled at this computer; run `{}` here",
                self.names.enrol_command
            ),
        )
    }
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod owner_phone_tests {
    use serde_json::json;

    use super::*;
    use crate::DevicePlatform;
    use crate::identity::DeviceIdentity;
    use crate::registry::RegistryStore;
    use crate::test_support::{parsed, record, temp_dir};

    #[test]
    fn a_paired_phone_without_an_enrolled_key_is_not_the_owners() {
        let root = temp_dir();
        let phone = DeviceIdentity::from_seed(&[7; 32], DevicePlatform::Ios, None).unwrap();
        RegistryStore::new(root.join("registry.json"))
            .update(|registry| {
                registry.devices.push(parsed(&record(&phone, json!({}))));
                Ok(())
            })
            .unwrap();
        let caller = Caller {
            device_id: phone.device_id().to_string(),
            pairing_id: format!("pairing-{}", phone.device_id()),
            name: "phone".to_string(),
            platform: "ios".to_string(),
        };
        assert!(!is_owner_phone(&root, &caller));
    }
}
