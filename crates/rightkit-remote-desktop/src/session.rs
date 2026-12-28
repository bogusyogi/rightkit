//! Session, control lease and input release rules of the host.
//!
//! One paired device is connected at a time and starts view-only. The host app calls
//! [`Session::grant_control`] only for an explicit owner grant. It injects every returned [`Input`]
//! in order; the calls that interrupt control return the releases of what is still held.

use std::collections::BTreeSet;

use crate::wire::{
    Button, Control, Display, Geometry, MAX_DISPLAYS, Modifiers, Pointer, Stamp, StopReason,
    VERSION,
};

/// Something the host injects into the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Move { display_id: u32, x: u16, y: u16 },
    Key { key: u16, down: bool },
    Button { button: Button, down: bool },
    Scroll { dx: i16, dy: i16 },
}

/// What the host must show while a device is connected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Indicator {
    Hidden,
    Viewing { device: String },
    Controlling { device: String },
}

/// Why a call or a viewer message had no effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Another connection is active.
    Busy,
    NotConnected,
    WrongSession,
    /// The sequence number was already passed.
    Stale,
    /// Made for another layout, or the viewer has not yet confirmed the current one.
    Geometry,
    Display,
    ViewOnly,
    /// The screen is locked, on the secure desktop, or the viewer is in the background.
    Paused,
    /// A host-to-viewer message arrived from the viewer.
    Unexpected,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Busy => "another device is connected",
            Self::NotConnected => "not connected",
            Self::WrongSession => "another session",
            Self::Stale => "stale sequence",
            Self::Geometry => "stale geometry",
            Self::Display => "another display",
            Self::ViewOnly => "view only",
            Self::Paused => "paused",
            Self::Unexpected => "unexpected message",
        })
    }
}

impl std::error::Error for Refused {}

/// The effect of one accepted message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effect {
    pub inputs: Vec<Input>,
    pub reply: Option<Control>,
}

impl Effect {
    fn inputs(inputs: Vec<Input>) -> Self {
        Self {
            inputs,
            reply: None,
        }
    }
}

#[derive(Debug)]
struct Peer {
    device: String,
    session_gen: u32,
    control: bool,
    backgrounded: bool,
    confirmed: bool,
    control_seq: u64,
    pointer_seq: u64,
    keys: BTreeSet<u16>,
    buttons: BTreeSet<Button>,
}

impl Peer {
    fn release(&mut self) -> Vec<Input> {
        let buttons = std::mem::take(&mut self.buttons);
        let keys = std::mem::take(&mut self.keys);
        // Buttons first, so a modified drag ends while its modifiers are still down; then keys in
        // usage order, which releases ordinary keys before the modifiers (0xE0 and up).
        buttons
            .into_iter()
            .map(|button| Input::Button {
                button,
                down: false,
            })
            .chain(keys.into_iter().map(|key| Input::Key { key, down: false }))
            .collect()
    }
}

/// The host side of remote desktop access.
#[derive(Debug)]
pub struct Session {
    geometry: Geometry,
    last_gen: u32,
    locked: bool,
    secure_desktop: bool,
    peer: Option<Peer>,
}

impl Session {
    /// The first display is shown until the viewer switches.
    pub fn new(mut displays: Vec<Display>) -> Self {
        displays.truncate(MAX_DISPLAYS);
        Self {
            geometry: Geometry {
                epoch: 1,
                selected: displays.first().map_or(0, |d| d.id),
                displays,
            },
            last_gen: 0,
            locked: false,
            secure_desktop: false,
            peer: None,
        }
    }

    pub fn geometry(&self) -> &Geometry {
        &self.geometry
    }

    /// Starts a view-only session for a device the host has already authenticated and allowed to
    /// view. Returns the `Hello` to send.
    pub fn connect(&mut self, device: &str) -> Result<Control, Refused> {
        if self.peer.is_some() {
            return Err(Refused::Busy);
        }
        self.last_gen = self.last_gen.wrapping_add(1);
        self.peer = Some(Peer {
            device: device.to_owned(),
            session_gen: self.last_gen,
            control: false,
            backgrounded: false,
            confirmed: false,
            control_seq: 0,
            pointer_seq: 0,
            keys: BTreeSet::new(),
            buttons: BTreeSet::new(),
        });
        Ok(Control::Hello {
            version: VERSION,
            session_gen: self.last_gen,
            geometry: self.geometry.clone(),
        })
    }

    /// Gives the connected session the control lease, after an explicit owner grant.
    pub fn grant_control(&mut self, session_gen: u32) -> Result<(), Refused> {
        let paused = self.locked || self.secure_desktop;
        let peer = self.peer.as_mut().ok_or(Refused::NotConnected)?;
        if peer.session_gen != session_gen {
            return Err(Refused::WrongSession);
        }
        if paused || peer.backgrounded {
            return Err(Refused::Paused);
        }
        peer.control = true;
        Ok(())
    }

