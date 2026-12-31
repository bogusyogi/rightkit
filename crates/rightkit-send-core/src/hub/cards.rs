//! Which card is up, for how long, and what each answer to it does.
//!
//! [`Model`] follows the service's state file and the user's actions and keeps one [`Prompt`]:
//! plain data naming what happened. The host turns it into words and pixels, and supplies its
//! settings, clipboard and received shelf through [`Host`].

use super::files::{self, Stamp};
use super::state::{Device, Incoming, Route, State, Transfer};
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A state older than this is treated as no service at all.
const FRESH_MS: f64 = 15_000.0;
const COMPLETE_SHOWN: Duration = Duration::from_secs(3);
const CHAT_SHOWN: Duration = Duration::from_secs(6);
/// How many devices the chooser shows at once.
pub const CHOOSE_ROWS: usize = 5;
/// How many texts waiting on their transfer are remembered.
const SENT_TEXTS: usize = 6;
const LAST_TEXT_CAP: usize = 64 * 1024;
const HELD_MS: f64 = 60_000.0;

pub trait Host: Send {
    /// The folder shared with the service.
    fn state_dir(&self) -> Option<PathBuf>;
    /// The state file was read from disk.
    fn state_read(&self, bytes: u64);
    /// A command file was written: wake the service.
    fn command_written(&self);
    /// Whether sent and received items are remembered.
    fn shelf_enabled(&self) -> bool;
    /// Records received files and returns the rows to show for them.
    fn shelve(&self, files: &[String], peer: &str) -> Vec<(String, String)>;
    fn shelve_text(&self, message: &str, peer: &str);
    /// Whether chat traffic lights the ring.
    fn chat_light(&self) -> bool;
    /// Whether text for an offline computer can wait for it.
    fn mailbox_set(&self) -> bool;
    /// The fingerprint a paste goes to; empty for none chosen.
    fn default_device(&self) -> String;
    fn write_text(&self, text: &str) -> bool;
    fn write_files(&self, paths: &[PathBuf]) -> bool;
    fn double_click(&self) -> Duration;
    fn info(&self, event: &str, fields: &[(&str, &str)]);
}

#[derive(Clone, Debug, PartialEq)]
pub enum Card {
    None,
    Incoming(String),
    Saved(Vec<String>),
    Message(String),
    Note,
    Choose,
    Sending,
}

/// What is being sent.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Summary {
    #[default]
    Text,
    File(String),
    Files(usize),
}

impl Summary {
    fn of(paths: &[PathBuf]) -> Self {
        match paths {
            [] => Self::Text,
            [one] => Self::File(
                one.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ),
            many => Self::Files(many.len()),
        }
    }
}

/// What is waiting for a device to be chosen.
#[derive(Clone, Debug, PartialEq)]
pub enum Waiting {
    Items(Summary),
    ClipboardText,
    ClipboardImage,
    ClipboardFile,
    ClipboardFiles(usize),
}

/// The kind of thing a paste is sending.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PasteKind {
    Text,
    Image,
    Files(usize),
}

/// What to say once a quick paste has arrived.
#[derive(Clone, Debug, PartialEq)]
pub struct Quick {
    /// The device is the paste default.
    pub default: bool,
    /// The device's path when the paste was made.
    pub path: Option<String>,
    pub kind: PasteKind,
}

impl Quick {
    /// The route the paste was made over; `None` when the service named none.
    pub fn route(&self) -> Option<Route> {
        self.path.as_deref().and_then(Route::named)
    }
}

/// The clipboard as a paste reads it.
pub enum Paste {
    Files(Vec<PathBuf>),
    Image(PathBuf),
    Text(String),
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    /// Something from the shelf or a message went to the clipboard.
    Copied {
        what: String,
    },
    CopyFailed {
        what: String,
    },
    /// A peer's clipboard text is now this computer's.
    ClipboardReceived {
        peer: String,
        line: String,
    },
    ClipboardReceiveFailed {
        peer: String,
    },
    Sent {
        peer: String,
        files: usize,
    },
    QuickSent {
        peer: String,
        quick: Quick,
    },
    Declined {
        peer: String,
    },
    Failed {
        sending: bool,
        error: String,
    },
    /// The service's own notice that something was not sent.
    Notice {
        text: String,
    },
    ServiceError {
        port_in_use: bool,
        error: String,
    },
    /// A send is held until the service is running.
    Starting,
    Down {
        error: Option<String>,
    },
    EmptyClipboard,
}

