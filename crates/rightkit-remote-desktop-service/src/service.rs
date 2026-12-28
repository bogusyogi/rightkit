//! One remote desktop session at a time: started by a paired device the owner allowed, ended by
//! either side, by the owner taking the permission back or by the screen process going away.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rightkit_remote_desktop_session::{
    Grant, HostEvent, HostSession, Indicator, PairKeys, PeerNetwork, Scope, SignalRoute,
    SignalSession, Signaling,
};
use serde_json::json;

use crate::bridge::{BANNER, FromScreen, Screen};
use crate::relay::{RelayIssuer, ledger_text, load_ledger, relay_policy};

/// Names the signaling route both ends bind their envelopes to.
pub const AUDIENCE: &str = "app-device-link";
const MAX_QUEUED: usize = 64;
const RECHECK: Duration = Duration::from_millis(500);
/// A device that stops asking, as one whose pairing was removed is made to, loses its session.
const SILENT: Duration = Duration::from_secs(12);
const STEP: Duration = Duration::from_millis(5);

/// Why a call had no effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The owner has not switched remote desktop on for this device.
    NotAllowed,
    /// Another session is running.
    Busy,
    /// No screen process is attached, or it has no display.
    NoScreen,
    /// The two devices' keys could not be used, or the peer could not start.
    Unavailable,
}

impl Refusal {
    /// The stable word for this refusal.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::NotAllowed => "desktop_not_allowed",
            Self::Busy => "desktop_busy",
            Self::NoScreen => "desktop_no_screen",
            Self::Unavailable => "desktop_unavailable",
        }
    }
}

/// Everything one session needs about the device asking for it.
pub struct Request {
    /// The device's id.
    pub device: String,
    /// The name the banner shows.
    pub name: String,
    /// This computer's device key.
    pub local_key: [u8; 32],
    /// The other device's key.
    pub peer_key: [u8; 32],
    /// The newest pairing keys held for it.
    pub keys: PairKeys,
    /// Whether the owner still allows it; asked before starting and while running.
    pub allowed: Box<dyn Fn() -> bool + Send>,
    /// The relay, only when the owner set a Worker and granted it to this device.
    pub relay: Option<Relay>,
}

/// The owner's relay for one session.
pub struct Relay {
    /// Asks the owner's Worker for credentials and revokes them.
    pub issuer: Arc<dyn RelayIssuer>,
    /// Where the budget ledger is kept.
    pub ledger: PathBuf,
}

#[derive(Default)]
struct Queues {
    inbound: VecDeque<Vec<u8>>,
    outbound: VecDeque<Vec<u8>>,
    stop: bool,
    running: bool,
    heard: Option<Instant>,
}

struct Route(Arc<Mutex<Queues>>);

impl SignalRoute for Route {
    fn send(&mut self, envelope: Vec<u8>) -> io::Result<()> {
        push(&mut lock(&self.0).outbound, envelope);
        Ok(())
    }

    fn recv(&mut self) -> io::Result<Option<Vec<u8>>> {
        Ok(lock(&self.0).inbound.pop_front())
    }
}

