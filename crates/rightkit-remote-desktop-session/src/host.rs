//! The host end: owner grant, view-only start, control lease, path rules and teardown.

use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::time::Duration;

use rightkit_mesh::signal_seal::{Notice, Scope};
use rightkit_remote_desktop::budget::Ledger;
use rightkit_remote_desktop::ice::{Action, Closed, Connection, Issuance, Path, RelayPolicy};
use rightkit_remote_desktop::session::{Indicator, Input, Refused, Session};
use rightkit_remote_desktop::wire::{Control, Display, Pointer, StopReason};
use rightkit_remote_desktop_rtc::{Channel, Event, Role};

use crate::Error;
use crate::link::{Incoming, Link, PeerNetwork, SignalRoute, Signaling};

/// Encoder target on a direct path, in bits per second.
pub const DIRECT_BITRATE: u32 = 8_000_000;
const QUEUED_FRAMES: usize = 8;
const QUIET: Duration = Duration::from_secs(1);

/// How the encoder starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureParams {
    /// Target in bits per second.
    pub bitrate: u32,
}

/// Where capture puts encoded H.264 access units (Annex B).
#[derive(Clone, Debug)]
pub struct FrameSink(SyncSender<(Vec<u8>, Duration)>);

impl FrameSink {
    /// Queues one access unit captured at `time`; a full queue drops it. `false` once the
    /// session no longer takes frames, so capture should end.
    pub fn send(&self, data: Vec<u8>, time: Duration) -> bool {
        !matches!(
            self.0.try_send((data, time)),
            Err(TrySendError::Disconnected(_))
        )
    }
}

/// The desktop being shared, implemented by the app.
pub trait ScreenHost {
    /// The displays that can be shown.
    fn geometry(&mut self) -> Vec<Display>;
    /// Starts capturing `display`, beginning with a keyframe. `false` when it cannot; the next
    /// step tries again.
    fn start(&mut self, display: u32, params: CaptureParams, frames: FrameSink) -> bool;
    /// Ends capture now.
    fn stop(&mut self);
    /// Encodes a keyframe next.
    fn keyframe(&mut self);
    /// Changes the encoder target.
    fn set_bitrate(&mut self, bits_per_second: u32);
    /// Injects one input. Positions are normalised to the display: 0 to 65535.
    fn inject(&mut self, input: Input);
}

/// What the desktop owner allows this paired device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grant {
    /// View only, or view and control on request.
    pub scope: Scope,
    /// The relay settings.
    pub relay: RelayPolicy,
}

/// News for the host app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostEvent {
    /// The path changed.
    Path(Path),
    /// The viewer asks to control; call `grant_control` after the owner agrees.
    ControlRequested,
    /// The control lease ended.
    ControlEnded,
    /// A viewer message had no effect.
    Refused(Refused),
    /// The path rules want TURN credentials. Persist `ledger`, ask the owner's signaling Worker
    /// (`POST /turn`, signed by this computer) and pass the answer to `issued`.
    CredentialsNeeded {
        /// Bytes this connection moved so far.
        relayed_bytes: u64,
    },
    /// The relay is no longer used: ask the Worker to revoke (`POST /turn/revoke`).
    RevokeRelay {
        /// Bytes this connection moved.
        relayed_bytes: u64,
    },
    /// The session is over and everything is torn down.
    Ended(Closed),
}

/// One connection of one paired device to this desktop.
pub struct HostSession<H: ScreenHost, R: SignalRoute> {
    host: H,
    link: Link<R>,
    session: Session,
    connection: Connection,
    ledger: Option<Ledger>,
    bytes: u64,
    grant: Grant,
    session_gen: u32,
    hello: Option<Control>,
    frames: Option<Receiver<(Vec<u8>, Duration)>>,
    shown: u32,
    bitrate: u32,
    events: Vec<HostEvent>,
    pictured: std::time::Instant,
    controlling: bool,
    ended: bool,
}