impl Note {
    pub fn is_problem(&self) -> bool {
        !matches!(
            self,
            Self::Copied { .. }
                | Self::ClipboardReceived { .. }
                | Self::Sent { .. }
                | Self::QuickSent { .. }
                | Self::Starting
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choose {
    pub devices: Vec<Device>,
    /// Devices scrolled off above and below.
    pub above: usize,
    pub below: usize,
    pub none_found: bool,
    pub waiting: Option<Waiting>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Prompt {
    Incoming {
        request: Incoming,
        save_dir: Option<String>,
        /// The "do not ask again" box is ticked.
        always: bool,
    },
    Note {
        note: Note,
        /// Offers Retry and Close.
        retry: bool,
    },
    /// A peer's clipboard files are now this computer's.
    Copied {
        peer: String,
        files: Vec<String>,
        shelf: Vec<(String, String)>,
    },
    Saved {
        peer: String,
        files: Vec<String>,
        /// The folder they were saved in, when the service named one.
        folder: Option<String>,
        shelf: Vec<(String, String)>,
    },
    Message {
        peer: String,
        message: String,
    },
    Choose(Choose),
    Sending {
        peer: Device,
        summary: Summary,
        transfer: Option<Box<Transfer>>,
    },
}

/// An answer to the card on show.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    SendTo(String),
    Refresh,
    ToggleAlways,
    Accept,
    Decline,
    Retry,
    Cancel,
    Close,
    Show,
    OpenFile(String),
    CopyFile { path: String, what: String },
    CopyText(String),
    Copy,
    OpenLink,
}

/// What the status ring shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ring {
    Complete,
    Transfer {
        waiting: bool,
        fraction: f32,
    },
    /// A chat message passed; `held` when it has not been delivered yet.
    Chat {
        held: bool,
    },
    Off,
    Idle {
        problem: bool,
    },
    Starting,
}

/// The word under the status ring.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RingWord {
    Done,
    Waiting,
    /// How far a transfer is, from 0 to 1.
    Part(f32),
    Chat,
    Off,
    Idle,
    Starting,
}

/// How a status ring draws what it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RingFace {
    /// How much of the ring is lit; `None` leaves it dark.
    pub fraction: Option<f32>,
    pub active: bool,
    pub problem: bool,
    pub complete: bool,
    pub held: bool,
    pub word: RingWord,
}

impl Ring {
    pub fn face(self) -> RingFace {
        let lit = |fraction, word, complete, held| RingFace {
            fraction: Some(fraction),
            active: true,
            problem: false,
            complete,
            held,
            word,
        };
        let dark = |word, problem| RingFace {
            fraction: None,
            active: false,
            problem,
            complete: false,
            held: false,
            word,
        };
        match self {
            Ring::Complete => lit(1.0, RingWord::Done, true, false),
            Ring::Transfer { waiting, fraction } => {
                let word = if waiting {
                    RingWord::Waiting
                } else {
                    RingWord::Part(fraction)
                };
                lit(fraction, word, false, false)
            }
            Ring::Chat { held } => lit(1.0, RingWord::Chat, !held, held),
            Ring::Off => dark(RingWord::Off, false),
            Ring::Idle { problem } => dark(RingWord::Idle, problem),
            Ring::Starting => dark(RingWord::Starting, false),
        }
    }
}

/// The pills of a card with answers, and what its close button does: where one of the answers
/// is `decline`, closing declines; a listed `close` is the close button itself, not a pill.
pub fn close_policy<A: Clone + PartialEq>(
    buttons: &[(String, A)],
    decline: A,
    close: A,
) -> (Vec<&(String, A)>, A) {
    let pills = buttons.iter().filter(|(_, a)| *a != close).collect();
    let closes = if buttons.iter().any(|(_, a)| *a == decline) {
        decline
    } else {
        close
    };
    (pills, closes)
}

/// A device as a paste offers it.
pub struct PasteTarget {
    pub device: Device,
    pub enabled: bool,
    pub default: bool,
}

impl PasteTarget {
    /// Whether to mark it as the default: an offline one shows its route instead.
    pub fn marked_default(&self) -> bool {
        self.default && !self.device.is_offline()
    }
}

/// What a panel says about the service when no transfer is running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Off,
    Starting,
    Error(String),
}

struct Pending {
    paths: Vec<PathBuf>,
    text: Option<String>,
    clipboard: bool,
    held: bool,
}

/// Files, text, whether it is the clipboard, when, and the device the person named.
type HeldSend = (Vec<PathBuf>, Option<String>, bool, f64, Option<String>);

pub struct Model<H: Host> {
    pub host: H,
    pub enabled: bool,
    pub hovering: bool,
    state: Option<State>,
    stamp: Stamp,
    primed: bool,
    seen_finished: HashSet<String>,
    last_notice: u64,
    last_error: Option<String>,
    card: Card,
    prompt: Option<Prompt>,
    expiry: Option<(Instant, Card, f32)>,
    card_hovered: bool,
    card_plain: bool,
    complete_until: Option<Instant>,
    chat_until: Option<(Instant, bool)>,
    last_chat_ms: u64,
    pending: VecDeque<Pending>,
    held: Vec<HeldSend>,
    releasing: bool,
    unsent: usize,
    last_choose: Option<Prompt>,
    choose_scroll: usize,
    send_peer: Option<Device>,
    sent_text: Vec<(String, String, Instant)>,
    send_summary: Summary,
    send_baseline: HashSet<String>,
    retry_id: Option<String>,
    send_transfer: Option<String>,
    /// The request this card's send was written with.
    send_request: Option<String>,
    send_finished: bool,
    quick: Option<Quick>,
    file_click: Option<(String, Instant)>,
}

/// The message as a web link that may be opened: http or https, one token, at most 2048 bytes.
pub fn link_in(message: &str) -> Option<String> {
    let trimmed = message.trim();
    let lower = trimmed.to_ascii_lowercase();
    let web = lower.starts_with("http://") || lower.starts_with("https://");
    (web && trimmed.len() <= 2048
        && !trimmed
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '"'))
    .then(|| trimmed.to_string())
}

/// The first line of a text, looking no further than 64 KiB.
pub fn first_line(text: &str) -> String {
    text[..text.floor_char_boundary(LAST_TEXT_CAP)]
        .lines()
        .next()
        .unwrap_or_default()
        .to_string()
}

fn wall_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

fn next_request() -> String {
    format!(
        "notch-{}-{}-{}",
        std::process::id(),
        wall_ms() as u64,
        files::next_sequence()
    )
}