    /// Takes the control lease back; viewing continues. Also the call for an expired lease.
    pub fn end_control(&mut self) -> Vec<Input> {
        match self.peer.as_mut() {
            Some(peer) => {
                peer.control = false;
                peer.release()
            }
            None => Vec::new(),
        }
    }

    /// Local Stop, revocation, expiry or budget trip: ends the session. Returns the releases and the
    /// notice to send before closing the connection.
    pub fn stop(&mut self, reason: StopReason) -> Effect {
        match self.peer.take() {
            Some(mut peer) => Effect {
                inputs: peer.release(),
                reply: Some(Control::Stop {
                    session_gen: peer.session_gen,
                    reason,
                }),
            },
            None => Effect::default(),
        }
    }

    /// The connection of `session_gen` was lost. A late report about an older one is ignored.
    pub fn disconnected(&mut self, session_gen: u32) -> Vec<Input> {
        match self.peer.take_if(|p| p.session_gen == session_gen) {
            Some(mut peer) => peer.release(),
            None => Vec::new(),
        }
    }

    /// The displays changed. Held input is released and input waits for the viewer to confirm the
    /// new layout. If the shown display is gone, the control lease ends too.
    pub fn displays_changed(&mut self, mut displays: Vec<Display>) -> Effect {
        displays.truncate(MAX_DISPLAYS);
        let kept = displays.iter().any(|d| d.id == self.geometry.selected);
        if !kept {
            self.geometry.selected = displays.first().map_or(0, |d| d.id);
            if let Some(peer) = self.peer.as_mut() {
                peer.control = false;
            }
        }
        self.geometry.displays = displays;
        self.new_layout()
    }

    fn new_layout(&mut self) -> Effect {
        self.geometry.epoch = self.geometry.epoch.wrapping_add(1);
        let Some(peer) = self.peer.as_mut() else {
            return Effect::default();
        };
        peer.confirmed = false;
        Effect {
            inputs: peer.release(),
            reply: Some(Control::Geometry {
                session_gen: peer.session_gen,
                geometry: self.geometry.clone(),
            }),
        }
    }

    /// The screen locked or unlocked. Locking ends the control lease.
    pub fn set_locked(&mut self, locked: bool) -> Vec<Input> {
        self.locked = locked;
        if locked {
            self.end_control()
        } else {
            Vec::new()
        }
    }

    /// The secure desktop (elevation prompt, sign-in) appeared or left. It ends the control lease.
    pub fn set_secure_desktop(&mut self, secure: bool) -> Vec<Input> {
        self.secure_desktop = secure;
        if secure {
            self.end_control()
        } else {
            Vec::new()
        }
    }

    /// Whether the host may capture and send frames now.
    pub fn frames_allowed(&self) -> bool {
        !self.locked
            && !self.secure_desktop
            && !self.geometry.displays.is_empty()
            && self.peer.as_ref().is_some_and(|p| !p.backgrounded)
    }

    pub fn indicator(&self) -> Indicator {
        match &self.peer {
            None => Indicator::Hidden,
            Some(p) if p.control => Indicator::Controlling {
                device: p.device.clone(),
            },
            Some(p) => Indicator::Viewing {
                device: p.device.clone(),
            },
        }
    }

    /// Applies a `pointer` channel message.
    pub fn pointer(&mut self, message: Pointer) -> Result<Input, Refused> {
        let paused = self.locked || self.secure_desktop;
        let peer = self.peer.as_mut().ok_or(Refused::NotConnected)?;
        if peer.session_gen != message.session_gen {
            return Err(Refused::WrongSession);
        }
        if paused || peer.backgrounded {
            return Err(Refused::Paused);
        }
        if !peer.control {
            return Err(Refused::ViewOnly);
        }
        // The message has no epoch: a move counts only if it is newer than the reliable message
        // that confirmed the current layout, and newer than every message already applied.
        if !peer.confirmed {
            return Err(Refused::Geometry);
        }
        if message.seq <= peer.pointer_seq.max(peer.control_seq) {
            return Err(Refused::Stale);
        }
        if message.display_id != self.geometry.selected {
            return Err(Refused::Display);
        }
        peer.pointer_seq = message.seq;
        Ok(Input::Move {
            display_id: message.display_id,
            x: message.norm_x,
            y: message.norm_y,
        })
    }

