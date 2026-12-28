//! Messages of the `control` (ordered, reliable) and `pointer` (unordered, no retransmit) data channels.
//!
//! Coordinates are normalised to the selected display: 0 is the left or top edge and 65535 the right
//! or bottom edge. Keys are USB HID keyboard-page usage ids. `seq` is one counter the viewer raises
//! for every message it sends on either channel, starting above 0.

use serde::{Deserialize, Serialize};

/// Protocol version announced in [`Control::Hello`].
pub const VERSION: u16 = 1;
/// Largest `control` message that is decoded.
pub const MAX_CONTROL_BYTES: usize = 4096;
/// Largest display list in a geometry.
pub const MAX_DISPLAYS: usize = 8;
/// Exact length of an encoded [`Pointer`].
pub const POINTER_BYTES: usize = 20;
/// Lowest accepted key usage id.
pub const FIRST_KEY: u16 = 0x04;
/// Highest accepted key usage id (right meta).
pub const LAST_KEY: u16 = 0xE7;

/// One host display.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Display {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub scale_percent: u16,
}

/// The displays of the host, the one being shown, and the epoch that names this layout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Geometry {
    pub epoch: u32,
    pub selected: u32,
    pub displays: Vec<Display>,
}

/// What every viewer message is checked against.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub session_gen: u32,
    pub geometry_epoch: u32,
    pub display_id: u32,
    pub seq: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// Modifiers the viewer holds right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modifiers {
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
}

/// Why a session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    LocalStop,
    ViewerStop,
    Revoked,
    Expired,
    Budget,
}

/// A `control` channel message. `Hello`, `Geometry`, `ControlState` and a host `Stop` go to the
/// viewer; the rest come from it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Control {
    Hello {
        version: u16,
        session_gen: u32,
        geometry: Geometry,
    },
    Geometry {
        session_gen: u32,
        geometry: Geometry,
    },
    /// The viewer now shows the layout named in the stamp; pointer moves are accepted after it.
    GeometryAck {
        stamp: Stamp,
    },
    SwitchDisplay {
        stamp: Stamp,
        target: u32,
    },
    Key {
        stamp: Stamp,
        key: u16,
        down: bool,
    },
    Button {
        stamp: Stamp,
        button: Button,
        down: bool,
        x: u16,
        y: u16,
    },
    Scroll {
        stamp: Stamp,
        x: u16,
        y: u16,
        dx: i16,
        dy: i16,
    },
    Modifiers {
        stamp: Stamp,
        held: Modifiers,
    },
    Background {
        session_gen: u32,
        backgrounded: bool,
    },
    /// The viewer asks for the control lease. The host app decides.
    ControlRequest {
        session_gen: u32,
    },
    /// The viewer gives the control lease back.
    ControlRelease {
        session_gen: u32,
    },
    /// Host to viewer: whether the viewer now holds the control lease.
    ControlState {
        session_gen: u32,
        granted: bool,
    },
    /// Host to viewer: capture runs and the display has not changed since the last picture.
    Unchanged {
        session_gen: u32,
    },
    Stop {
        session_gen: u32,
        reason: StopReason,
    },
}

/// A message that was not accepted by the decoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    TooLarge,
    Length,
    Malformed,
    OutOfRange,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "message too large",
            Self::Length => "wrong message length",
            Self::Malformed => "malformed message",
            Self::OutOfRange => "value out of range",
        })
    }
}

impl std::error::Error for DecodeError {}

impl Control {
    pub fn encode(&self) -> Result<Vec<u8>, DecodeError> {
        serde_json::to_vec(self).map_err(|_| DecodeError::Malformed)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        if bytes.len() > MAX_CONTROL_BYTES {
            return Err(DecodeError::TooLarge);
        }
        let message: Self = serde_json::from_slice(bytes).map_err(|_| DecodeError::Malformed)?;
        let in_range = match &message {
            Self::Hello { geometry, .. } | Self::Geometry { geometry, .. } => {
                geometry.displays.len() <= MAX_DISPLAYS
            }
            Self::Key { key, .. } => (FIRST_KEY..=LAST_KEY).contains(key),
            _ => true,
        };
        if in_range {
            Ok(message)
        } else {
            Err(DecodeError::OutOfRange)
        }
    }
}

/// The latest cursor position, sent on the `pointer` channel as 20 big-endian bytes in field order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pointer {
    pub seq: u64,
    pub session_gen: u32,
    pub display_id: u32,
    pub norm_x: u16,
    pub norm_y: u16,
}

impl Pointer {
    pub fn encode(&self) -> [u8; POINTER_BYTES] {
        let mut out = [0; POINTER_BYTES];
        out[0..8].copy_from_slice(&self.seq.to_be_bytes());
        out[8..12].copy_from_slice(&self.session_gen.to_be_bytes());
        out[12..16].copy_from_slice(&self.display_id.to_be_bytes());
        out[16..18].copy_from_slice(&self.norm_x.to_be_bytes());
        out[18..20].copy_from_slice(&self.norm_y.to_be_bytes());
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let b: &[u8; POINTER_BYTES] = bytes.try_into().map_err(|_| DecodeError::Length)?;
        Ok(Self {
            seq: u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
            session_gen: u32::from_be_bytes([b[8], b[9], b[10], b[11]]),
            display_id: u32::from_be_bytes([b[12], b[13], b[14], b[15]]),
            norm_x: u16::from_be_bytes([b[16], b[17]]),
            norm_y: u16::from_be_bytes([b[18], b[19]]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoding_is_bounded() {
        let pointer = Pointer {
            seq: 7,
            session_gen: 2,
            display_id: 3,
            norm_x: 1,
            norm_y: u16::MAX,
        };
        assert_eq!(Pointer::decode(&pointer.encode()), Ok(pointer));
        assert_eq!(Pointer::decode(&[0; 21]), Err(DecodeError::Length));
        let big = vec![b' '; MAX_CONTROL_BYTES + 1];
        assert_eq!(Control::decode(&big), Err(DecodeError::TooLarge));
        let key = br#"{"type":"key","stamp":{"session_gen":1,"geometry_epoch":1,"display_id":1,"seq":1},"key":65535,"down":true}"#;
        assert_eq!(Control::decode(key), Err(DecodeError::OutOfRange));
    }
}
