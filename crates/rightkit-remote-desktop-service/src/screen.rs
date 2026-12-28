//! The screen process on Windows: it connects to the engine over loopback, captures, injects and
//! shows the banner. The engine writes the port and a token to a file only this user can read.

use std::fs;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rightkit_remote_desktop_win::{
    Banner, Button, Config, EndReason, Event, Input, Monitor, Session, monitors,
};
use serde_json::{Value, json};

use crate::Desktop;
use crate::bridge::{
    ALLOW_CONTROL, BANNER, BITRATE, DISPLAYS, END_CONTROL, FRAME, INPUT, KEYFRAME, LOCKED, START,
    STOP, STOP_PRESSED, read_message,
};
use crate::keys::scan_code;

const TOKEN: usize = 32;
const FRAMES_PER_SECOND: u32 = 30;
const DEFAULT_BITRATE: u32 = 4_000_000;
const AGAIN: Duration = Duration::from_secs(3);
const LOOK: Duration = Duration::from_secs(1);
const SLOW: Duration = Duration::from_secs(5);

/// The banner's words. `viewing`, `controlling` and `asks` name the device with `{}`.
#[derive(Clone, Debug, Default)]
pub struct Words {
    /// A device sees the screen.
    pub viewing: String,
    /// A device controls the computer.
    pub controlling: String,
    /// A device asks for control.
    pub asks: String,
    /// The button that gives control.
    pub allow: String,
    /// The button that takes control back.
    pub end_control: String,
    /// The button that ends the session.
    pub stop: String,
}

type Writer = Arc<Mutex<TcpStream>>;

fn send(writer: &Writer, tag: u8, payload: &[u8]) -> bool {
    let Ok(length) = u32::try_from(payload.len()) else {
        return false;
    };
    let mut message = Vec::with_capacity(payload.len() + 5);
    message.push(tag);
    message.extend_from_slice(&length.to_le_bytes());
    message.extend_from_slice(payload);
    writer
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .write_all(&message)
        .is_ok()
}

/// Listens on loopback and attaches a screen process that knows the token written to `endpoint`.
///
/// # Errors
/// When the port or the file cannot be made.
pub fn listen_local(desktop: Arc<Desktop>, endpoint: &Path) -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let mut token = [0; TOKEN];
    getrandom::fill(&mut token).map_err(|_| io::Error::from(io::ErrorKind::Other))?;
    let text =
        json!({ "port": listener.local_addr()?.port(), "token": token.to_vec() }).to_string();
    // Owner-only on Windows too: the token gives the screen, so the folder's ACL is not enough.
    rightkit_fs::atomic_write_with_options(
        endpoint,
        rightkit_fs::AtomicWriteOptions {
            create_parents: false,
            durable: false,
            privacy: rightkit_fs::Privacy::OwnerOnly,
            ..Default::default()
        },
        |file| file.write_all(text.as_bytes()),
    )
    .map_err(io::Error::other)?;
    std::thread::Builder::new()
        .name("remote-desktop-listen".to_owned())
        .spawn(move || {
            for mut stream in listener.incoming().map_while(Result::ok) {
                let mut given = [0; TOKEN];
                let known = stream.set_read_timeout(Some(SLOW)).is_ok()
                    && stream.read_exact(&mut given).is_ok()
                    && given == token
                    && stream.set_read_timeout(None).is_ok()
                    && stream.set_write_timeout(Some(SLOW)).is_ok();
                if !known {
                    continue;
                }
                if let Ok(reader) = stream.try_clone() {
                    // A screen process that cannot be read is dropped; it connects again.
                    let _ = desktop.attach(reader, stream);
                }
            }
        })?;
    Ok(())
}

fn connect(endpoint: &Path) -> Option<TcpStream> {
    let text: Value = serde_json::from_slice(&fs::read(endpoint).ok()?).ok()?;
    let port = u16::try_from(text["port"].as_u64()?).ok()?;
    let token: Vec<u8> = serde_json::from_value(text["token"].clone()).ok()?;
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).ok()?;
    stream.set_write_timeout(Some(SLOW)).ok()?;
    stream.write_all(&token).ok()?;
    Some(stream)
}