    /// Applies a `control` channel message from the viewer.
    pub fn control(&mut self, message: Control) -> Result<Effect, Refused> {
        match message {
            Control::Hello { .. }
            | Control::Geometry { .. }
            | Control::ControlState { .. }
            | Control::Unchanged { .. } => Err(Refused::Unexpected),
            // Granting stays the host app's explicit `grant_control` call.
            Control::ControlRequest { session_gen } => {
                self.peer_of(session_gen)?;
                Ok(Effect::default())
            }
            Control::ControlRelease { session_gen } => {
                self.peer_of(session_gen)?;
                Ok(Effect::inputs(self.end_control()))
            }
            Control::Stop { session_gen, .. } => {
                self.peer_of(session_gen)?;
                Ok(Effect::inputs(self.disconnected(session_gen)))
            }
            Control::Background {
                session_gen,
                backgrounded,
            } => {
                let peer = self.peer_of(session_gen)?;
                peer.backgrounded = backgrounded;
                peer.confirmed = false;
                Ok(Effect::inputs(peer.release()))
            }
            Control::GeometryAck { stamp } => {
                self.accept(stamp)?;
                Ok(Effect::default())
            }
            Control::SwitchDisplay { stamp, target } => {
                self.accept(stamp)?;
                if !self.geometry.displays.iter().any(|d| d.id == target) {
                    return Err(Refused::Display);
                }
                self.geometry.selected = target;
                Ok(self.new_layout())
            }
            Control::Key { stamp, key, down } => {
                let peer = self.accept_input(stamp)?;
                let known = if down {
                    peer.keys.insert(key);
                    true
                } else {
                    peer.keys.remove(&key)
                };
                Ok(Effect::inputs(if known {
                    vec![Input::Key { key, down }]
                } else {
                    Vec::new()
                }))
            }
            Control::Button {
                stamp,
                button,
                down,
                x,
                y,
            } => {
                let peer = self.accept_input(stamp)?;
                let known = if down {
                    peer.buttons.insert(button)
                } else {
                    peer.buttons.remove(&button)
                };
                let mut inputs = Vec::new();
                if known {
                    inputs.push(Input::Move {
                        display_id: stamp.display_id,
                        x,
                        y,
                    });
                    inputs.push(Input::Button { button, down });
                }
                Ok(Effect::inputs(inputs))
            }
            Control::Scroll {
                stamp,
                x,
                y,
                dx,
                dy,
            } => {
                self.accept_input(stamp)?;
                Ok(Effect::inputs(vec![
                    Input::Move {
                        display_id: stamp.display_id,
                        x,
                        y,
                    },
                    Input::Scroll { dx, dy },
                ]))
            }
            Control::Modifiers { stamp, held } => {
                let peer = self.accept_input(stamp)?;
                Ok(Effect::inputs(release_modifiers(&mut peer.keys, held)))
            }
        }
    }

    fn peer_of(&mut self, session_gen: u32) -> Result<&mut Peer, Refused> {
        let peer = self.peer.as_mut().ok_or(Refused::NotConnected)?;
        if peer.session_gen != session_gen {
            return Err(Refused::WrongSession);
        }
        Ok(peer)
    }

    /// Checks the stamp of a reliable message and records its sequence.
    fn accept(&mut self, stamp: Stamp) -> Result<&mut Peer, Refused> {
        let paused = self.locked || self.secure_desktop;
        let epoch = self.geometry.epoch;
        let selected = self.geometry.selected;
        let peer = self.peer_of(stamp.session_gen)?;
        if stamp.seq <= peer.control_seq {
            return Err(Refused::Stale);
        }
        peer.control_seq = stamp.seq;
        if paused || peer.backgrounded {
            return Err(Refused::Paused);
        }
        if stamp.geometry_epoch != epoch {
            return Err(Refused::Geometry);
        }
        if stamp.display_id != selected {
            return Err(Refused::Display);
        }
        peer.confirmed = true;
        Ok(peer)
    }

    fn accept_input(&mut self, stamp: Stamp) -> Result<&mut Peer, Refused> {
        let peer = self.accept(stamp)?;
        if !peer.control {
            return Err(Refused::ViewOnly);
        }
        Ok(peer)
    }
}