impl<H: ScreenHost, R: SignalRoute> HostSession<H, R> {
    /// Offers a view-only session to `device`, which the app has authenticated. `grant` is the
    /// owner's; with none there is no session. `ledger` is `None` when it cannot be read.
    ///
    /// # Errors
    /// Without a grant, or when the peer or the signaling route fails.
    pub fn new(
        mut host: H,
        device: &str,
        grant: Option<Grant>,
        network: PeerNetwork,
        signaling: Signaling<R>,
        ledger: Option<Ledger>,
        now_ms: u64,
    ) -> Result<Self, Error> {
        let grant = grant.ok_or(Error::NotGranted)?;
        let mut session = Session::new(host.geometry());
        let hello = session.connect(device)?;
        let session_gen = match &hello {
            Control::Hello { session_gen, .. } => *session_gen,
            _ => return Err(Error::NotConnected),
        };
        let stun = !network.stun.is_empty();
        let mut link = Link::new(Role::Host, network, signaling)?;
        link.offer(now_ms)?;
        Ok(Self {
            host,
            link,
            session,
            connection: Connection::start(now_ms, stun).0,
            ledger,
            bytes: 0,
            grant,
            session_gen,
            hello: Some(hello),
            frames: None,
            shown: 0,
            bitrate: DIRECT_BITRATE,
            events: Vec::new(),
            pictured: std::time::Instant::now(),
            controlling: false,
            ended: false,
        })
    }

    /// What the host must show while the device is connected.
    pub fn indicator(&self) -> Indicator {
        self.session.indicator()
    }

    /// The path in use.
    pub fn path(&self) -> Path {
        self.connection.path()
    }

    /// The relay ledger, to persist.
    pub fn ledger(&self) -> Option<&Ledger> {
        self.ledger.as_ref()
    }

    /// The answer to [`HostEvent::CredentialsNeeded`], read with [`Issuance::from_response`].
    /// Ignored when nothing is outstanding.
    pub fn issued(&mut self, issuance: Issuance, now_ms: u64) {
        let actions = self
            .connection
            .issued(now_ms, issuance, self.ledger.as_mut());
        self.perform(actions, now_ms);
    }

    /// Gives the viewer the control lease, after the owner agreed.
    ///
    /// # Errors
    /// When the grant is view only, or the session cannot be controlled now.
    pub fn grant_control(&mut self) -> Result<(), Error> {
        if self.grant.scope != Scope::Control {
            return Err(Error::NotGranted);
        }
        self.session.grant_control(self.session_gen)?;
        self.controlling = true;
        self.tell_control(true);
        Ok(())
    }

    /// Takes the control lease back; viewing continues.
    pub fn end_control(&mut self) {
        let releases = self.session.end_control();
        self.inject(releases);
        self.note_control();
    }

    /// The screen locked or unlocked.
    pub fn set_locked(&mut self, locked: bool) {
        let releases = self.session.set_locked(locked);
        self.inject(releases);
        self.note_control();
        self.sync_capture();
    }

    /// The secure desktop appeared or left.
    pub fn set_secure_desktop(&mut self, secure: bool) {
        let releases = self.session.set_secure_desktop(secure);
        self.inject(releases);
        self.note_control();
        self.sync_capture();
    }

    /// The displays changed.
    pub fn displays_changed(&mut self) {
        let effect = self.session.displays_changed(self.host.geometry());
        self.inject(effect.inputs);
        self.send(effect.reply);
        self.note_control();
        self.sync_capture();
    }

    /// The owner pressed Stop. Capture, lease and peer are gone when this returns.
    pub fn stop(&mut self, now_ms: u64) {
        self.end(StopReason::LocalStop, Closed::Stopped, now_ms);
    }

    /// The owner removed the grant. As `stop`.
    pub fn revoke(&mut self, now_ms: u64) {
        self.end(StopReason::Revoked, Closed::Stopped, now_ms);
    }