fn push(queue: &mut VecDeque<Vec<u8>>, envelope: Vec<u8>) {
    if queue.len() < MAX_QUEUED {
        queue.push_back(envelope);
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

struct Active {
    device: String,
    queues: Arc<Mutex<Queues>>,
}

#[derive(Default)]
struct State {
    screen: Option<Screen>,
    active: Option<Active>,
}

/// The computer's remote desktop.
#[derive(Default)]
pub struct Desktop(Mutex<State>);

/// What `status` answers.
#[derive(Debug, PartialEq, Eq)]
pub struct Status {
    /// Whether this device's session is running.
    pub running: bool,
    /// Sealed signals for the device, oldest first.
    pub signals: Vec<Vec<u8>>,
}

impl Desktop {
    /// Takes the socket of the screen process, replacing an earlier one.
    ///
    /// # Errors
    /// When its reader thread cannot start.
    pub fn attach(
        &self,
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
    ) -> io::Result<()> {
        let screen = Screen::attach(reader, writer)?;
        lock(&self.0).screen = Some(screen);
        Ok(())
    }

    /// Starts a view-only session and returns the id both ends seal their signals under.
    ///
    /// # Errors
    /// See [`Refusal`].
    pub fn start(&self, request: Request, network: PeerNetwork) -> Result<[u8; 16], Refusal> {
        if !(request.allowed)() {
            return Err(Refusal::NotAllowed);
        }
        let mut state = lock(&self.0);
        if state
            .active
            .as_ref()
            .is_some_and(|a| lock(&a.queues).running)
        {
            return Err(Refusal::Busy);
        }
        let screen = state
            .screen
            .clone()
            .filter(Screen::ready)
            .ok_or(Refusal::NoScreen)?;
        screen.drain();
        let mut id = [0; 16];
        getrandom::fill(&mut id).map_err(|_| Refusal::Unavailable)?;
        let session = SignalSession::new(
            request.local_key,
            request.peer_key,
            AUDIENCE,
            id,
            Scope::Control,
        )
        .ok_or(Refusal::Unavailable)?;
        let queues = Arc::new(Mutex::new(Queues {
            running: true,
            heard: Some(Instant::now()),
            ..Queues::default()
        }));
        let signaling = Signaling {
            keys: request.keys.clone(),
            session,
            route: Route(Arc::clone(&queues)),
        };
        let grant = Grant {
            scope: Scope::Control,
            relay: relay_policy(request.relay.is_some()),
        };
        let ledger = request
            .relay
            .as_ref()
            .and_then(|relay| load_ledger(&relay.ledger, now_ms()));
        let host = HostSession::new(
            screen.clone(),
            &request.device,
            Some(grant),
            network,
            signaling,
            ledger,
            now_ms(),
        )
        .map_err(|_| Refusal::Unavailable)?;
        let theirs = Arc::clone(&queues);
        let device = request.device.clone();
        std::thread::Builder::new()
            .name("remote-desktop-session".to_owned())
            .spawn(move || run(host, id, &screen, &theirs, &request))
            .map_err(|_| Refusal::Unavailable)?;
        state.active = Some(Active { device, queues });
        Ok(id)
    }

    /// Hands over the device's signals and takes the computer's. Another device sees nothing.
    pub fn status(&self, device: &str, signals: Vec<Vec<u8>>) -> Status {
        let state = lock(&self.0);
        let Some(active) = state.active.as_ref().filter(|a| a.device == device) else {
            return Status {
                running: false,
                signals: Vec::new(),
            };
        };
        let mut queues = lock(&active.queues);
        queues.heard = Some(Instant::now());
        for signal in signals {
            push(&mut queues.inbound, signal);
        }
        Status {
            running: queues.running,
            signals: queues.outbound.drain(..).collect(),
        }
    }

    /// Ends this device's session.
    pub fn stop(&self, device: &str) {
        let state = lock(&self.0);
        if let Some(active) = state.active.as_ref().filter(|a| a.device == device) {
            lock(&active.queues).stop = true;
        }
    }
}

fn banner(screen: &Screen, name: &str, indicator: &Indicator, asking: bool) {
    let state = match indicator {
        Indicator::Hidden => "hidden",
        Indicator::Viewing { .. } => "viewing",
        Indicator::Controlling { .. } => "controlling",
    };
    let message = json!({ "state": state, "device": name, "asking": asking });
    screen.write(BANNER, message.to_string().as_bytes());
}

fn run(
    mut host: HostSession<Screen, Route>,
    id: [u8; 16],
    screen: &Screen,
    queues: &Mutex<Queues>,
    request: &Request,
) {
    let mut asking = false;
    let mut shown = None;
    let mut checked = Instant::now();
    let (answer, answers) = mpsc::channel();
    let mut saved = String::new();
    'session: loop {
        let now = now_ms();
        let silent = lock(queues).heard.is_none_or(|at| at.elapsed() >= SILENT);
        if lock(queues).stop || silent {
            host.stop(now);
            break;
        }
        if checked.elapsed() >= RECHECK {
            checked = Instant::now();
            if !(request.allowed)() {
                host.revoke(now);
                break;
            }
        }
        if let Ok(issuance) = answers.try_recv() {
            host.issued(issuance, now);
        }
        for told in screen.drain() {
            match told {
                FromScreen::Stop => {
                    host.stop(now);
                    break 'session;
                }
                FromScreen::AllowControl => {
                    // Refused only when nobody is connected, and then there is nothing to grant.
                    let _ = host.grant_control();
                    asking = false;
                }
                FromScreen::EndControl => {
                    host.end_control();
                    asking = false;
                }
                FromScreen::Locked(locked) => host.set_locked(locked),
                FromScreen::DisplaysChanged => host.displays_changed(),
            }
        }
        for event in host.step(now, STEP) {
            match event {
                HostEvent::ControlRequested => {
                    asking = true;
                    shown = None;
                }
                HostEvent::ControlEnded => asking = false,
                HostEvent::Ended(_) => break 'session,
                HostEvent::Path(_) | HostEvent::Refused(_) => {}
                HostEvent::CredentialsNeeded { relayed_bytes } => {
                    if let Some(relay) = &request.relay {
                        let (issuer, answer) = (Arc::clone(&relay.issuer), answer.clone());
                        // A thread that cannot start leaves the request to the path timeout.
                        let _ = std::thread::Builder::new()
                            .name("remote-desktop-relay".to_owned())
                            .spawn(move || {
                                // The session may be over; the Worker's own expiry then ends it.
                                let _ = answer.send(issuer.credentials(id, relayed_bytes));
                            });
                    }
                }
                HostEvent::RevokeRelay { relayed_bytes } => revoke(request, id, relayed_bytes),
            }
        }
        save_ledger(&host, request, &mut saved);
        let indicator = host.indicator();
        if shown.as_ref() != Some(&indicator) {
            banner(screen, &request.name, &indicator, asking);
            shown = Some(indicator);
        }
    }
    for event in host.step(now_ms(), Duration::ZERO) {
        if let HostEvent::RevokeRelay { relayed_bytes } = event {
            revoke(request, id, relayed_bytes);
        }
    }
    save_ledger(&host, request, &mut saved);
    drop(host);
    banner(screen, &request.name, &Indicator::Hidden, false);
    lock(queues).running = false;
}

fn revoke(request: &Request, id: [u8; 16], relayed_bytes: u64) {
    if let Some(relay) = &request.relay {
        let issuer = Arc::clone(&relay.issuer);
        // A revoke that cannot be sent leaves the credentials to their ten minute expiry.
        let _ = std::thread::Builder::new()
            .name("remote-desktop-revoke".to_owned())
            .spawn(move || issuer.revoke(id, relayed_bytes));
    }
}

fn save_ledger(host: &HostSession<Screen, Route>, request: &Request, saved: &mut String) {
    let (Some(relay), Some(text)) = (&request.relay, host.ledger().and_then(ledger_text)) else {
        return;
    };
    // A ledger that cannot be written is tried again at the next change.
    if text != *saved && std::fs::write(&relay.ledger, &text).is_ok() {
        *saved = text;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(allowed: bool) -> Request {
        Request {
            device: "phone".to_owned(),
            name: "Phone".to_owned(),
            local_key: [1; 32],
            peer_key: [2; 32],
            keys: PairKeys {
                peer: [2; 32],
                epoch: 1,
                send: [3; 32],
                recv: [4; 32],
            },
            allowed: Box::new(move || allowed),
            relay: None,
        }
    }

    #[test]
    fn nothing_starts_without_the_owners_switch_and_an_attached_screen() {
        let desktop = Desktop::default();
        let network = PeerNetwork::default;
        assert_eq!(
            desktop.start(request(false), network()),
            Err(Refusal::NotAllowed)
        );
        assert_eq!(
            desktop.start(request(true), network()),
            Err(Refusal::NoScreen)
        );
        assert!(!desktop.status("phone", Vec::new()).running);
    }
}
