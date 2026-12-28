//! The viewer end: answers the host, yields frames and sends stamped, numbered input.

use std::time::Duration;

use rightkit_mesh::signal_seal::Notice;
use rightkit_remote_desktop::ice::Path;
use rightkit_remote_desktop::wire::{
    Button, Control, Geometry, Modifiers, Pointer, Stamp, StopReason, VERSION,
};
use rightkit_remote_desktop_rtc::{Channel, Event, Role};

use crate::Error;
use crate::link::{Incoming, Link, PeerNetwork, SignalRoute, Signaling};

/// The picture is stale after this long without a frame.
pub const STALE_AFTER_MS: u64 = 2_000;

/// The least time between two keyframes the app's requests reach the host.
pub const KEYFRAME_INTERVAL_MS: u64 = 1_000;

/// News for the viewer app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewerEvent {
    /// The host's layout, at the start and after each change. Already acknowledged.
    Geometry(Geometry),
    /// One H.264 access unit (Annex B); empty when the display has not changed.
    Frame {
        /// The access unit.
        data: Vec<u8>,
        /// The host's media time.
        time: Duration,
    },
    /// Whether this viewer now holds control.
    Control(bool),
    /// The path changed.
    Path(Path),
    /// The session is over. A reason is known when the host or this viewer gave one.
    Ended(Option<StopReason>),
}

/// One connection from this device to a host.
pub struct ViewerSession<R: SignalRoute> {
    link: Link<R>,
    session_gen: u32,
    geometry: Option<Geometry>,
    seq: u64,
    path: Path,
    frame_ms: Option<u64>,
    keyframe_ms: Option<u64>,
    controlling: bool,
    events: Vec<ViewerEvent>,
    ended: bool,
}

impl<R: SignalRoute> ViewerSession<R> {
    /// Waits for the host's offer on `signaling`.
    ///
    /// # Errors
    /// When the peer cannot bind.
    pub fn new(network: PeerNetwork, signaling: Signaling<R>) -> Result<Self, Error> {
        Ok(Self {
            link: Link::new(Role::Viewer, network, signaling)?,
            session_gen: 0,
            geometry: None,
            seq: 0,
            path: Path::None,
            frame_ms: None,
            keyframe_ms: None,
            controlling: false,
            events: Vec::new(),
            ended: false,
        })
    }

    /// The path in use.
    pub fn path(&self) -> Path {
        self.path
    }

    /// Whether what is on screen may be out of date.
    pub fn stale(&self, now_ms: u64) -> bool {
        self.path == Path::None
            || self
                .frame_ms
                .is_none_or(|at| now_ms.saturating_sub(at) >= STALE_AFTER_MS)
    }

    /// Whether this viewer holds control.
    pub fn controlling(&self) -> bool {
        self.controlling
    }

    /// The host's layout, once it said hello.
    pub fn geometry(&self) -> Option<&Geometry> {
        self.geometry.as_ref()
    }

    /// Handles signals and host messages. Call in a loop; `wait` is the longest it sleeps.
    pub fn step(&mut self, now_ms: u64, wait: Duration) -> Vec<ViewerEvent> {
        if !self.ended {
            for incoming in self.link.poll(now_ms, wait) {
                if self.ended {
                    break;
                }
                self.incoming(incoming, now_ms);
            }
        }
        if !self.ended {
            let path = match self.link.pair().0 {
                None => Path::None,
                Some(pair)
                    if [pair.local, pair.remote]
                        .contains(&rightkit_remote_desktop::ice::Candidate::Relay) =>
                {
                    Path::Relayed
                }
                Some(_) => Path::Direct,
            };
            if path != self.path {
                self.path = path;
                self.events.push(ViewerEvent::Path(path));
            }
        }
        std::mem::take(&mut self.events)
    }