    /// Handles signals, viewer messages, path timers and queued frames. Call in a loop; `wait` is
    /// the longest it sleeps for a peer event, and so delays a queued frame.
    pub fn step(&mut self, now_ms: u64, wait: Duration) -> Vec<HostEvent> {
        if !self.ended {
            for incoming in self.link.poll(now_ms, wait) {
                if self.ended {
                    break;
                }
                self.incoming(incoming, now_ms);
            }
        }
        if !self.ended {
            self.follow_path(now_ms);
        }
        self.sync_capture();
        self.send_frames();
        std::mem::take(&mut self.events)
    }

    fn incoming(&mut self, incoming: Incoming, now_ms: u64) {
        match incoming {
            Incoming::Ended(_) => self.end(StopReason::ViewerStop, Closed::Stopped, now_ms),
            Incoming::Peer(Event::ChannelOpen(Channel::Control)) => {
                let hello = self.hello.take();
                self.send(hello);
            }
            Incoming::Peer(Event::Data(Channel::Control, bytes)) => {
                if let Ok(message) = Control::decode(&bytes) {
                    self.viewer_message(message, now_ms);
                }
            }
            Incoming::Peer(Event::Data(Channel::Pointer, bytes)) => {
                if let Ok(message) = Pointer::decode(&bytes) {
                    match self.session.pointer(message) {
                        Ok(input) => self.inject(vec![input]),
                        Err(refused) => self.events.push(HostEvent::Refused(refused)),
                    }
                }
            }
            Incoming::Peer(Event::KeyframeRequest) if self.frames.is_some() => {
                self.host.keyframe();
            }
            Incoming::Peer(Event::Disconnected) => {
                self.end_control();
                // A restart that cannot be sent ends at the path timeout.
                let _ = self.link.restart(now_ms);
            }
            Incoming::Peer(Event::RelayFailed) => {
                self.end(StopReason::LocalStop, Closed::RelayFailed, now_ms);
            }
            Incoming::Peer(Event::Closed(_)) => {
                self.end(StopReason::LocalStop, Closed::Stopped, now_ms);
            }
            Incoming::Peer(_) => {}
        }
    }

    fn viewer_message(&mut self, message: Control, now_ms: u64) {
        let asks = matches!(message, Control::ControlRequest { .. });
        let stops = matches!(message, Control::Stop { .. });
        match self.session.control(message) {
            Ok(effect) => {
                self.inject(effect.inputs);
                self.send(effect.reply);
                if stops {
                    self.end(StopReason::ViewerStop, Closed::Stopped, now_ms);
                    return;
                }
                if asks {
                    if self.grant.scope == Scope::Control {
                        self.events.push(HostEvent::ControlRequested);
                    } else {
                        self.tell_control(false);
                    }
                }
                self.note_control();
            }
            Err(refused) => self.events.push(HostEvent::Refused(refused)),
        }
    }

    fn follow_path(&mut self, now_ms: u64) {
        let before = self.connection.path();
        let (pair, bytes) = self.link.pair();
        self.bytes = bytes;
        let mut actions = self
            .connection
            .selected_pair(now_ms, pair, self.ledger.as_mut());
        if self.connection.path() == Path::Relayed {
            actions.extend(self.connection.relayed_bytes(
                now_ms,
                Some(bytes),
                self.ledger.as_mut(),
            ));
        }
        actions.extend(
            self.connection
                .tick(now_ms, self.grant.relay, self.ledger.as_mut()),
        );
        self.perform(actions, now_ms);
        let path = self.connection.path();
        if path != before && !self.ended {
            self.events.push(HostEvent::Path(path));
        }
    }

