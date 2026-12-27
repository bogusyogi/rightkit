//! The service's state file.

use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub fingerprint: String,
    pub alias: String,
    pub device_type: Option<String>,
    pub device_model: Option<String>,
    pub trust: String,
    pub path: Option<String>,
    pub protocol: Option<String>,
}

/// How a device is reached right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Offline,
    Relay,
    Direct,
    Nearby,
}

impl Route {
    /// The route a service's word names; `None` for any other word.
    pub fn named(word: &str) -> Option<Self> {
        match word {
            "nearby" => Some(Route::Nearby),
            "direct" => Some(Route::Direct),
            "relay" => Some(Route::Relay),
            _ => None,
        }
    }
}

/// What sort of machine a device is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Phone,
    Computer,
    Browser,
    Terminal,
    Server,
    Unknown,
}

impl Device {
    /// The kind the device says it is.
    pub fn kind(&self) -> Kind {
        match self.device_type.as_deref() {
            Some("mobile") => Kind::Phone,
            Some("desktop") => Kind::Computer,
            Some("web") => Kind::Browser,
            Some("headless") => Kind::Terminal,
            Some("server") => Kind::Server,
            _ => Kind::Unknown,
        }
    }

    /// [`Device::kind`], else what the model names; for a picture of it.
    pub fn shape(&self) -> Kind {
        match self.kind() {
            Kind::Unknown => match self.device_model.as_deref() {
                Some("iOS" | "Android") => Kind::Phone,
                Some("macOS" | "Windows") => Kind::Computer,
                Some("Linux") => Kind::Server,
                _ => Kind::Unknown,
            },
            kind => kind,
        }
    }

    pub fn is_paired(&self) -> bool {
        self.protocol.as_deref() == Some("mesh")
    }

    pub fn is_offline(&self) -> bool {
        self.is_paired() && self.path.as_deref().is_none_or(str::is_empty)
    }

    /// Whether a paste can go to it now. Text for an offline computer waits in the mailbox,
    /// when one is set up.
    pub fn takes_paste(&self, text: bool, mailbox: bool) -> bool {
        !self.is_offline()
            || (text
                && mailbox
                && matches!(
                    self.device_model.as_deref(),
                    Some("macOS" | "Windows" | "Linux")
                ))
    }

    pub fn is_desktop_peer(&self) -> bool {
        self.is_paired() && matches!(self.device_model.as_deref(), Some("macOS" | "Windows"))
    }

    pub fn route(&self) -> Route {
        if self.is_offline() {
            Route::Offline
        } else {
            self.named_route().unwrap_or(Route::Nearby)
        }
    }

    /// The route the service named for it; `None` when it named none.
    pub fn named_route(&self) -> Option<Route> {
        self.path.as_deref().and_then(Route::named)
    }

    /// One word to name it by where there is little room.
    pub fn short_name(&self) -> String {
        let mut name = self.alias.trim().to_string();
        if name.is_empty() {
            return self.alias.clone();
        }
        if let Some(dot) = name.find('.').filter(|&i| i > 0) {
            name.truncate(dot);
        }
        let title = |w: &str| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase())
                .unwrap_or_default()
        };
        if name.contains('-')
            && name == name.to_uppercase()
            && let Some(last) = name.split('-').rfind(|w| !w.is_empty())
        {
            return title(last);
        }
        if let Some(first) = name.split(['-', ' ']).find(|w| !w.is_empty()) {
            name = first.to_string();
        }
        if name == name.to_uppercase() && name.chars().any(char::is_alphabetic) {
            name = title(&name);
        }
        name
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Incoming {
    pub id: String,
    pub from: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub is_message: bool,
    pub preview: Option<String>,
    pub first_file: Option<String>,
    pub verified: bool,
}

/// What a card says under an incoming request's title, one part at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IncomingNote {
    /// The first file's name.
    File(String),
    /// The sender could not be confirmed.
    Unconfirmed,
    /// Its files go to the folder for unconfirmed senders.
    SavesUnverified,
    /// Its files go to the folder of this name; `None` is the service's own, the downloads.
    SavesTo(Option<String>),
}