fn command(value: serde_json::Value) -> String {
    value.to_string()
}

impl<H: Host> Model<H> {
    pub fn new(host: H) -> Self {
        Self {
            host,
            enabled: true,
            hovering: false,
            state: None,
            stamp: None,
            primed: false,
            seen_finished: HashSet::new(),
            last_notice: 0,
            last_error: None,
            card: Card::None,
            prompt: None,
            expiry: None,
            card_hovered: false,
            card_plain: false,
            complete_until: None,
            chat_until: None,
            last_chat_ms: 0,
            pending: VecDeque::new(),
            held: Vec::new(),
            releasing: false,
            unsent: 0,
            last_choose: None,
            choose_scroll: 0,
            send_peer: None,
            sent_text: Vec::new(),
            send_summary: Summary::Text,
            send_baseline: HashSet::new(),
            retry_id: None,
            send_transfer: None,
            send_request: None,
            send_finished: false,
            quick: None,
            file_click: None,
        }
    }

    pub fn card(&self) -> &Card {
        &self.card
    }

    pub fn prompt(&self) -> Option<&Prompt> {
        self.prompt.as_ref()
    }

    pub fn stamp(&self) -> Stamp {
        self.stamp
    }

    /// The service's state, while it is recent.
    pub fn fresh(&self) -> Option<&State> {
        self.state
            .as_ref()
            .filter(|s| wall_ms() - s.updated_at < FRESH_MS)
    }

    pub fn devices(&self) -> Vec<Device> {
        self.fresh().map(|s| s.devices.clone()).unwrap_or_default()
    }

    fn target(&self) -> Option<Device> {
        let list = self.devices();
        (list.len() == 1).then(|| list[0].clone())
    }

    fn write(&self, body: &str) {
        let Some(dir) = self.host.state_dir() else {
            return;
        };
        if files::write_command(&dir, body) {
            self.host.command_written();
        }
    }

    pub fn read_state(&mut self, force: bool) {
        let fetched = self
            .host
            .state_dir()
            .and_then(|dir| files::fetch(&dir, self.stamp, force));
        self.apply(fetched);
    }

    pub fn apply(&mut self, fetched: Option<files::Fetched>) {
        let Some(fetched) = fetched else {
            return;
        };
        self.host.state_read(fetched.bytes);
        self.stamp = fetched.stamp;
        let Some(state) = fetched.state else {
            return;
        };
        let host = &self.host;
        self.sent_text.retain(|(request, text, at)| {
            if at.elapsed() > Duration::from_secs(120) || !host.shelf_enabled() {
                return false;
            }
            let Some(id) = state.send_requests.get(request) else {
                return true;
            };
            let Some(t) = state
                .transfers
                .iter()
                .find(|t| t.direction == "send" && &t.id == id)
            else {
                return true;
            };
            if t.state == "done" {
                host.shelve_text(text, &t.peer);
            }
            t.is_open()
        });
        self.state = Some(state.clone());
        self.process(&state);
        self.release_held();
    }

    fn release_held(&mut self) {
        let running = self.fresh().is_some_and(|s| s.running);
        let now = wall_ms();
        for send in std::mem::take(&mut self.held) {
            let (files, _, _, at, _) = &send;
            if now - at >= HELD_MS || !files.iter().all(|p| p.exists()) {
                self.unsent += 1;
            } else if !running {
                self.held.push(send);
            } else {
                let (files, text, clipboard, _, named) = send;
                let device = named
                    .as_deref()
                    .and_then(|id| self.named_for_paste(id, text.is_some()));
                self.releasing = true;
                self.send_via(files, text, clipboard, named, device);
                self.releasing = false;
            }
        }
        self.report_unsent();
    }

    fn report_unsent(&mut self) {
        let starting = matches!(
            self.prompt,
            Some(Prompt::Note {
                note: Note::Starting,
                ..
            })
        );
        if self.unsent == 0 || !(starting || self.card == Card::None) {
            return;
        }
        self.show_note(self.unsent_note());
    }

    fn unsent_note(&self) -> Note {
        let error = match self.unsent {
            1 => "A waiting send was not sent. Send it again.".to_string(),
            n => format!("{n} waiting sends were not sent. Send them again."),
        };
        Note::Failed {
            sending: true,
            error,
        }
    }

    fn show(&mut self, prompt: Prompt, card: Card) {
        self.card_plain = false;
        self.card = card;
        self.prompt = Some(prompt);
    }

    fn end_send(&mut self) {
        self.send_peer = None;
        self.send_request = None;
        self.send_transfer = None;
        self.send_finished = false;
    }

    fn clear_card(&mut self) {
        self.expiry = None;
        self.card_hovered = false;
        if self.card == Card::None {
            return;
        }
        if matches!(&self.prompt, Some(Prompt::Note { note, .. }) if *note == self.unsent_note()) {
            self.unsent = 0;
        }
        if self.card == Card::Choose {
            self.last_choose = None;
            self.choose_scroll = 0;
        }
        if self.card == Card::Sending && (self.send_finished || self.send_transfer.is_none()) {
            self.end_send();
        }
        self.card = Card::None;
        self.prompt = None;
    }

    fn schedule_expiry(&mut self, seconds: f32) {
        self.expiry = Some((
            Instant::now() + Duration::from_secs_f32(seconds),
            self.card.clone(),
            seconds,
        ));
    }