    fn incoming(&mut self, incoming: Incoming, now_ms: u64) {
        match incoming {
            Incoming::Ended(notice) => {
                let reason = (notice == Notice::Revoked).then_some(StopReason::Revoked);
                // The reason may still be on the control channel, which is read first.
                let reason = self.pending_stop().or(reason);
                self.end(reason, now_ms);
            }
            Incoming::Peer(Event::Data(Channel::Control, bytes)) => {
                if let Ok(message) = Control::decode(&bytes) {
                    self.host_message(message, now_ms);
                }
            }
            Incoming::Peer(Event::Video {
                data,
                time,
                contiguous,
            }) => {
                if !contiguous && let Some(peer) = self.link.peer.as_ref() {
                    // Asked again with the next gap if this one is lost.
                    let _ = peer.request_keyframe();
                }
                self.frame_ms = Some(now_ms);
                self.events.push(ViewerEvent::Frame { data, time });
            }
            Incoming::Peer(Event::Closed(_)) => self.end(None, now_ms),
            Incoming::Peer(_) => {}
        }
    }

    fn pending_stop(&mut self) -> Option<StopReason> {
        let peer = self.link.peer.as_ref()?;
        while let Some(event) = peer.next_event(Duration::from_millis(100)) {
            if let Event::Data(Channel::Control, bytes) = event
                && let Ok(Control::Stop { reason, .. }) = Control::decode(&bytes)
            {
                return Some(reason);
            }
        }
        None
    }

    fn host_message(&mut self, message: Control, now_ms: u64) {
        match message {
            Control::Hello {
                version: VERSION,
                session_gen,
                geometry,
            } => {
                self.session_gen = session_gen;
                self.layout(geometry);
            }
            Control::Geometry {
                session_gen,
                geometry,
            } if session_gen == self.session_gen => self.layout(geometry),
            Control::ControlState {
                session_gen,
                granted,
            } if session_gen == self.session_gen => {
                self.controlling = granted;
                self.events.push(ViewerEvent::Control(granted));
            }
            Control::Stop {
                session_gen,
                reason,
            } if session_gen == self.session_gen => self.end(Some(reason), now_ms),
            Control::Unchanged { session_gen }
                if session_gen == self.session_gen && self.frame_ms.is_some() =>
            {
                self.frame_ms = Some(now_ms);
                // An empty access unit says the last picture is still current.
                self.events.push(ViewerEvent::Frame {
                    data: Vec::new(),
                    time: Duration::ZERO,
                });
            }
            _ => {}
        }
    }

    fn layout(&mut self, geometry: Geometry) {
        self.geometry = Some(geometry.clone());
        // A lost acknowledgement only holds pointer moves until the next stamped message.
        let _ = self.ack();
        self.events.push(ViewerEvent::Geometry(geometry));
    }

    fn end(&mut self, reason: Option<StopReason>, now_ms: u64) {
        if !self.ended {
            self.ended = true;
            self.controlling = false;
            self.path = Path::None;
            self.link.close(Notice::Ended, now_ms);
            self.events.push(ViewerEvent::Ended(reason));
        }
    }

    fn stamp(&mut self) -> Result<Stamp, Error> {
        let geometry = self.geometry.as_ref().ok_or(Error::NotConnected)?;
        self.seq += 1;
        Ok(Stamp {
            session_gen: self.session_gen,
            geometry_epoch: geometry.epoch,
            display_id: geometry.selected,
            seq: self.seq,
        })
    }

    fn send(&mut self, message: &Control) -> Result<(), Error> {
        let peer = self.link.peer.as_ref().ok_or(Error::NotConnected)?;
        let bytes = message.encode().map_err(|_| Error::NotConnected)?;
        peer.send(Channel::Control, bytes)?;
        Ok(())
    }

    fn ack(&mut self) -> Result<(), Error> {
        let stamp = self.stamp()?;
        self.send(&Control::GeometryAck { stamp })
    }

    fn hello_gen(&self) -> Result<u32, Error> {
        self.geometry
            .as_ref()
            .map(|_| self.session_gen)
            .ok_or(Error::NotConnected)
    }

    /// Asks the host for control; the answer is [`ViewerEvent::Control`].
    ///
    /// # Errors
    /// When not connected, as for every message below.
    pub fn request_control(&mut self) -> Result<(), Error> {
        let session_gen = self.hello_gen()?;
        self.send(&Control::ControlRequest { session_gen })
    }