impl Incoming {
    /// The parts to say, in order, with `save_dir` the folder the service saves to.
    pub fn notes(&self, save_dir: Option<&str>) -> Vec<IncomingNote> {
        let mut notes = Vec::new();
        if !self.is_message
            && let Some(file) = self.first_file.as_ref().filter(|file| !file.is_empty())
        {
            notes.push(IncomingNote::File(file.clone()));
        }
        if !self.verified {
            notes.push(IncomingNote::Unconfirmed);
            if !self.is_message {
                notes.push(IncomingNote::SavesUnverified);
            }
        } else if !self.is_message {
            notes.push(IncomingNote::SavesTo(
                save_dir.map(super::files::folder_name),
            ));
        }
        notes
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Transfer {
    pub id: String,
    pub direction: String,
    pub peer: String,
    pub state: String,
    pub total_bytes: u64,
    pub done_bytes: u64,
    pub files_total: usize,
    pub files_done: usize,
    pub current: Option<String>,
    pub saved_to: Option<String>,
    pub saved_files: Vec<String>,
    pub error: Option<String>,
    pub message: Option<String>,
    pub clipboard: bool,
    pub retryable: bool,
}

/// What a transfer's wire `state` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Active,
    Done,
    /// Held for a computer that is away.
    Queued,
    Declined,
    Failed,
    /// Waiting for the other side; any other word reads as this.
    Waiting,
}

/// What a sending card says beside its byte count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileNote<'a> {
    /// The file in progress and the count.
    Position(usize, usize),
    /// The name of the file in progress.
    Current(&'a str),
}

/// How a transfer's card stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Waiting,
    Active,
    Done,
    Problem,
}

impl Phase {
    pub fn stage(self) -> Stage {
        match self {
            Phase::Active => Stage::Active,
            Phase::Done => Stage::Done,
            Phase::Queued | Phase::Waiting => Stage::Waiting,
            Phase::Declined | Phase::Failed => Stage::Problem,
        }
    }
}

impl Transfer {
    pub fn phase(&self) -> Phase {
        match self.state.as_str() {
            "active" => Phase::Active,
            "done" => Phase::Done,
            "queued" => Phase::Queued,
            "declined" => Phase::Declined,
            "failed" => Phase::Failed,
            _ => Phase::Waiting,
        }
    }

    /// The share to show: the bytes so far while active, the whole once done, else none.
    pub fn progress(&self) -> Option<f32> {
        match self.phase() {
            Phase::Active => Some(self.fraction()),
            Phase::Done => Some(1.0),
            _ => None,
        }
    }

    pub fn can_cancel(&self) -> bool {
        matches!(self.phase(), Phase::Active | Phase::Waiting)
    }

    pub fn can_retry(&self) -> bool {
        self.phase() == Phase::Failed && self.retryable
    }

    pub fn is_open(&self) -> bool {
        self.state == "active" || self.state == "waiting"
    }

    pub fn is_waiting(&self) -> bool {
        self.state == "waiting"
    }

    pub fn is_sending(&self) -> bool {
        self.direction == "send"
    }

    /// The number of the file in progress and the count, when there is more than one.
    pub fn file_position(&self) -> Option<(usize, usize)> {
        (self.files_total > 1).then(|| {
            (
                (self.files_done + 1).min(self.files_total),
                self.files_total,
            )
        })
    }