    fn perform(&mut self, actions: Vec<Action>, now_ms: u64) {
        for action in actions {
            match action {
                Action::StopFrames => self.end_control(),
                Action::AllowFrames(cap) => {
                    self.bitrate = cap.map_or(DIRECT_BITRATE, |cap| cap.min(DIRECT_BITRATE));
                    if self.frames.is_some() {
                        self.host.set_bitrate(self.bitrate);
                    }
                }
                Action::RequestCredentials => self.events.push(HostEvent::CredentialsNeeded {
                    relayed_bytes: self.bytes,
                }),
                // The same peer and certificate, so the sealed session stays bound.
                Action::RestartIce(servers) => {
                    if !self.link.set_turn(&servers) || self.link.restart(now_ms).is_err() {
                        self.end(StopReason::LocalStop, Closed::RelayFailed, now_ms);
                    }
                }
                Action::Revoke(_) => {
                    let event = HostEvent::RevokeRelay {
                        relayed_bytes: self.bytes,
                    };
                    if !self.events.contains(&event) {
                        self.events.push(event);
                    }
                }
                Action::Close(why) => {
                    let reason = match why {
                        Closed::Budget(_) => StopReason::Budget,
                        Closed::CredentialExpired => StopReason::Expired,
                        _ => StopReason::LocalStop,
                    };
                    self.end(reason, why, now_ms);
                }
            }
        }
    }

    fn end(&mut self, reason: StopReason, why: Closed, now_ms: u64) {
        if self.ended {
            return;
        }
        self.ended = true;
        self.stop_capture();
        let effect = self.session.stop(reason);
        self.inject(effect.inputs);
        self.send(effect.reply);
        self.note_control();
        let actions = self.connection.stop(now_ms, self.ledger.as_mut());
        self.perform(actions, now_ms);
        let notice = if reason == StopReason::Revoked {
            Notice::Revoked
        } else {
            Notice::Ended
        };
        self.link.close(notice, now_ms);
        self.events.push(HostEvent::Ended(why));
    }

    fn inject(&mut self, inputs: Vec<Input>) {
        for input in inputs {
            self.host.inject(input);
        }
    }

    fn send(&mut self, message: Option<Control>) {
        let bytes = message.and_then(|m| m.encode().ok());
        if let (Some(bytes), Some(peer)) = (bytes, self.link.peer.as_ref()) {
            // A closed channel means the viewer is gone; the path rules end the session.
            let _ = peer.send(Channel::Control, bytes);
        }
    }

    fn tell_control(&mut self, granted: bool) {
        self.send(Some(Control::ControlState {
            session_gen: self.session_gen,
            granted,
        }));
    }

    fn note_control(&mut self) {
        let holds = matches!(self.session.indicator(), Indicator::Controlling { .. });
        if self.controlling && !holds {
            self.controlling = false;
            self.tell_control(false);
            self.events.push(HostEvent::ControlEnded);
        }
    }

    fn stop_capture(&mut self) {
        if self.frames.take().is_some() {
            self.host.stop();
        }
    }

    fn sync_capture(&mut self) {
        let wanted =
            !self.ended && self.connection.path() != Path::None && self.session.frames_allowed();
        let selected = self.session.geometry().selected;
        if !wanted || selected != self.shown {
            self.stop_capture();
        }
        if wanted && self.frames.is_none() {
            let (sink, frames) = mpsc::sync_channel(QUEUED_FRAMES);
            let params = CaptureParams {
                bitrate: self.bitrate,
            };
            if self.host.start(selected, params, FrameSink(sink)) {
                self.shown = selected;
                self.frames = Some(frames);
            }
        }
    }

    fn send_frames(&mut self) {
        let (Some(frames), Some(peer)) = (self.frames.as_ref(), self.link.peer.as_ref()) else {
            return;
        };
        let mut dropped = false;
        let mut sent = false;
        while let Ok((data, time)) = frames.try_recv() {
            sent = true;
            dropped |= peer.send_video(data, time).is_err();
        }
        let quiet = !sent && self.pictured.elapsed() >= QUIET;
        if sent || quiet {
            self.pictured = std::time::Instant::now();
        }
        if dropped {
            self.host.keyframe();
        }
        if quiet {
            let session_gen = self.session_gen;
            self.send(Some(Control::Unchanged { session_gen }));
        }
    }
}

impl<H: ScreenHost, R: SignalRoute> Drop for HostSession<H, R> {
    fn drop(&mut self) {
        self.stop_capture();
        let releases = self.session.end_control();
        self.inject(releases);
    }
}