    /// The fraction of the card's time that is left.
    pub fn life(&self) -> Option<f32> {
        let (deadline, card, seconds) = self.expiry.as_ref()?;
        if *card != self.card || *seconds <= 0.0 {
            return None;
        }
        let left = deadline
            .saturating_duration_since(Instant::now())
            .as_secs_f32();
        Some((left / seconds).clamp(0.0, 1.0))
    }

    fn show_note(&mut self, note: Note) {
        let seconds = if note.is_problem() { 8.0 } else { 4.0 };
        self.show_note_for(note, seconds);
    }

    fn show_note_for(&mut self, note: Note, seconds: f32) {
        let plain = !note.is_problem();
        self.show(Prompt::Note { note, retry: false }, Card::Note);
        self.card_plain = plain;
        self.schedule_expiry(seconds);
    }

    fn show_copied(&mut self, copied: bool, what: String) {
        if copied {
            self.show_note_for(Note::Copied { what }, 2.5);
        } else {
            self.host.info("received_copy_failed", &[]);
            self.show_note(Note::CopyFailed { what });
        }
    }

    fn mark_complete(&mut self) {
        self.complete_until = Some(Instant::now() + COMPLETE_SHOWN);
    }

    /// Ends whatever has run out.
    pub fn tick(&mut self) {
        if let Some((deadline, card, _)) = self.expiry.clone()
            && Instant::now() >= deadline
        {
            self.expiry = None;
            if self.card == card && (!self.card_hovered || self.card_plain) {
                if card == Card::Choose {
                    self.unsent += self.pending.drain(..).filter(|p| p.held).count();
                }
                self.clear_card();
            }
        }
        if self
            .complete_until
            .is_some_and(|until| Instant::now() >= until)
        {
            self.complete_until = None;
        }
        if self
            .chat_until
            .is_some_and(|(until, _)| Instant::now() >= until)
        {
            self.chat_until = None;
        }
        self.release_held();
        if self.card == Card::None && !self.pending.is_empty() {
            self.show_choose();
        }
    }

    pub fn popup_hover(&mut self, on: bool) {
        self.card_hovered = on;
        match self.card.clone() {
            Card::Note if self.card_plain => {}
            Card::Saved(_) | Card::Note => {
                self.expiry = None;
                if !on {
                    self.schedule_expiry(3.0);
                }
            }
            Card::Choose => {
                self.expiry = None;
                if !on {
                    self.schedule_expiry(30.0);
                }
            }
            Card::Sending => {
                if on {
                    self.expiry = None;
                } else {
                    self.schedule_expiry(2.0);
                }
            }
            _ => {}
        }
    }

    /// Whether something is moving, so the host should look again soon.
    pub fn busy(&self) -> bool {
        self.card != Card::None
            || self.expiry.is_some()
            || self.hovering
            || self.card_hovered
            || self.complete_until.is_some()
            || self.chat_until.is_some()
            || self.send_transfer.is_some()
            || !self.held.is_empty()
            || !self.pending.is_empty()
            || self.unsent > 0
            || self
                .state
                .as_ref()
                .is_some_and(|s| s.transfers.iter().any(Transfer::is_open))
    }

    /// Sharing is on and no service is answering.
    pub fn service_wanted(&self) -> bool {
        self.enabled && self.fresh().is_none()
    }

    /// The card on show is a passing confirmation of something received.
    pub fn is_toast(&self) -> bool {
        match (&self.card, &self.prompt) {
            (Card::Saved(_), Some(_)) => true,
            (Card::Note, Some(Prompt::Note { note, .. })) => matches!(
                note,
                Note::ClipboardReceived { .. } | Note::ClipboardReceiveFailed { .. }
            ),
            _ => false,
        }
    }

    fn note_chat(&mut self, new: &State) {
        let Some(chat) = new.chat.as_ref().filter(|c| c.at_ms != self.last_chat_ms) else {
            return;
        };
        self.last_chat_ms = chat.at_ms;
        if !self.host.chat_light() {
            return;
        }
        let held = match (chat.sent, chat.outcome.as_str()) {
            (false, _) | (true, "" | "delivered" | "queued") => false,
            (true, "held" | "sent") => true,
            _ => return,
        };
        let age = Duration::from_millis((wall_ms() as u64).saturating_sub(chat.at_ms));
        if let Some(left) = CHAT_SHOWN.checked_sub(age) {
            self.chat_until = Some((Instant::now() + left, held));
        }
    }

    fn process(&mut self, new: &State) {
        self.note_chat(new);
        if !self.primed {
            self.primed = true;
            for transfer in new
                .transfers
                .iter()
                .filter(|t| !t.is_open() && !t.is_queued())
            {
                self.seen_finished.insert(transfer.id.clone());
            }
            self.last_notice = new.notice.as_ref().map_or(0, |n| n.0);
        }
        if self.card == Card::Choose {
            self.refresh_choose_card();
        }
        if self.send_peer.is_some() {
            self.update_sending(new);
        }
        if let Card::Incoming(id) = &self.card
            && !new.incoming.iter().any(|i| &i.id == id)
        {
            self.clear_card();
        }
        if let Some(request) = new.incoming.first() {
            if self.card != Card::Incoming(request.id.clone()) {
                self.show_incoming(request, new.save_dir.as_deref());
            }
            return;
        }
        for transfer in new
            .transfers
            .iter()
            .filter(|t| !t.is_open() && !t.is_queued())
        {
            if self.seen_finished.insert(transfer.id.clone()) {
                self.announce(transfer, new.save_dir.as_deref());
            }
        }
        if let Some((id, text)) = &new.notice
            && *id > self.last_notice
        {
            self.last_notice = *id;
            self.show_note(Note::Notice { text: text.clone() });
        }
        match (&new.error, &self.last_error) {
            (Some(error), last) if last.as_ref() != Some(error) => {
                self.last_error = Some(error.clone());
                if self.enabled {
                    self.show_note(Note::ServiceError {
                        port_in_use: new.error_kind.as_deref() == Some("port_in_use"),
                        error: error.clone(),
                    });
                    self.schedule_expiry(12.0);
                }
            }
            (None, Some(_)) => self.last_error = None,
            _ => {}
        }
    }