    /// Asks the host for a keyframe, after the app's decoder failed. Safe to call for every frame
    /// that fails: within [`KEYFRAME_INTERVAL_MS`] of a request that was sent, this does nothing
    /// and succeeds.
    ///
    /// # Errors
    /// When not connected.
    pub fn request_keyframe(&mut self, now_ms: u64) -> Result<(), Error> {
        let peer = self.link.peer.as_ref().ok_or(Error::NotConnected)?;
        // Either direction, so a clock set back does not silence the requests.
        if self
            .keyframe_ms
            .is_some_and(|at| now_ms.abs_diff(at) < KEYFRAME_INTERVAL_MS)
        {
            return Ok(());
        }
        peer.request_keyframe()?;
        self.keyframe_ms = Some(now_ms);
        Ok(())
    }

    /// Gives control back.
    ///
    /// # Errors
    /// When not connected.
    pub fn release_control(&mut self) -> Result<(), Error> {
        let session_gen = self.hello_gen()?;
        self.send(&Control::ControlRelease { session_gen })
    }

    /// Presses or releases a USB HID keyboard usage.
    ///
    /// # Errors
    /// When not connected.
    pub fn key(&mut self, key: u16, down: bool) -> Result<(), Error> {
        let stamp = self.stamp()?;
        self.send(&Control::Key { stamp, key, down })
    }

    /// Presses or releases a button at a position normalised to 0..=65535.
    ///
    /// # Errors
    /// When not connected.
    pub fn button(&mut self, button: Button, down: bool, x: u16, y: u16) -> Result<(), Error> {
        let stamp = self.stamp()?;
        self.send(&Control::Button {
            stamp,
            button,
            down,
            x,
            y,
        })
    }

    /// Scrolls at a position.
    ///
    /// # Errors
    /// When not connected.
    pub fn scroll(&mut self, x: u16, y: u16, dx: i16, dy: i16) -> Result<(), Error> {
        let stamp = self.stamp()?;
        self.send(&Control::Scroll {
            stamp,
            x,
            y,
            dx,
            dy,
        })
    }

    /// Reports the modifiers held now, releasing any the host still holds.
    ///
    /// # Errors
    /// When not connected.
    pub fn modifiers(&mut self, held: Modifiers) -> Result<(), Error> {
        let stamp = self.stamp()?;
        self.send(&Control::Modifiers { stamp, held })
    }

    /// Moves the pointer on the lossy channel.
    ///
    /// # Errors
    /// When not connected.
    pub fn move_to(&mut self, x: u16, y: u16) -> Result<(), Error> {
        let stamp = self.stamp()?;
        let peer = self.link.peer.as_ref().ok_or(Error::NotConnected)?;
        let message = Pointer {
            seq: stamp.seq,
            session_gen: stamp.session_gen,
            display_id: stamp.display_id,
            norm_x: x,
            norm_y: y,
        };
        peer.send(Channel::Pointer, message.encode().to_vec())?;
        Ok(())
    }

    /// Asks to show another display.
    ///
    /// # Errors
    /// When not connected.
    pub fn switch_display(&mut self, target: u32) -> Result<(), Error> {
        let stamp = self.stamp()?;
        self.send(&Control::SwitchDisplay { stamp, target })
    }

    /// The viewer went to the background or came back.
    ///
    /// # Errors
    /// When not connected.
    pub fn set_background(&mut self, backgrounded: bool) -> Result<(), Error> {
        let session_gen = self.hello_gen()?;
        self.send(&Control::Background {
            session_gen,
            backgrounded,
        })?;
        if backgrounded { Ok(()) } else { self.ack() }
    }

    /// Ends the session from this side.
    ///
    /// # Errors
    /// When not connected.
    pub fn stop(&mut self, now_ms: u64) -> Result<(), Error> {
        let session_gen = self.hello_gen()?;
        let sent = self.send(&Control::Stop {
            session_gen,
            reason: StopReason::ViewerStop,
        });
        self.end(Some(StopReason::ViewerStop), now_ms);
        sent
    }
}
