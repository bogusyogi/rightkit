//! The phone's remote desktop viewer: the session engine on its own thread, its sealed signals
//! carried by `desktop.*` requests to the computer's phone door.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rightkit_fs::digest::hex;
use rightkit_remote_desktop_service::{AUDIENCE, peer_network};
use rightkit_remote_desktop_session::{
    Button, Path, Scope, SignalRoute, SignalSession, Signaling, StopReason, ViewerEvent,
    ViewerSession,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::pairing::{PmError, unhex};
use crate::{current, lock, missing, request};

const CALL_WAIT: Duration = Duration::from_secs(15);
const CONNECTING_POLL: Duration = Duration::from_millis(250);
const RUNNING_POLL: Duration = Duration::from_secs(2);
const STEP: Duration = Duration::from_millis(10);
const QUEUED_EVENTS: usize = 64;
const MAX_FAILED_POLLS: u32 = 5;

pub(crate) enum Next {
    Frame(u32, Vec<u8>),
    Event(Value),
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Command {
    RequestControl,
    ReleaseControl,
    Pointer {
        x: f64,
        y: f64,
    },
    Button {
        right: bool,
        down: bool,
        x: f64,
        y: f64,
    },
    Scroll {
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
    },
    Key {
        key: u16,
        down: bool,
    },
    RequestKeyframe,
    Stop,
}

struct Handle {
    commands: Sender<Command>,
    events: Arc<Mutex<Receiver<Next>>>,
}

static NEXT: AtomicU64 = AtomicU64::new(1);
static OPEN: LazyLock<Mutex<HashMap<u64, Handle>>> = LazyLock::new(Mutex::default);

type Queue = VecDeque<Vec<u8>>;

#[derive(Clone, Default)]
struct Signals(Arc<Mutex<(Queue, Queue)>>);

impl SignalRoute for Signals {
    fn send(&mut self, envelope: Vec<u8>) -> io::Result<()> {
        lock(&self.0).1.push_back(envelope);
        Ok(())
    }

    fn recv(&mut self) -> io::Result<Option<Vec<u8>>> {
        Ok(lock(&self.0).0.pop_front())
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn call(peer: &str, alpn: &str, method: &str, params: Value) -> Result<Value, PmError> {
    let mut body = json!({ "method": method, "params": params }).to_string();
    body.push('\n');
    let answer = request(peer, alpn, body.as_bytes(), CALL_WAIT)?;
    let value: Value =
        serde_json::from_slice(&answer).map_err(|_| PmError::new("malformed", "bad answer"))?;
    if value["ok"].as_bool() == Some(true) {
        return Ok(value["result"].clone());
    }
    let code = match value["code"].as_str() {
        Some("desktop_not_allowed") => "desktop_not_allowed",
        Some("desktop_busy") => "desktop_busy",
        Some("desktop_no_screen") => "desktop_no_screen",
        _ => "desktop_refused",
    };
    let message = value["message"].as_str().unwrap_or("the computer refused");
    Err(PmError::new(code, message))
}

fn bytes_of(text: &str) -> Option<Vec<u8>> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect()
}

/// Fraction of the shown display to the wire's 0 to 65535.
fn wire(value: f64) -> u16 {
    (value.clamp(0.0, 1.0) * f64::from(u16::MAX)) as u16
}

pub(crate) fn start(peer: &str, alpn: &str) -> Result<Value, PmError> {
    let ctx = current()?;
    let host = ctx
        .trust
        .by_device(peer)
        .ok_or_else(|| PmError::new("not_paired", "that computer is not paired with this phone"))?;
    let key = unhex::<32>(&host.endpoint_id)?;
    let keys = ctx
        .rt
        .block_on(ctx.mesh.exchange_keys(&key))
        .map_err(|e| PmError::retry("keys", e.to_string()))?;
    let answer = call(peer, alpn, "desktop.start", json!({}))?;
    let session = unhex::<16>(answer["session"].as_str().unwrap_or_default())?;
    let session = SignalSession::new(
        ctx.identity.public_key(),
        key,
        AUDIENCE,
        session,
        Scope::Control,
    )
    .ok_or_else(|| PmError::new("desktop_unavailable", "no session with this computer"))?;
    let signals = Signals::default();
    let signaling = Signaling {
        keys,
        session,
        route: signals.clone(),
    };
    let viewer = ViewerSession::new(peer_network(), signaling)
        .map_err(|e| PmError::new("desktop_unavailable", e.to_string()))?;
    let (commands, inbox) = mpsc::channel();
    let (out, events) = mpsc::sync_channel(QUEUED_EVENTS);
    let (peer, alpn) = (peer.to_owned(), alpn.to_owned());
    std::thread::Builder::new()
        .name("remote-desktop-viewer".to_owned())
        .spawn(move || run(viewer, &signals, &inbox, &out, &peer, &alpn))
        .map_err(|e| PmError::new("desktop_unavailable", e.to_string()))?;
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    lock(&OPEN).insert(
        id,
        Handle {
            commands,
            events: Arc::new(Mutex::new(events)),
        },
    );
    Ok(json!({ "desktopId": id }))
}

fn apply(viewer: &mut ViewerSession<Signals>, command: Command) {
    // A refused input (no lease, not connected) is dropped and never replayed.
    let _ = match command {
        Command::RequestControl => viewer.request_control(),
        Command::ReleaseControl => viewer.release_control(),
        Command::Pointer { x, y } => viewer.move_to(wire(x), wire(y)),
        Command::Button { right, down, x, y } => {
            let button = if right { Button::Right } else { Button::Left };
            viewer.button(button, down, wire(x), wire(y))
        }
        Command::Scroll { x, y, dx, dy } => viewer.scroll(wire(x), wire(y), dx as i16, dy as i16),
        Command::Key { key, down } => viewer.key(key, down),
        Command::RequestKeyframe => viewer.request_keyframe(now_ms()),
        Command::Stop => viewer.stop(now_ms()),
    };
}

fn stopped(reason: Option<&str>) -> Next {
    Next::Event(json!({ "event": "stopped", "reason": reason }))
}

fn reason_word(reason: StopReason) -> Option<String> {
    serde_json::to_value(reason)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
}

fn run(
    mut viewer: ViewerSession<Signals>,
    signals: &Signals,
    inbox: &Receiver<Command>,
    out: &SyncSender<Next>,
    peer: &str,
    alpn: &str,
) {
    let mut polled = Instant::now() - RUNNING_POLL;
    let mut failed = 0;
    let mut epoch = 0;
    let ended = 'session: loop {
        loop {
            match inbox.try_recv() {
                Ok(command) => {
                    let stop = matches!(command, Command::Stop);
                    apply(&mut viewer, command);
                    if stop {
                        break 'session None;
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => break 'session None,
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        for event in viewer.step(now_ms(), STEP) {
            let next = match event {
                ViewerEvent::Geometry(geometry) => {
                    epoch = geometry.epoch;
                    continue;
                }
                ViewerEvent::Frame { data, .. } => Next::Frame(epoch, data),
                ViewerEvent::Control(granted) => {
                    Next::Event(json!({ "event": "control", "granted": granted }))
                }
                ViewerEvent::Path(path) => {
                    let word = match path {
                        Path::None => "reconnecting",
                        Path::Direct => "direct",
                        Path::Relayed => "relayed",
                    };
                    Next::Event(json!({ "event": "path", "path": word }))
                }
                ViewerEvent::Ended(reason) => break 'session reason.and_then(reason_word),
            };
            if let Err(mpsc::TrySendError::Full(Next::Frame(..))) = out.try_send(next) {
                // The pictures after a dropped one build on it.
                let _ = viewer.request_keyframe(now_ms());
            }
        }
        let interval = if viewer.path() == Path::None {
            CONNECTING_POLL
        } else {
            RUNNING_POLL
        };
        let outgoing: Vec<String> = lock(&signals.0).1.drain(..).map(|e| hex(&e)).collect();
        if outgoing.is_empty() && polled.elapsed() < interval {
            continue;
        }
        polled = Instant::now();
        match call(peer, alpn, "desktop.status", json!({ "signals": outgoing })) {
            Ok(status) => {
                failed = 0;
                if let Some(rows) = status["signals"].as_array() {
                    let mut queues = lock(&signals.0);
                    queues
                        .0
                        .extend(rows.iter().filter_map(|r| r.as_str().and_then(bytes_of)));
                }
                if status["running"].as_bool() != Some(true) && viewer.path() == Path::None {
                    break None;
                }
            }
            Err(_) if viewer.path() != Path::None => {}
            Err(error) => {
                failed += 1;
                if failed >= MAX_FAILED_POLLS {
                    break Some(error.code.to_owned());
                }
            }
        }
    };
    // The computer also ends the session by its own path rules when this does not arrive.
    let _ = call(peer, alpn, "desktop.stop", json!({}));
    let _ = out.try_send(stopped(ended.as_deref()));
}

pub(crate) fn next(id: u64, wait: Duration) -> Result<Option<Next>, PmError> {
    let events = lock(&OPEN)
        .get(&id)
        .map(|h| Arc::clone(&h.events))
        .ok_or_else(|| PmError::new("not_found", "no such desktop session"))?;
    let got = lock(&events).recv_timeout(wait);
    match got {
        Ok(next) => Ok(Some(next)),
        Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            lock(&OPEN).remove(&id);
            Ok(Some(stopped(None)))
        }
    }
}

pub(crate) fn command(id: u64, command: Option<String>) -> Result<Value, PmError> {
    let command: Command = command
        .and_then(|c| serde_json::from_str(&c).ok())
        .ok_or_else(|| missing("command"))?;
    if let Some(handle) = lock(&OPEN).get(&id) {
        // A closed channel means the session already ended.
        let _ = handle.commands.send(command);
    }
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::Command;

    #[test]
    fn the_phone_app_can_ask_for_a_keyframe() {
        let read = |text| serde_json::from_str::<Command>(text);
        assert!(matches!(
            read(r#"{"kind":"requestKeyframe"}"#),
            Ok(Command::RequestKeyframe)
        ));
        assert!(read(r#"{"kind":"keyframe"}"#).is_err());
    }
}