    fn show_incoming(&mut self, request: &Incoming, save_dir: Option<&str>) {
        self.expiry = None;
        let prompt = Prompt::Incoming {
            request: request.clone(),
            save_dir: save_dir.map(str::to_string),
            always: false,
        };
        self.show(prompt, Card::Incoming(request.id.clone()));
    }

    fn shelve(&self, files: &[String], peer: &str) -> Vec<(String, String)> {
        if files.is_empty() || !self.host.shelf_enabled() {
            return Vec::new();
        }
        self.host.shelve(files, peer)
    }

    fn shelve_text(&self, message: &str, peer: &str) {
        if self.host.shelf_enabled() {
            self.host.shelve_text(message, peer);
        }
    }

    fn announce(&mut self, transfer: &Transfer, save_dir: Option<&str>) {
        let peer = transfer.peer.clone();
        match (transfer.direction.as_str(), transfer.state.as_str()) {
            ("receive", "done") if transfer.clipboard => {
                let files = transfer.saved_files.clone();
                let copied = match transfer.message.as_deref() {
                    Some(message) => {
                        self.shelve_text(message, &peer);
                        self.host.write_text(message)
                    }
                    None => {
                        let paths: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
                        !paths.is_empty() && self.host.write_files(&paths)
                    }
                };
                if !copied {
                    self.show_note(Note::ClipboardReceiveFailed { peer });
                    return;
                }
                self.mark_complete();
                if let Some(message) = transfer.message.as_deref() {
                    let line = first_line(message);
                    self.show_note_for(Note::ClipboardReceived { peer, line }, 2.5);
                } else {
                    let shelf = self.shelve(&files, &peer);
                    let prompt = Prompt::Copied {
                        peer,
                        files: files.clone(),
                        shelf,
                    };
                    self.show(prompt, Card::Saved(files));
                    self.schedule_expiry(4.0);
                }
            }
            ("receive", "done") if transfer.message.is_some() => {
                let message = transfer.message.clone().unwrap_or_default();
                self.shelve_text(&message, &peer);
                let prompt = Prompt::Message {
                    peer,
                    message: message.clone(),
                };
                self.show(prompt, Card::Message(message));
            }
            ("receive", "done") => {
                let files = transfer.saved_files.clone();
                let shelf = self.shelve(&files, &peer);
                let prompt = Prompt::Saved {
                    peer,
                    files: files.clone(),
                    folder: transfer
                        .saved_to
                        .as_deref()
                        .or(save_dir)
                        .map(str::to_string),
                    shelf,
                };
                self.show(prompt, Card::Saved(files));
                self.schedule_expiry(6.0);
            }
            ("send", "done") => {
                let files = transfer.done_file_count();
                self.mark_complete();
                self.show_note_for(Note::Sent { peer, files }, 2.5);
            }
            (_, "declined") => self.show_note(Note::Declined { peer }),
            (_, "failed") => {
                let sending = transfer.direction == "send";
                self.show_note(Note::Failed {
                    sending,
                    error: transfer.error.clone().unwrap_or_default(),
                });
                if sending && transfer.retryable {
                    self.retry_id = Some(transfer.id.clone());
                    if let Some(Prompt::Note { retry, .. }) = self.prompt.as_mut() {
                        *retry = true;
                    }
                }
            }
            _ => {}
        }
    }

    /// Sends files or text to the only device, or asks which.
    pub fn send(&mut self, paths: Vec<PathBuf>, text: Option<String>, clipboard: bool) {
        self.quick = None;
        self.send_via(paths, text, clipboard, None, None);
    }

    fn named_for_paste(&self, id: &str, text: bool) -> Option<Device> {
        self.devices()
            .into_iter()
            .find(|d| d.fingerprint == id)
            .filter(|d| d.takes_paste(text, self.host.mailbox_set()))
    }

    fn default_for_paste(&self, text: bool) -> Option<Device> {
        let id = self.host.default_device();
        let list = self.devices();
        let pick = if id.is_empty() {
            let mut desks: Vec<Device> = list.into_iter().filter(Device::is_desktop_peer).collect();
            if desks.len() == 1 { desks.pop() } else { None }
        } else {
            list.into_iter().find(|d| d.fingerprint == id)
        };
        pick.filter(|d| d.takes_paste(text, self.host.mailbox_set()))
    }

    /// The chosen default, or the only paired computer when none is chosen.
    pub fn is_paste_default(&self, device: &Device) -> bool {
        let id = self.host.default_device();
        if !id.is_empty() {
            return device.fingerprint == id;
        }
        let desks: Vec<Device> = self
            .devices()
            .into_iter()
            .filter(Device::is_desktop_peer)
            .collect();
        desks.len() == 1 && desks[0].fingerprint == device.fingerprint
    }

