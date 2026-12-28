//! Windows host side of an interactive remote desktop: one chosen monitor of the console session, captured, encoded to
//! H.264 Annex B access units and controlled by injected keyboard and pointer input.

pub mod annexb;
#[cfg(windows)]
mod banner;
pub mod geometry;
pub mod input;
pub mod nv12;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use crate::banner::Banner;
#[cfg(windows)]
pub use crate::windows::{monitors, Session};

#[cfg(not(windows))]
mod unsupported;
#[cfg(not(windows))]
pub use crate::unsupported::{monitors, Banner, Session};

pub use crate::geometry::{Monitor, Rect};
pub use crate::input::{Button, Input, Refusal};

/// What to capture and how to encode it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// [`Monitor::name`] of the display the user chose.
    pub monitor: String,
    pub fps: u32,
    pub bitrate_bps: u32,
}

/// Delivered to the session's sink on the session's own thread, which must return quickly and must not stop the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// One encoded picture.
    AccessUnit {
        data: Vec<u8>,
        keyframe: bool,
        timestamp_us: u64,
        generation: u32,
    },
    /// The captured display's size, place or DPI. Sent at start and after every change.
    Geometry { monitor: Monitor, generation: u32 },
    /// The lock screen or secure desktop took over (`true`) or left (`false`).
    Protected(bool),
    /// The session is over. Nothing follows.
    Ended(EndReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndReason {
    Stopped,
    DisplayGone,
    ConsoleLost,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Unsupported,
    NotConsoleSession,
    NoSuchMonitor,
    NoHardwareEncoder,
    Refused(Refusal),
    /// The system accepted fewer input events than were sent.
    NotInjected,
    Failed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unsupported => f.write_str("remote desktop is not supported on this system"),
            Error::NotConsoleSession => f.write_str("this process is not in the console session"),
            Error::NoSuchMonitor => f.write_str("the chosen monitor is not attached"),
            Error::NoHardwareEncoder => f.write_str("no hardware H.264 encoder is usable"),
            Error::Refused(why) => write!(f, "input refused: {why:?}"),
            Error::NotInjected => f.write_str("the system blocked the input"),
            Error::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {}