    /// The position among several files, else the current file's name when it has one.
    pub fn file_note(&self) -> Option<FileNote<'_>> {
        match self.file_position() {
            Some((file, count)) => Some(FileNote::Position(file, count)),
            None => self
                .current
                .as_deref()
                .filter(|name| !name.is_empty())
                .map(FileNote::Current),
        }
    }

    /// How many files a finished transfer counts as, never none.
    pub fn done_file_count(&self) -> usize {
        self.files_total.max(1)
    }

    pub fn is_queued(&self) -> bool {
        self.state == "queued"
    }

    pub fn fraction(&self) -> f32 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.done_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatLink {
    pub device: String,
    pub chats: u64,
    pub ok_ms: Option<u64>,
    pub error: bool,
    pub error_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chat {
    pub at_ms: u64,
    pub sent: bool,
    pub outcome: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub running: bool,
    pub error: Option<String>,
    pub error_kind: Option<String>,
    pub local_network: Option<String>,
    pub save_dir: Option<String>,
    pub devices: Vec<Device>,
    pub incoming: Vec<Incoming>,
    pub transfers: Vec<Transfer>,
    pub send_requests: HashMap<String, String>,
    /// The service publishes which transfer each request became; an older one does not.
    pub names_requests: bool,
    pub warnings: Vec<String>,
    pub notice: Option<(u64, String)>,
    pub scanning: bool,
    pub updated_at: f64,
    pub chat: Option<Chat>,
    pub chat_enabled: bool,
    pub chat_links: Vec<ChatLink>,
}

impl State {
    /// The system keeps the service off the local network.
    pub fn network_blocked(&self) -> bool {
        self.local_network.as_deref() == Some("blocked")
    }
}

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

fn number(value: &Value, key: &str) -> f64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn items<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn strings(value: &Value, key: &str) -> Vec<String> {
    items(value, key)
        .iter()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect()
}

fn positive_ms(value: &Value, key: &str) -> Option<u64> {
    value
        .get(key)
        .and_then(Value::as_f64)
        .filter(|ms| *ms > 0.0)
        .map(|ms| ms as u64)
}

/// Reads a state file of at most `max_bytes`. Blocked devices are left out. A device without a
/// trust state, a request without `verified` and a transfer without `retryable` are dropped, and
/// a file without `chat.enabled` is not read at all.
pub fn parse(bytes: &[u8], max_bytes: usize) -> Option<State> {
    if bytes.len() > max_bytes {
        return None;
    }
    let root: Value = serde_json::from_slice(bytes).ok()?;
    let devices = items(&root, "devices")
        .iter()
        .filter_map(|d| {
            Some(Device {
                fingerprint: text(d, "fingerprint").filter(|f| !f.is_empty())?,
                alias: text(d, "alias").filter(|a| !a.is_empty())?,
                device_type: text(d, "deviceType"),
                device_model: text(d, "deviceModel"),
                trust: text(d, "state")?,
                path: text(d, "path"),
                protocol: text(d, "protocol"),
            })
        })
        .filter(|d| d.trust != "deny")
        .collect();
    let incoming = items(&root, "incoming")
        .iter()
        .filter_map(|i| {
            Some(Incoming {
                id: text(i, "id")?,
                from: text(i, "from").unwrap_or_default(),
                file_count: number(i, "fileCount") as usize,
                total_bytes: number(i, "totalBytes") as u64,
                is_message: flag(i, "isMessage"),
                preview: text(i, "preview"),
                first_file: items(i, "files").first().and_then(|f| text(f, "name")),
                verified: i.get("verified").and_then(Value::as_bool)?,
            })
        })
        .collect();
    let transfers = items(&root, "transfers")
        .iter()
        .filter_map(|t| {
            Some(Transfer {
                id: text(t, "id")?,
                direction: text(t, "direction").unwrap_or_default(),
                peer: text(t, "peer").unwrap_or_default(),
                state: text(t, "state").unwrap_or_default(),
                total_bytes: number(t, "totalBytes") as u64,
                done_bytes: number(t, "doneBytes") as u64,
                files_total: number(t, "filesTotal") as usize,
                files_done: number(t, "filesDone") as usize,
                current: text(t, "current"),
                saved_to: text(t, "savedTo"),
                saved_files: strings(t, "savedFiles"),
                error: text(t, "error"),
                message: text(t, "message"),
                clipboard: flag(t, "clipboard"),
                retryable: t.get("retryable").and_then(Value::as_bool)?,
            })
        })
        .collect();
    let chat_links = root
        .pointer("/chat/links")
        .and_then(Value::as_array)
        .map(|links| {
            links
                .iter()
                .filter_map(|link| {
                    Some(ChatLink {
                        device: text(link, "device").filter(|d| !d.is_empty())?,
                        chats: number(link, "chats") as u64,
                        ok_ms: positive_ms(link, "lastOkMs"),
                        error: text(link, "error").is_some(),
                        error_ms: positive_ms(link, "lastErrorMs"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let chat = root.pointer("/chat/activity").and_then(|activity| {
        let sent_ms = number(activity, "sentMs") as u64;
        let received_ms = number(activity, "receivedMs") as u64;
        let at_ms = sent_ms.max(received_ms);
        let outcome = text(activity, "lastOutcome")?;
        (at_ms > 0).then_some(Chat {
            at_ms,
            sent: sent_ms >= received_ms,
            outcome,
        })
    });
    Some(State {
        running: flag(&root, "running"),
        error: text(&root, "error"),
        error_kind: text(&root, "errorKind"),
        local_network: text(&root, "localNetwork"),
        save_dir: text(&root, "saveDir"),
        devices,
        incoming,
        transfers,
        send_requests: root
            .get("sendRequests")
            .and_then(Value::as_object)
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
                    .collect()
            })
            .unwrap_or_default(),
        names_requests: root.get("sendRequests").is_some_and(Value::is_object),
        warnings: strings(&root, "warnings"),
        notice: root
            .get("notice")
            .and_then(|n| Some((number(n, "id") as u64, text(n, "text")?))),
        scanning: flag(&root, "scanning"),
        updated_at: number(&root, "updatedAt"),
        chat_enabled: root.pointer("/chat/enabled").and_then(Value::as_bool)?,
        chat_links,
        chat,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(model: &str, path: Option<&str>, protocol: Option<&str>) -> Device {
        Device {
            fingerprint: "f".into(),
            alias: "DESKTOP-OFFICE".into(),
            device_type: None,
            device_model: Some(model.into()),
            trust: "ask".into(),
            path: path.map(Into::into),
            protocol: protocol.map(Into::into),
        }
    }

    fn incoming(verified: bool, is_message: bool) -> Incoming {
        Incoming {
            id: "i".into(),
            from: "Phone".into(),
            file_count: 1,
            total_bytes: 2,
            is_message,
            preview: None,
            first_file: Some("a.txt".into()),
            verified,
        }
    }

    #[test]
    fn an_unconfirmed_senders_files_are_said_to_go_apart() {
        use IncomingNote::{File, SavesTo, SavesUnverified, Unconfirmed};
        let notes = |verified, message| incoming(verified, message).notes(Some("/home/u/In"));
        assert_eq!(
            notes(false, false),
            [File("a.txt".into()), Unconfirmed, SavesUnverified]
        );
        assert_eq!(notes(false, true), [Unconfirmed]);
        assert_eq!(
            notes(true, false),
            [File("a.txt".into()), SavesTo(Some("In".into()))]
        );
        assert_eq!(notes(true, true), []);
    }

    #[test]
    fn only_a_named_route_is_given_as_named() {
        let route = |path| device("macOS", path, None).named_route();
        assert_eq!(route(Some("relay")), Some(Route::Relay));
        assert_eq!(route(Some("direct")), Some(Route::Direct));
        assert_eq!(route(Some("nearby")), Some(Route::Nearby));
        assert_eq!(route(None), None);
        assert_eq!(route(Some("other")), None);
    }

    #[test]
    fn a_reachable_device_with_no_named_route_is_nearby() {
        let route = |path, protocol| device("macOS", path, protocol).route();
        assert_eq!(route(Some("relay"), Some("mesh")), Route::Relay);
        assert_eq!(route(Some("direct"), Some("mesh")), Route::Direct);
        assert_eq!(route(Some("other"), Some("mesh")), Route::Nearby);
        assert_eq!(route(None, None), Route::Nearby);
        assert_eq!(route(Some(""), Some("mesh")), Route::Offline);
    }

    #[test]
    fn a_state_without_chat_enabled_is_not_read() {
        assert!(parse(br#"{"chat":{}}"#, 1024).is_none());
        assert!(parse(br#"{"chat":{"enabled":false}}"#, 1024).is_some());
        assert!(parse(br#"{"chat":{"enabled":false}}"#, 4).is_none());
    }

    #[test]
    fn a_blocked_or_stateless_device_is_left_out() {
        let state = parse(
            br#"{"chat":{"enabled":true},"devices":[
                {"fingerprint":"a","alias":"A","state":"ask"},
                {"fingerprint":"b","alias":"B","state":"deny"},
                {"fingerprint":"c","alias":"C"}]}"#,
            1024,
        );
        let names: Vec<_> = state
            .into_iter()
            .flat_map(|s| s.devices)
            .map(|d| d.fingerprint)
            .collect();
        assert_eq!(names, ["a"]);
    }

    #[test]
    fn only_text_reaches_an_offline_computer_and_only_with_a_mailbox() {
        let offline = device("macOS", None, Some("mesh"));
        assert_eq!(offline.route(), Route::Offline);
        assert!(offline.takes_paste(true, true));
        assert!(!offline.takes_paste(true, false));
        assert!(!offline.takes_paste(false, true));
        assert!(device("macOS", Some("relay"), Some("mesh")).takes_paste(false, false));
    }
}

#[cfg(test)]
mod file_note_tests {
    use super::*;

    #[test]
    fn a_position_outranks_the_current_name_and_done_counts_one() {
        let mut transfer = Transfer {
            id: "1".into(),
            direction: "send".into(),
            peer: String::new(),
            state: "active".into(),
            total_bytes: 0,
            done_bytes: 0,
            files_total: 0,
            files_done: 0,
            current: Some(String::new()),
            saved_to: None,
            saved_files: Vec::new(),
            error: None,
            message: None,
            clipboard: false,
            retryable: false,
        };
        assert_eq!(transfer.file_note(), None);
        assert_eq!(transfer.done_file_count(), 1);
        transfer.current = Some("a.txt".into());
        assert_eq!(transfer.file_note(), Some(FileNote::Current("a.txt")));
        transfer.files_total = 3;
        assert_eq!(transfer.file_note(), Some(FileNote::Position(1, 3)));
        assert_eq!(transfer.done_file_count(), 3);
    }

    #[test]
    fn only_named_routes_are_read() {
        assert_eq!(Route::named("relay"), Some(Route::Relay));
        assert_eq!(Route::named("direct"), Some(Route::Direct));
        assert_eq!(Route::named("other"), None);
    }
}