/// A number for a display that survives others being plugged and unplugged.
fn display_id(name: &str) -> u32 {
    name.bytes().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

fn describe(list: &[Monitor]) -> Vec<u8> {
    let rows: Vec<Value> = list
        .iter()
        .map(|m| {
            json!({
                "id": display_id(&m.name),
                "width": m.rect.width,
                "height": m.rect.height,
                "scalePercent": m.dpi * 100 / 96,
            })
        })
        .collect();
    Value::Array(rows).to_string().into_bytes()
}

/// Ends what is running before the next one starts.
fn end<T>(_running: Option<T>) {}

/// The engine stops capture when the screen locks, but the running capture is what sees the
/// unlock. A protected one therefore stays, sending no picture, until the next start or the
/// session's end.
fn stop_capture<T>(running: &mut Option<T>, protected: bool) {
    if !protected {
        *running = None;
    }
}

/// Sends the display list now and again whenever it changes, until the connection ends.
fn watch_displays(writer: &Writer, open: &AtomicBool) {
    let mut told = Vec::new();
    while open.load(Ordering::Relaxed) {
        let now = describe(&monitors().unwrap_or_default());
        if now != told && send(writer, DISPLAYS, &now) {
            told = now;
        }
        std::thread::sleep(LOOK);
    }
}

/// What one input message from the engine does on Windows.
fn inputs(message: &Value) -> Vec<Input> {
    let number = |key: &str| message[key].as_f64().unwrap_or(0.0);
    let down = message["down"].as_bool().unwrap_or(false);
    let place = Input::Move {
        x: number("x"),
        y: number("y"),
    };
    match message["kind"].as_str() {
        Some("move") => vec![place],
        Some("button") => {
            let button = match message["button"].as_u64() {
                Some(1) => Button::Right,
                Some(2) => Button::Middle,
                _ => Button::Left,
            };
            vec![place, Input::Button { button, down }]
        }
        Some("scroll") => vec![Input::Scroll {
            dx: (number("dx") * 3.0) as i32,
            dy: (number("dy") * 3.0) as i32,
        }],
        Some("key") => message["usage"]
            .as_u64()
            .and_then(|u| u16::try_from(u).ok())
            .and_then(scan_code)
            .map(|(scan, extended)| Input::Key {
                scan,
                extended,
                down,
            })
            .into_iter()
            .collect(),
        _ => Vec::new(),
    }
}

fn banner(message: &Value, words: &Words, writer: &Writer) -> Option<Banner> {
    let controlling = match message["state"].as_str() {
        Some("controlling") => true,
        Some("viewing") => false,
        _ => return None,
    };
    let asking = !controlling && message["asking"].as_bool() == Some(true);
    let line = if controlling {
        &words.controlling
    } else if asking {
        &words.asks
    } else {
        &words.viewing
    };
    let mut buttons = Vec::new();
    if controlling {
        buttons.push((words.end_control.clone(), END_CONTROL));
    } else if asking {
        buttons.push((words.allow.clone(), ALLOW_CONTROL));
    }
    buttons.push((words.stop.clone(), STOP_PRESSED));
    let (labels, tags): (Vec<String>, Vec<u8>) = buttons.into_iter().unzip();
    let writer = Arc::clone(writer);
    let device = message["device"].as_str().unwrap_or_default();
    Banner::show(line.replace("{}", device), labels, move |index| {
        if let Some(tag) = tags.get(index) {
            send(&writer, *tag, &[]);
        }
    })
}

fn capture(
    message: &Value,
    writer: &Writer,
    generation: &Arc<AtomicU32>,
    protected: &Arc<AtomicBool>,
) -> Option<Session> {
    let wanted = message["display"].as_u64()?;
    let monitor = monitors()
        .ok()?
        .into_iter()
        .find(|m| u64::from(display_id(&m.name)) == wanted)?;
    let bitrate_bps = message["bitrate"]
        .as_u64()
        .and_then(|b| u32::try_from(b).ok())
        .unwrap_or(DEFAULT_BITRATE);
    let config = Config {
        monitor: monitor.name,
        fps: FRAMES_PER_SECOND,
        bitrate_bps,
    };
    let (writer, generation) = (Arc::clone(writer), Arc::clone(generation));
    let protected = Arc::clone(protected);
    Session::start(config, move |event| match event {
        Event::AccessUnit {
            data, timestamp_us, ..
        } => {
            let mut payload = timestamp_us.to_le_bytes().to_vec();
            payload.extend_from_slice(&data);
            send(&writer, FRAME, &payload);
        }
        Event::Geometry {
            generation: next, ..
        } => generation.store(next, Ordering::Relaxed),
        Event::Protected(locked) => {
            protected.store(locked, Ordering::Relaxed);
            send(&writer, LOCKED, &[u8::from(locked)]);
        }
        Event::Ended(EndReason::Stopped | EndReason::DisplayGone) => {}
        Event::Ended(_) => {
            send(&writer, STOP_PRESSED, &[]);
        }
    })
    .ok()
}

fn serve(stream: TcpStream, words: &Words) {
    let Ok(mut reader) = stream.try_clone() else {
        return;
    };
    let writer: Writer = Arc::new(Mutex::new(stream));
    let open = Arc::new(AtomicBool::new(true));
    let watcher = {
        let (writer, open) = (Arc::clone(&writer), Arc::clone(&open));
        std::thread::Builder::new()
            .name("remote-desktop-displays".to_owned())
            .spawn(move || watch_displays(&writer, &open))
    };
    let generation = Arc::new(AtomicU32::new(0));
    let protected = Arc::new(AtomicBool::new(false));
    let mut session: Option<Session> = None;
    let mut shown: Option<Banner> = None;
    while let Ok((tag, payload)) = read_message(&mut reader) {
        let message: Value = serde_json::from_slice(&payload).unwrap_or_default();
        match tag {
            START => {
                end(session.take());
                protected.store(false, Ordering::Relaxed);
                session = capture(&message, &writer, &generation, &protected);
                if session.is_none() {
                    send(&writer, STOP_PRESSED, &[]);
                }
            }
            STOP => stop_capture(&mut session, protected.load(Ordering::Relaxed)),
            KEYFRAME => {
                if let Some(session) = &session {
                    session.request_keyframe();
                }
            }
            BITRATE => {
                if let (Some(session), Ok(bytes)) = (&session, payload.as_slice().try_into()) {
                    session.set_bitrate(u32::from_le_bytes(bytes));
                }
            }
            INPUT => {
                if let Some(session) = &session {
                    for input in inputs(&message) {
                        // Refused on a protected desktop or stale geometry: dropped, never replayed.
                        let _ = session.input(generation.load(Ordering::Relaxed), input);
                    }
                }
            }
            BANNER => {
                if let Some(session) = &session {
                    session.set_control(message["state"] == "controlling");
                }
                end(shown.take());
                shown = banner(&message, words, &writer);
                // The session is over, so a capture kept for the unlock ends with it.
                if message["state"] == "hidden" {
                    end(session.take());
                }
            }
            _ => {}
        }
    }
    end(session);
    end(shown);
    open.store(false, Ordering::Relaxed);
    if let Ok(watcher) = watcher {
        // The watcher only ends its loop; there is nothing to report.
        let _ = watcher.join();
    }
}

/// Runs the screen process for as long as the app lives. Call on a thread of its own, in the
/// signed-in user's session.
pub fn run_screen(endpoint: &Path, words: &Words) -> ! {
    loop {
        if let Some(stream) = connect(endpoint) {
            serve(stream, words);
        }
        std::thread::sleep(AGAIN);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn only_the_owner_can_read_the_endpoint_file() {
        use std::os::unix::fs::PermissionsExt;

        let dir =
            std::env::temp_dir().join(format!("remote-desktop-screen-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let endpoint = dir.join("endpoint.json");
        // An earlier run or version may have left a file others can read.
        fs::write(&endpoint, "old").unwrap();
        fs::set_permissions(&endpoint, fs::Permissions::from_mode(0o644)).unwrap();
        listen_local(Arc::new(Desktop::default()), &endpoint).unwrap();
        let mode = fs::metadata(&endpoint).unwrap().permissions().mode();
        let written = connect(&endpoint).is_some();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(mode & 0o777, 0o600);
        assert!(written);
    }

    #[test]
    fn a_stop_on_the_lock_screen_keeps_the_capture_that_sees_the_unlock() {
        let mut running = Some(());
        stop_capture(&mut running, true);
        assert!(running.is_some());
        stop_capture(&mut running, false);
        assert!(running.is_none());
    }

    #[test]
    fn a_click_moves_first_and_keys_become_scan_codes() {
        let click = json!({ "kind": "button", "button": 1, "down": true, "x": 0.5, "y": 0.25 });
        assert_eq!(
            inputs(&click),
            [
                Input::Move { x: 0.5, y: 0.25 },
                Input::Button {
                    button: Button::Right,
                    down: true
                }
            ]
        );
        let arrow = json!({ "kind": "key", "usage": 0x50, "down": false });
        assert_eq!(
            inputs(&arrow),
            [Input::Key {
                scan: 0x4B,
                extended: true,
                down: false
            }]
        );
    }
}