/// Releases held modifier keys the viewer no longer holds. A snapshot never presses a key.
fn release_modifiers(keys: &mut BTreeSet<u16>, held: Modifiers) -> Vec<Input> {
    // HID usages 0xE0..=0xE7: control, shift, alt, meta, left then right.
    let down = [held.control, held.shift, held.alt, held.meta];
    let gone: Vec<u16> = keys
        .range(0xE0..=0xE7)
        .copied()
        .filter(|key| !down[usize::from((key - 0xE0) % 4)])
        .collect();
    gone.into_iter()
        .map(|key| {
            keys.remove(&key);
            Input::Key { key, down: false }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIFT: u16 = 0xE1;
    const A: u16 = 0x04;

    fn display(id: u32) -> Display {
        Display {
            id,
            width: 1920,
            height: 1080,
            scale_percent: 100,
        }
    }

    fn connect(session: &mut Session) -> u32 {
        match session.connect("phone") {
            Ok(Control::Hello { session_gen, .. }) => session_gen,
            other => panic!("no hello: {other:?}"),
        }
    }

    fn stamp(session: &Session, session_gen: u32, seq: u64) -> Stamp {
        Stamp {
            session_gen,
            geometry_epoch: session.geometry().epoch,
            display_id: session.geometry().selected,
            seq,
        }
    }

    fn click(stamp: Stamp) -> Control {
        Control::Button {
            stamp,
            button: Button::Left,
            down: true,
            x: 10,
            y: 20,
        }
    }

    fn key(stamp: Stamp, key: u16) -> Control {
        Control::Key {
            stamp,
            key,
            down: true,
        }
    }

    fn pointer(session_gen: u32, seq: u64) -> Pointer {
        Pointer {
            seq,
            session_gen,
            display_id: 1,
            norm_x: 5,
            norm_y: 5,
        }
    }

    #[test]
    fn view_only_until_granted_and_one_device() {
        let mut s = Session::new(vec![display(1)]);
        let generation = connect(&mut s);
        let at = stamp(&s, generation, 1);
        assert_eq!(s.control(click(at)), Err(Refused::ViewOnly));
        assert_eq!(s.connect("other"), Err(Refused::Busy));
        assert!(s.frames_allowed());
        assert_eq!(s.grant_control(generation), Ok(()));
        assert!(matches!(s.indicator(), Indicator::Controlling { .. }));
    }

    #[test]
    fn interruption_releases_exactly_what_is_held() {
        let mut s = Session::new(vec![display(1)]);
        let generation = connect(&mut s);
        assert_eq!(s.grant_control(generation), Ok(()));
        for (seq, code) in [(1, SHIFT), (2, A)] {
            let at = stamp(&s, generation, seq);
            assert!(s.control(key(at, code)).is_ok());
        }
        let at = stamp(&s, generation, 3);
        assert!(s.control(click(at)).is_ok());
        let up = |key| Input::Key { key, down: false };
        let button = Input::Button {
            button: Button::Left,
            down: false,
        };
        assert_eq!(s.set_locked(true), vec![button, up(A), up(SHIFT)]);
        assert!(!s.frames_allowed());
        assert_eq!(s.disconnected(generation), Vec::new());
        assert_eq!(s.indicator(), Indicator::Hidden);
    }

    #[test]
    fn a_click_or_move_from_before_a_layout_change_is_dropped() {
        let mut s = Session::new(vec![display(1)]);
        let generation = connect(&mut s);
        assert_eq!(s.grant_control(generation), Ok(()));
        let old = stamp(&s, generation, 2);
        s.displays_changed(vec![display(1)]);
        assert_eq!(s.control(click(old)), Err(Refused::Geometry));
        assert_eq!(s.pointer(pointer(generation, 3)), Err(Refused::Geometry));
        let ack = stamp(&s, generation, 4);
        assert!(s.control(Control::GeometryAck { stamp: ack }).is_ok());
        assert_eq!(s.pointer(pointer(generation, 3)), Err(Refused::Stale));
        assert!(s.pointer(pointer(generation, 5)).is_ok());
    }

    #[test]
    fn nothing_from_an_old_connection_is_replayed() {
        let mut s = Session::new(vec![display(1)]);
        let first = connect(&mut s);
        assert_eq!(s.grant_control(first), Ok(()));
        let old = stamp(&s, first, 1);
        assert!(s.control(key(old, A)).is_ok());
        assert_eq!(s.disconnected(first).len(), 1);
        let second = connect(&mut s);
        assert_eq!(s.control(key(old, A)), Err(Refused::WrongSession));
        assert_eq!(s.pointer(pointer(first, 9)), Err(Refused::WrongSession));
        assert_eq!(
            s.indicator(),
            Indicator::Viewing {
                device: "phone".to_owned()
            }
        );
        assert_ne!(first, second);
    }

    #[test]
    fn background_stops_frames_and_input() {
        let mut s = Session::new(vec![display(1)]);
        let generation = connect(&mut s);
        assert_eq!(s.grant_control(generation), Ok(()));
        let at = stamp(&s, generation, 1);
        assert!(s.control(key(at, A)).is_ok());
        let hidden = Control::Background {
            session_gen: generation,
            backgrounded: true,
        };
        assert_eq!(s.control(hidden).map(|e| e.inputs.len()), Ok(1));
        assert!(!s.frames_allowed());
        let at = stamp(&s, generation, 2);
        assert_eq!(s.control(key(at, A)), Err(Refused::Paused));
    }
}
