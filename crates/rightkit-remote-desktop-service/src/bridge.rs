//! The socket to the process that captures the screen and takes input. Each message is one tag
//! byte, a little-endian `u32` length and the payload.

use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rightkit_remote_desktop_session::{
    Button, CaptureParams, Display, FrameSink, Input, ScreenHost,
};
use serde_json::{Value, json};

use crate::keys::mac_key_code;

const MAX_MESSAGE: usize = 8 * 1024 * 1024;

/// Engine to screen process.
pub(crate) const START: u8 = 1;
pub(crate) const STOP: u8 = 2;
pub(crate) const KEYFRAME: u8 = 3;
pub(crate) const BITRATE: u8 = 4;
pub(crate) const INPUT: u8 = 5;
pub(crate) const BANNER: u8 = 6;

/// Screen process to engine.
pub(crate) const DISPLAYS: u8 = 65;
pub(crate) const FRAME: u8 = 66;
pub(crate) const STOP_PRESSED: u8 = 67;
pub(crate) const ALLOW_CONTROL: u8 = 68;
pub(crate) const END_CONTROL: u8 = 69;
pub(crate) const LOCKED: u8 = 70;

/// What the screen process told the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FromScreen {
    Stop,
    AllowControl,
    EndControl,
    Locked(bool),
    DisplaysChanged,
}

#[derive(Default)]
struct Shared {
    displays: Vec<Display>,
    sink: Option<FrameSink>,
    told: Vec<FromScreen>,
    gone: bool,
}

fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One attached screen process.
#[derive(Clone)]
pub(crate) struct Screen {
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    shared: Arc<Mutex<Shared>>,
    pointer: (u16, u16),
}

pub(crate) fn read_message(reader: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0; 5];
    reader.read_exact(&mut head)?;
    let length = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if length > MAX_MESSAGE {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    let mut payload = vec![0; length];
    reader.read_exact(&mut payload)?;
    Ok((head[0], payload))
}

fn displays(payload: &[u8]) -> Vec<Display> {
    let Ok(Value::Array(rows)) = serde_json::from_slice(payload) else {
        return Vec::new();
    };
    let number = |row: &Value, key: &str| row[key].as_u64().and_then(|n| u32::try_from(n).ok());
    rows.iter()
        .filter_map(|row| {
            Some(Display {
                id: number(row, "id")?,
                width: number(row, "width")?,
                height: number(row, "height")?,
                scale_percent: u16::try_from(number(row, "scalePercent")?).ok()?,
            })
        })
        .collect()
}

fn take(shared: &Mutex<Shared>, tag: u8, payload: Vec<u8>) {
    let mut shared = lock(shared);
    match tag {
        DISPLAYS => {
            shared.displays = displays(&payload);
            shared.told.push(FromScreen::DisplaysChanged);
        }
        FRAME => {
            if let (Some(sink), Some((time, data))) =
                (shared.sink.as_ref(), payload.split_first_chunk::<8>())
            {
                sink.send(
                    data.to_vec(),
                    Duration::from_micros(u64::from_le_bytes(*time)),
                );
            }
        }
        STOP_PRESSED => shared.told.push(FromScreen::Stop),
        ALLOW_CONTROL => shared.told.push(FromScreen::AllowControl),
        END_CONTROL => shared.told.push(FromScreen::EndControl),
        LOCKED => shared
            .told
            .push(FromScreen::Locked(payload.first() != Some(&0))),
        _ => {}
    }
}

impl Screen {
    /// Reads `reader` on its own thread until it closes.
    pub(crate) fn attach(
        mut reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
    ) -> io::Result<Self> {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let theirs = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("remote-desktop-screen".to_owned())
            .spawn(move || {
                while let Ok((tag, payload)) = read_message(&mut reader) {
                    take(&theirs, tag, payload);
                }
                let mut shared = lock(&theirs);
                shared.gone = true;
                shared.told.push(FromScreen::Stop);
            })?;
        Ok(Self {
            writer: Arc::new(Mutex::new(Box::new(writer))),
            shared,
            pointer: (0, 0),
        })
    }

    pub(crate) fn ready(&self) -> bool {
        let shared = lock(&self.shared);
        !shared.gone && !shared.displays.is_empty()
    }

    pub(crate) fn drain(&self) -> Vec<FromScreen> {
        std::mem::take(&mut lock(&self.shared).told)
    }

    pub(crate) fn write(&self, tag: u8, payload: &[u8]) -> bool {
        let Ok(length) = u32::try_from(payload.len()) else {
            return false;
        };
        let mut writer = lock(&self.writer);
        let sent = writer
            .write_all(&[tag])
            .and_then(|()| writer.write_all(&length.to_le_bytes()))
            .and_then(|()| writer.write_all(payload))
            .and_then(|()| writer.flush());
        sent.is_ok()
    }

    fn input(&self, message: &Value) {
        self.write(INPUT, message.to_string().as_bytes());
    }
}

impl ScreenHost for Screen {
    fn geometry(&mut self) -> Vec<Display> {
        lock(&self.shared).displays.clone()
    }

    fn start(&mut self, display: u32, params: CaptureParams, frames: FrameSink) -> bool {
        lock(&self.shared).sink = Some(frames);
        let message = json!({ "display": display, "bitrate": params.bitrate });
        self.write(START, message.to_string().as_bytes())
    }

    fn stop(&mut self) {
        lock(&self.shared).sink = None;
        self.write(STOP, &[]);
    }

    fn keyframe(&mut self) {
        self.write(KEYFRAME, &[]);
    }

    fn set_bitrate(&mut self, bits_per_second: u32) {
        self.write(BITRATE, &bits_per_second.to_le_bytes());
    }

    fn inject(&mut self, input: Input) {
        let at = |(x, y): (u16, u16)| (f64::from(x) / 65535.0, f64::from(y) / 65535.0);
        match input {
            Input::Move { x, y, .. } => {
                self.pointer = (x, y);
                let (x, y) = at(self.pointer);
                self.input(&json!({ "kind": "move", "x": x, "y": y }));
            }
            Input::Key { key, down } => {
                let code = mac_key_code(key);
                self.input(&json!({ "kind": "key", "usage": key, "code": code, "down": down }));
            }
            Input::Button { button, down } => {
                let (x, y) = at(self.pointer);
                let button = match button {
                    Button::Left => 0,
                    Button::Right => 1,
                    Button::Middle => 2,
                };
                self.input(
                    &json!({ "kind": "button", "button": button, "down": down, "x": x, "y": y }),
                );
            }
            Input::Scroll { dx, dy } => {
                self.input(&json!({ "kind": "scroll", "dx": dx, "dy": dy }));
            }
        }
    }
}