    /// The devices a paste offers, the default first. `offered` is `None` for an empty
    /// clipboard, else whether it holds only text.
    pub fn paste_targets(&self, offered: Option<bool>) -> Vec<PasteTarget> {
        let mut devices = self.devices();
        devices.sort_by_key(|d| !self.is_paste_default(d));
        devices
            .into_iter()
            .map(|device| PasteTarget {
                enabled: offered
                    .is_some_and(|text| device.takes_paste(text, self.host.mailbox_set())),
                default: self.is_paste_default(&device),
                device,
            })
            .collect()
    }

    fn send_via(
        &mut self,
        paths: Vec<PathBuf>,
        text: Option<String>,
        clipboard: bool,
        named: Option<String>,
        explicit: Option<Device>,
    ) {
        let files: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists()).collect();
        if files.is_empty() && text.as_deref().unwrap_or("").is_empty() {
            return;
        }
        if !self.fresh().is_some_and(|s| s.running) {
            let error = self.state.as_ref().and_then(|s| s.error.clone());
            if error.is_none() {
                self.held.push((files, text, clipboard, wall_ms(), named));
                self.show_note(Note::Starting);
                return;
            }
            self.show_note(Note::Down { error });
            return;
        }
        // A named device that cannot be reached is asked about, never swapped for another.
        match explicit.or_else(|| self.target().filter(|_| named.is_none())) {
            Some(device) => self.deliver(files, text, clipboard, &device),
            None => {
                if !self.releasing {
                    self.pending.retain(|p| p.held);
                }
                let held = self.releasing || !self.pending.is_empty();
                self.pending.push_back(Pending {
                    paths: files,
                    text,
                    clipboard,
                    held,
                });
                if !(self.releasing && matches!(self.card, Card::Incoming(_))) {
                    self.show_choose();
                }
            }
        }
    }

    fn deliver(
        &mut self,
        paths: Vec<PathBuf>,
        text: Option<String>,
        clipboard: bool,
        device: &Device,
    ) {
        let file_names: Vec<_> = paths.iter().map(|path| path.to_string_lossy()).collect();
        let mut body = serde_json::json!({
            "command": "send",
            "to": device.fingerprint,
            "paths": file_names,
        });
        let request = next_request();
        body["requestId"] = request.clone().into();
        if let Some(text) = text.as_deref().filter(|text| !text.is_empty()) {
            body["text"] = text.into();
            if self.host.shelf_enabled() {
                if self.sent_text.len() >= SENT_TEXTS {
                    self.sent_text.remove(0);
                }
                let end = text.floor_char_boundary(LAST_TEXT_CAP + 4);
                self.sent_text
                    .push((request.clone(), text[..end].to_owned(), Instant::now()));
            }
        }
        if clipboard {
            body["clipboard"] = true.into();
        }
        self.write(&command(body));
        self.begin_sending(device, &paths, request);
    }

    fn begin_sending(&mut self, device: &Device, paths: &[PathBuf], request: String) {
        if matches!(self.card, Card::Incoming(_)) {
            return;
        }
        self.send_peer = Some(device.clone());
        self.send_summary = Summary::of(paths);
        self.await_transfer(device.clone(), request);
    }

    /// Shows the waiting card and watches for the transfer `request` becomes, or, with an older
    /// service that names no requests, for the next transfer to appear.
    fn await_transfer(&mut self, peer: Device, request: String) {
        self.send_request = Some(request);
        self.send_baseline = self
            .state
            .as_ref()
            .map(|s| s.transfers.iter().map(|t| t.id.clone()).collect())
            .unwrap_or_default();
        self.send_transfer = None;
        self.send_finished = false;
        self.expiry = None;
        let prompt = self.sending_prompt(None, &peer);
        self.show(prompt, Card::Sending);
        self.schedule_expiry(20.0);
    }

    fn sending_prompt(&self, transfer: Option<&Transfer>, peer: &Device) -> Prompt {
        Prompt::Sending {
            peer: peer.clone(),
            summary: self.send_summary.clone(),
            transfer: transfer.cloned().map(Box::new),
        }
    }

    fn update_sending(&mut self, new: &State) {
        let Some(peer) = self.send_peer.clone() else {
            return;
        };
        let request = self.send_request.as_ref().filter(|_| new.names_requests);
        if let Some(request) = request {
            // The service may move a request to another transfer, when it changes route.
            let named = new.send_requests.get(request);
            if named.is_some() && named != self.send_transfer.as_ref() {
                self.send_transfer = named.cloned();
                self.send_finished = false;
                self.expiry = None;
            }
        } else if self.send_transfer.is_none() {
            let started = new
                .transfers
                .iter()
                .rev()
                .find(|t| t.direction == "send" && !self.send_baseline.contains(&t.id));
            let Some(started) = started else { return };
            self.send_transfer = Some(started.id.clone());
            self.expiry = None;
        }
        let Some(transfer) = new
            .transfers
            .iter()
            .find(|t| Some(&t.id) == self.send_transfer.as_ref())
        else {
            return;
        };
        let shown = self.card == Card::Sending;
        match transfer.state.as_str() {
            "cancelled" => {
                self.seen_finished.insert(transfer.id.clone());
                if shown {
                    self.clear_card();
                }
                self.end_send();
            }
            "done" | "declined" | "failed" => {
                self.seen_finished.insert(transfer.id.clone());
                self.send_finished = true;
                if transfer.state == "done" {
                    if shown {
                        self.clear_card();
                    }
                    self.end_send();
                    self.mark_complete();
                    if let Some(quick) = self.quick.take() {
                        let note = Note::QuickSent {
                            peer: peer.alias.clone(),
                            quick,
                        };
                        self.show_note_for(note, 2.5);
                    }
                } else {
                    self.settle_sending(transfer, &peer, shown);
                }
            }
            "queued" if self.send_finished => {}
            "queued" => {
                self.send_finished = true;
                self.settle_sending(transfer, &peer, shown);
            }
            _ if shown => self.prompt = Some(self.sending_prompt(Some(transfer), &peer)),
            _ => {}
        }
    }

    /// Leaves a send's last word on screen, if the screen is free for it.
    fn settle_sending(&mut self, transfer: &Transfer, peer: &Device, shown: bool) {
        self.quick = None;
        if shown || self.card == Card::None {
            let prompt = self.sending_prompt(Some(transfer), peer);
            self.show(prompt, Card::Sending);
            if !self.card_hovered {
                self.schedule_expiry(6.0);
            }
        } else {
            self.seen_finished.remove(&transfer.id);
            self.end_send();
        }
    }

    fn waiting(pending: &Pending) -> Waiting {
        if !pending.clipboard {
            return Waiting::Items(Summary::of(&pending.paths));
        }
        match pending.paths.as_slice() {
            [] => Waiting::ClipboardText,
            [one] if files::is_image_path(one) => Waiting::ClipboardImage,
            [_] => Waiting::ClipboardFile,
            many => Waiting::ClipboardFiles(many.len()),
        }
    }

    fn choose_prompt(&self) -> Prompt {
        let list = self.devices();
        let first = self
            .choose_scroll
            .min(list.len().saturating_sub(CHOOSE_ROWS));
        let shown = list.len().min(first + CHOOSE_ROWS);
        Prompt::Choose(Choose {
            devices: list[first..shown].to_vec(),
            above: first,
            below: list.len() - shown,
            none_found: list.is_empty(),
            waiting: self.pending.front().map(Self::waiting),
        })
    }

    fn show_choose(&mut self) {
        self.choose_scroll = 0;
        let prompt = self.choose_prompt();
        self.last_choose = Some(prompt.clone());
        self.show(prompt, Card::Choose);
        self.schedule_expiry(30.0);
        if self.fresh().is_none_or(|s| s.devices.is_empty()) {
            self.write("{\"command\":\"refresh\"}");
        }
    }

    fn refresh_choose_card(&mut self) {
        let prompt = self.choose_prompt();
        if self.last_choose.as_ref() != Some(&prompt) {
            self.last_choose = Some(prompt.clone());
            self.prompt = Some(prompt);
        }
    }

    /// Scrolls the chooser. `None` when it is not up, else whether it moved.
    pub fn scroll_choose(&mut self, steps: i32) -> Option<bool> {
        if self.card != Card::Choose {
            return None;
        }
        let most = self.devices().len().saturating_sub(CHOOSE_ROWS);
        let before = self.choose_scroll.min(most);
        let after = before.saturating_add_signed(steps as isize).min(most);
        self.choose_scroll = after;
        self.refresh_choose_card();
        Some(after != before)
    }

    pub fn perform(&mut self, action: Command) {
        match action {
            Command::SendTo(fingerprint) => self.send_to(&fingerprint),
            Command::Refresh => self.write("{\"command\":\"refresh\"}"),
            Command::ToggleAlways => {
                if matches!(self.card, Card::Incoming(_))
                    && let Some(Prompt::Incoming { always, .. }) = self.prompt.as_mut()
                {
                    *always = !*always;
                }
            }
            Command::Accept => self.answer(true),
            Command::Decline => self.answer(false),
            Command::Retry => self.retry(),
            Command::Cancel => {
                if self.card == Card::Sending {
                    let open = self.send_transfer.clone().filter(|id| {
                        self.fresh()
                            .is_some_and(|s| s.transfers.iter().any(|t| &t.id == id && t.is_open()))
                    });
                    if let Some(id) = open {
                        self.write(&command(serde_json::json!({"command": "cancel", "id": id})));
                    }
                }
            }
            Command::Close => {
                let choosing = self.card == Card::Choose;
                if choosing {
                    self.pending.pop_front();
                }
                self.clear_card();
                if choosing && !self.pending.is_empty() {
                    self.show_choose();
                }
            }
            Command::Show => {
                if let Card::Saved(files) = self.card.clone()
                    && let Err(error) = files::reveal_received(&files)
                {
                    self.host
                        .info("reveal_failed", &[("reason", error.to_string().as_str())]);
                }
                self.clear_card();
            }
            Command::OpenFile(path) => self.click_file(path),
            Command::CopyFile { path, what } => {
                let file = PathBuf::from(&path);
                let copied = file.is_file() && self.host.write_files(&[file]);
                self.show_copied(copied, what);
            }
            Command::CopyText(text) => {
                let copied = self.host.write_text(&text);
                self.show_copied(copied, first_line(&text));
            }
            Command::Copy => {
                if let Card::Message(message) = self.card.clone() {
                    let copied = self.host.write_text(&message);
                    self.show_copied(copied, first_line(&message));
                } else {
                    self.clear_card();
                }
            }
            Command::OpenLink => {
                if let Card::Message(message) = self.card.clone()
                    && let Some(url) = link_in(&message)
                    && let Err(error) = rightkit_child_process::open_url(&url)
                {
                    self.host.info(
                        "open_link_failed",
                        &[("reason", error.to_string().as_str())],
                    );
                }
                self.clear_card();
            }
        }
    }

    /// Accepts or declines the request on show. Only an accept can carry "always".
    fn answer(&mut self, accept: bool) {
        let Card::Incoming(id) = self.card.clone() else {
            return;
        };
        let always = accept && matches!(self.prompt, Some(Prompt::Incoming { always: true, .. }));
        let verb = if accept { "accept" } else { "decline" };
        let mut body = serde_json::json!({"command": verb, "id": id});
        if always {
            body["always"] = true.into();
        }
        self.write(&command(body));
        self.clear_card();
    }

    fn retry(&mut self) {
        if self.card == Card::Sending {
            if let (Some(id), Some(peer)) = (self.send_transfer.clone(), self.send_peer.clone()) {
                let request = self.write_retry(&id);
                self.await_transfer(peer, request);
            }
        } else if let Some(id) = self.retry_id.take() {
            self.write_retry(&id);
            self.clear_card();
        }
    }

    /// Writes a retry under a new request id and returns that id.
    fn write_retry(&self, id: &str) -> String {
        let request = next_request();
        self.write(&command(
            serde_json::json!({"command": "retry", "id": id, "requestId": request}),
        ));
        request
    }

    /// Opens a received file on the second click within the double-click time.
    fn click_file(&mut self, path: String) {
        let now = Instant::now();
        let window = self.host.double_click();
        let double = self
            .file_click
            .take()
            .is_some_and(|(last, at)| last == path && now.duration_since(at) < window);
        if !double {
            self.file_click = Some((path, now));
        } else if let Err(error) = files::open_received(&path) {
            self.host.info(
                "open_received_failed",
                &[("reason", error.to_string().as_str())],
            );
        }
    }

    fn send_to(&mut self, fingerprint: &str) {
        let device = self
            .devices()
            .into_iter()
            .find(|d| d.fingerprint == fingerprint);
        if let Some(device) = device
            && let Some(waiting) = self.pending.pop_front()
        {
            self.deliver(waiting.paths, waiting.text, waiting.clipboard, &device);
        }
    }

    /// Sends the clipboard to the named device, or with none named the default; else asks.
    pub fn paste(&mut self, to: Option<&str>, clip: Paste) {
        let is_text = matches!(clip, Paste::Text(_));
        let device = match to {
            Some(id) => self.named_for_paste(id, is_text),
            None => self.default_for_paste(is_text),
        };
        let (paths, text, kind) = match clip {
            Paste::Files(paths) => {
                let kind = PasteKind::Files(paths.len());
                (paths, None, kind)
            }
            Paste::Image(path) => (vec![path], None, PasteKind::Image),
            Paste::Text(text) => (Vec::new(), Some(text), PasteKind::Text),
            Paste::Empty => {
                self.show_note(Note::EmptyClipboard);
                return;
            }
        };
        self.quick = device.as_ref().map(|d| Quick {
            default: to.is_none() || self.is_paste_default(d),
            path: d.path.clone(),
            kind,
        });
        self.send_via(paths, text, true, to.map(str::to_owned), device);
    }

    pub fn ring(&self) -> Ring {
        let live = self.fresh();
        if self
            .complete_until
            .is_some_and(|until| Instant::now() < until)
        {
            return Ring::Complete;
        }
        if let Some(transfer) = self.open_transfer() {
            return Ring::Transfer {
                waiting: transfer.state == "waiting",
                fraction: transfer.fraction(),
            };
        }
        if let Some((_, held)) = self.chat_until.filter(|(until, _)| Instant::now() < *until) {
            return Ring::Chat { held };
        }
        if !self.enabled {
            Ring::Off
        } else if let Some(live) = live {
            Ring::Idle {
                problem: live.error.is_some(),
            }
        } else {
            Ring::Starting
        }
    }

    /// The card to put up. A passing confirmation stays down while notices are off.
    pub fn popup_prompt(&self, notices: bool) -> Option<&Prompt> {
        let wanted = notices || !self.is_toast();
        self.prompt().filter(|_| wanted)
    }

    /// Something from a peer is on show that should draw the eye.
    pub fn incoming_news(&self, notices: bool) -> bool {
        matches!(self.card, Card::Incoming(_) | Card::Message(_)) || (self.is_toast() && notices)
    }

    /// The line about the service; `None` while it is on, answering and without an error.
    pub fn status(&self) -> Option<Status> {
        if !self.enabled {
            return Some(Status::Off);
        }
        match self.fresh() {
            None => Some(Status::Starting),
            Some(live) => live.error.clone().map(Status::Error),
        }
    }

    /// The last chat message's outcome and time, when this computer sent it and it was refused or
    /// its fate is unknown.
    pub fn failed_chat(&self) -> Option<(&str, u64)> {
        self.fresh()
            .filter(|l| l.chat_enabled)
            .and_then(|l| l.chat.as_ref())
            .filter(|c| c.sent && (c.outcome == "refused" || c.outcome == "unknown"))
            .map(|c| (c.outcome.as_str(), c.at_ms))
    }

    /// Sharing is on and the service is answering, so there is something to list.
    pub fn lists_live(&self) -> bool {
        self.enabled && self.fresh().is_some()
    }

    /// The newest transfer still running.
    pub fn open_transfer(&self) -> Option<&Transfer> {
        self.fresh()
            .and_then(|s| s.transfers.iter().rev().find(|t| t.is_open()))
    }
}

#[cfg(test)]
mod tests;
