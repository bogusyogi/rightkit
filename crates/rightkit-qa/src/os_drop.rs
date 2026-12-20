//! A real system drag and drop onto an app window, started outside the app (bogusyogi/orthic#36,
//! proposal 26b, verdict 36 §2).
//!
//! A system drag session belongs to the process that starts it, so the app's owner door cannot
//! start one. This module is the drag source. It owns one small window of its own, presses the real
//! pointer in it, moves the pointer onto the target, releases it there, and reports what the
//! system's drag protocol answered.
//!
//! Linux (X11) only for now. The source speaks XDND version 5 directly over the X connection: the
//! pointer moves through XTest, the target answers `XdndStatus` and `XdndFinished`, and the target
//! reads the files through the `XdndSelection` like any other drop. The [`DropReport`] keeps the
//! target's own answers, so a drop that never reached the system has no `XdndStatus` and cannot pass.
//! Windows (`DoDragDrop`) and macOS (`beginDraggingSession`) are queued as native handoffs; on those
//! systems [`drop_on`] returns an error and drags nothing.
//!
//! Only fixture files are offered: every path must be a regular file under the system temp
//! directory, where a run's root lives. The report and its errors name files by file name only.

use crate::util::{Error, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// What is dragged.
#[derive(Debug, Clone)]
pub enum DragPayload {
    /// Files, offered as `text/uri-list`.
    Files(Vec<PathBuf>),
    /// Plain text and no files, offered as `text/plain` and `UTF8_STRING`.
    Text(String),
}

/// Where the drop lands: a point in the page's CSS pixels, the page's viewport size, and the app's
/// process, whose window holds the page.
#[derive(Debug, Clone, Copy)]
pub struct DropPoint {
    pub page_x: f64,
    pub page_y: f64,
    pub viewport_w: f64,
    pub viewport_h: f64,
    pub app_pid: u32,
}

/// What the system's drag protocol answered, as the drag source saw it.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct DropReport {
    /// `xdnd` on Linux.
    pub protocol: String,
    /// The protocol version both sides agreed on.
    pub version: u32,
    /// The drop-aware window the drop was offered to, and its process when the window names one.
    pub target_window: u32,
    pub target_pid: Option<u32>,
    /// Whether that window belongs to the app's process.
    pub target_is_app: bool,
    /// The screen point the pointer was released at.
    pub screen_x: i32,
    pub screen_y: i32,
    /// The data types offered, and the files by file name.
    pub offered: Vec<String>,
    pub files: Vec<String>,
    pub positions_sent: u32,
    /// Whether the target answered any `XdndStatus`, and the last answer's accept bit and action.
    pub status_received: bool,
    pub accepted: bool,
    pub action: Option<String>,
    /// Whether the drop was sent (`XdndDrop`); otherwise the source left (`XdndLeave`), as a real
    /// source does when the target refused.
    pub dropped: bool,
    /// The data types the target read through the selection, in order.
    pub data_requested: Vec<String>,
    /// Whether the target answered `XdndFinished`, with its success bit and action.
    pub finished: bool,
    pub finished_accepted: Option<bool>,
    pub finished_action: Option<String>,
}

impl DropReport {
    /// Whether the system's own answer was recorded. A drop the target never answered (no
    /// `XdndStatus`) is not a system drop, whatever the page shows.
    pub fn system_answered(&self) -> bool {
        self.status_received
    }

    /// The system accepted and completed the drop: the target said yes on its last status, the drop
    /// was sent, and the target finished it with success.
    pub fn completed(&self) -> bool {
        self.status_received
            && self.accepted
            && self.dropped
            && self.finished_accepted == Some(true)
    }

    /// Forgets the `XdndStatus` of the previous target: the pointer moved to another one, and
    /// only that target's own answer may count.
    #[cfg(any(target_os = "linux", test))]
    fn reset_target_status(&mut self) {
        self.status_received = false;
        self.accepted = false;
        self.action = None;
    }
}

/// Checks the fixture rule and returns the files' names, for the report and errors.
pub fn fixture_names(paths: &[PathBuf]) -> Result<Vec<String>> {
    Ok(checked_fixtures(paths)?
        .into_iter()
        .map(|(name, _)| name)
        .collect())
}

/// Checks the fixture rule and returns each file's name with its canonical path. A drop must
/// offer the canonical paths that passed the check, never the paths it was given.
pub fn checked_fixtures(paths: &[PathBuf]) -> Result<Vec<(String, PathBuf)>> {
    if paths.is_empty() {
        return Err(Error("a file drop needs at least one file".into()));
    }
    let tmp = std::env::temp_dir()
        .canonicalize()
        .map_err(|e| Error(format!("system temp directory: {e}")))?;
    let mut checked = Vec::with_capacity(paths.len());
    for p in paths {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let real = p
            .canonicalize()
            .map_err(|_| Error(format!("fixture `{name}` does not exist")))?;
        if !real.starts_with(&tmp) {
            return Err(Error(format!(
                "fixture `{name}` is not under the system temp directory; a drop offers only a run's fixture files"
            )));
        }
        if !real.is_file() {
            return Err(Error(format!("fixture `{name}` is not a regular file")));
        }
        checked.push((name, real));
    }
    Ok(checked)
}

/// The `text/uri-list` body for files: one `file://` URI per line, each ending in CRLF.
pub fn uri_list(paths: &[PathBuf]) -> Vec<u8> {
    let mut out = String::new();
    for p in paths {
        out.push_str("file://");
        out.push_str(&percent_encode_path(p));
        out.push_str("\r\n");
    }
    out.into_bytes()
}

#[cfg(unix)]
fn path_bytes(p: &Path) -> std::borrow::Cow<'_, [u8]> {
    use std::os::unix::ffi::OsStrExt;
    std::borrow::Cow::Borrowed(p.as_os_str().as_bytes())
}

#[cfg(not(any(unix, windows)))]
fn path_bytes(p: &Path) -> std::borrow::Cow<'_, [u8]> {
    std::borrow::Cow::Owned(p.to_string_lossy().into_owned().into_bytes())
}

/// Percent-encodes `bytes`, keeping unreserved bytes and `/` literal.
fn percent_encode_bytes(bytes: &[u8]) -> String {
    let mut s = String::new();
    for &b in bytes {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// What follows `file://` in the URI of `p`.
#[cfg(not(windows))]
fn percent_encode_path(p: &Path) -> String {
    percent_encode_bytes(&path_bytes(p))
}

/// What follows `file://` in the URI of `p`: `/D:/dir/a%20b` for a drive path, `server/share/dir`
/// for a UNC path. `\\?\` and `\\?\UNC\` prefixes are dropped; `.` and `..` components stay.
#[cfg(windows)]
fn percent_encode_path(p: &Path) -> String {
    windows_uri_path(&p.to_string_lossy())
}

#[cfg(windows)]
fn windows_uri_path(path: &str) -> String {
    let slashed = path.replace('\\', "/");
    let plain = slashed.strip_prefix("//?/").unwrap_or(&slashed);
    let unc = if slashed.len() != plain.len() {
        plain
            .get(..4)
            .filter(|head| head.eq_ignore_ascii_case("UNC/"))
            .map(|_| &plain[4..])
    } else {
        plain.strip_prefix("//")
    };
    if let Some(rest) = unc {
        let (server, tail) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        return format!(
            "{}{}",
            percent_encode_bytes(server.as_bytes()),
            percent_encode_bytes(tail.as_bytes())
        );
    }
    let bytes = plain.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let (drive, tail) = plain.split_at(2);
        return format!("/{drive}{}", percent_encode_bytes(tail.as_bytes()));
    }
    let encoded = percent_encode_bytes(plain.as_bytes());
    if encoded.starts_with('/') {
        encoded
    } else {
        format!("/{encoded}")
    }
}

/// Drags `payload` from a window of this process onto `at`, and returns what the system answered.
/// `display` is the X display the app runs on.
#[cfg(target_os = "linux")]
pub fn drop_on(display: &str, payload: &DragPayload, at: DropPoint) -> Result<DropReport> {
    linux::drop_on(display, payload, at)
}

#[cfg(not(target_os = "linux"))]
pub fn drop_on(_display: &str, _payload: &DragPayload, _at: DropPoint) -> Result<DropReport> {
    Err(Error(format!(
        "a system drop on {} is not built yet: it is queued as a native handoff (bogusyogi/orthic#36, 36 §2); nothing was dragged",
        std::env::consts::OS
    )))
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{checked_fixtures, uri_list, DragPayload, DropPoint, DropReport};
    use crate::util::{Error, Result};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{
        Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask,
        PropMode, SelectionNotifyEvent, SelectionRequestEvent, Window, WindowClass,
        BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, MOTION_NOTIFY_EVENT, SELECTION_NOTIFY_EVENT,
    };
    use x11rb::protocol::xtest::ConnectionExt as _;
    use x11rb::protocol::Event;
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;
    use x11rb::{COPY_DEPTH_FROM_PARENT, CURRENT_TIME, NONE};

    const XDND_VERSION: u32 = 5;
    const STATUS_WAIT: Duration = Duration::from_secs(3);
    const FINISH_WAIT: Duration = Duration::from_secs(5);
    const STEPS: i32 = 12;

    fn x<T, E: std::fmt::Display>(what: &str, r: std::result::Result<T, E>) -> Result<T> {
        r.map_err(|e| Error(format!("X11 {what}: {e}")))
    }

    struct Atoms {
        aware: Atom,
        proxy: Atom,
        enter: Atom,
        position: Atom,
        status: Atom,
        leave: Atom,
        drop: Atom,
        finished: Atom,
        selection: Atom,
        action_copy: Atom,
        targets: Atom,
        atom: Atom,
        wm_pid: Atom,
        stamp: Atom,
    }

    struct Source {
        conn: RustConnection,
        root: Window,
        win: Window,
        a: Atoms,
        types: Vec<Atom>,
        type_names: Vec<String>,
        data: Vec<(Atom, Vec<u8>)>,
        time: u32,
        report: DropReport,
    }

    pub(super) fn drop_on(
        display: &str,
        payload: &DragPayload,
        at: DropPoint,
    ) -> Result<DropReport> {
        let (conn, screen_num) = x("connect", x11rb::connect(Some(display)))?;
        let screen = &conn.setup().roots[screen_num];
        let (root, sw, sh) = (screen.root, screen.width_in_pixels, screen.height_in_pixels);
        let intern = |name: &str| -> Result<Atom> {
            Ok(x(
                "intern_atom",
                x("intern_atom", conn.intern_atom(false, name.as_bytes()))?.reply(),
            )?
            .atom)
        };
        let a = Atoms {
            aware: intern("XdndAware")?,
            proxy: intern("XdndProxy")?,
            enter: intern("XdndEnter")?,
            position: intern("XdndPosition")?,
            status: intern("XdndStatus")?,
            leave: intern("XdndLeave")?,
            drop: intern("XdndDrop")?,
            finished: intern("XdndFinished")?,
            selection: intern("XdndSelection")?,
            action_copy: intern("XdndActionCopy")?,
            targets: intern("TARGETS")?,
            atom: AtomEnum::ATOM.into(),
            wm_pid: intern("_NET_WM_PID")?,
            stamp: intern("RIGHTKIT_QA_DRAG_STAMP")?,
        };
        let mut report = DropReport {
            protocol: "xdnd".into(),
            ..DropReport::default()
        };
        let (type_names, data): (Vec<&str>, Vec<u8>) = match payload {
            DragPayload::Files(paths) => {
                let checked = checked_fixtures(paths)?;
                let real: Vec<PathBuf> = checked.iter().map(|(_, p)| p.clone()).collect();
                report.files = checked.into_iter().map(|(name, _)| name).collect();
                (vec!["text/uri-list"], uri_list(&real))
            }
            DragPayload::Text(text) => {
                (vec!["text/plain", "UTF8_STRING"], text.as_bytes().to_vec())
            }
        };
        let mut types = Vec::new();
        let mut owned = Vec::new();
        for n in &type_names {
            let t = intern(n)?;
            types.push(t);
            owned.push((t, data.clone()));
        }
        report.offered = type_names.iter().map(|s| s.to_string()).collect();

        let (origin, app_win) =
            app_origin(&conn, root, a.wm_pid, at.app_pid)?.ok_or_else(|| {
                Error(format!(
                    "no window of the app's process {} on display {display}",
                    at.app_pid
                ))
            })?;
        let (wx, wy, ww, wh) = origin;
        let off_x = (f64::from(ww) - at.viewport_w).max(0.0);
        let off_y = (f64::from(wh) - at.viewport_h).max(0.0);
        let tx = (f64::from(wx) + off_x + at.page_x).round() as i32;
        let ty = (f64::from(wy) + off_y + at.page_y).round() as i32;
        if tx < i32::from(wx)
            || ty < i32::from(wy)
            || tx >= i32::from(wx) + i32::from(ww)
            || ty >= i32::from(wy) + i32::from(wh)
        {
            return Err(Error(format!(
                "drop point ({tx}, {ty}) is outside the app window {app_win:#x} at ({wx}, {wy}) {ww}x{wh}"
            )));
        }
        report.screen_x = tx;
        report.screen_y = ty;

        let size: u16 = 24;
        let (sx, sy) = (
            sw.saturating_sub(size) as i16,
            sh.saturating_sub(size) as i16,
        );
        let win = x("generate_id", conn.generate_id())?;
        x(
            "create_window",
            conn.create_window(
                COPY_DEPTH_FROM_PARENT,
                win,
                root,
                sx,
                sy,
                size,
                size,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new().override_redirect(1).event_mask(
                    EventMask::PROPERTY_CHANGE
                        | EventMask::BUTTON_PRESS
                        | EventMask::BUTTON_RELEASE
                        | EventMask::POINTER_MOTION,
                ),
            ),
        )?;
        x("map_window", conn.map_window(win))?;
        x("flush", conn.flush())?;
        let mut src = Source {
            conn,
            root,
            win,
            a,
            types,
            type_names: type_names.iter().map(|s| s.to_string()).collect(),
            data: owned,
            time: CURRENT_TIME,
            report,
        };
        let out = src.run(
            (
                i32::from(sx) + i32::from(size) / 2,
                i32::from(sy) + i32::from(size) / 2,
            ),
            (tx, ty),
            at.app_pid,
        );
        let _ = src.conn.destroy_window(src.win);
        let _ = src.conn.flush();
        out.map(|()| src.report)
    }

    /// A window's screen rectangle: x, y, width, height.
    type Rect = (i16, i16, u16, u16);

    /// The app's top-level window (by `_NET_WM_PID`) and its screen rectangle.
    fn app_origin(
        conn: &RustConnection,
        root: Window,
        wm_pid: Atom,
        pid: u32,
    ) -> Result<Option<(Rect, Window)>> {
        let mut queue = vec![(root, 0u8)];
        while let Some((w, depth)) = queue.pop() {
            let tree = x("query_tree", x("query_tree", conn.query_tree(w))?.reply())?;
            for &c in tree.children.iter().rev() {
                if window_pid(conn, c, wm_pid)? == Some(pid) {
                    let attrs = x(
                        "get_window_attributes",
                        x("get_window_attributes", conn.get_window_attributes(c))?.reply(),
                    )?;
                    if attrs.map_state != x11rb::protocol::xproto::MapState::VIEWABLE {
                        continue;
                    }
                    let g = x(
                        "get_geometry",
                        x("get_geometry", conn.get_geometry(c))?.reply(),
                    )?;
                    let t = x(
                        "translate_coordinates",
                        x(
                            "translate_coordinates",
                            conn.translate_coordinates(c, root, 0, 0),
                        )?
                        .reply(),
                    )?;
                    return Ok(Some(((t.dst_x, t.dst_y, g.width, g.height), c)));
                }
                if depth < 3 {
                    queue.push((c, depth + 1));
                }
            }
        }
        Ok(None)
    }

    fn window_pid(conn: &RustConnection, w: Window, wm_pid: Atom) -> Result<Option<u32>> {
        let r = x(
            "get_property",
            x(
                "get_property",
                conn.get_property(false, w, wm_pid, AtomEnum::CARDINAL, 0, 1),
            )?
            .reply(),
        )?;
        let pid = r.value32().and_then(|mut v| v.next());
        Ok(pid)
    }

    impl Source {
        fn atom_name(&self, atom: Atom) -> String {
            if atom == NONE {
                return "None".into();
            }
            self.conn
                .get_atom_name(atom)
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|r| String::from_utf8_lossy(&r.name).into_owned())
                .unwrap_or_else(|| format!("atom {atom}"))
        }

        fn run(&mut self, from: (i32, i32), to: (i32, i32), app_pid: u32) -> Result<()> {
            self.time = self.server_time()?;
            x(
                "set_selection_owner",
                self.conn
                    .set_selection_owner(self.win, self.a.selection, self.time),
            )?;
            self.motion(from)?;
            self.pump(Duration::from_millis(50), |_| false)?;
            x(
                "xtest_fake_input",
                self.conn
                    .xtest_fake_input(BUTTON_PRESS_EVENT, 1, CURRENT_TIME, NONE, 0, 0, 0),
            )?;

            let span = (|| -> Result<Option<(Window, Window, u32)>> {
                x("flush", self.conn.flush())?;
                self.pump(Duration::from_millis(50), |_| false)?;
                let mut current: Option<(Window, Window, u32)> = None;
                for i in 1..=STEPS {
                    let p = (
                        from.0 + (to.0 - from.0) * i / STEPS,
                        from.1 + (to.1 - from.1) * i / STEPS,
                    );
                    self.motion(p)?;
                    let under = self.aware_at(p)?;
                    if under.map(|u| u.0) != current.map(|c| c.0) {
                        self.report.reset_target_status();
                        if let Some((_, msg, _)) = current.take() {
                            self.send(msg, self.a.leave, [self.win, 0, 0, 0, 0])?;
                        }
                        if let Some((target, msg, version)) = under {
                            let v = version.min(XDND_VERSION);
                            let mut data = [
                                self.win,
                                (v << 24) | u32::from(self.types.len() > 3),
                                0,
                                0,
                                0,
                            ];
                            for (slot, t) in data[2..].iter_mut().zip(&self.types) {
                                *slot = *t;
                            }
                            self.send(msg, self.a.enter, data)?;
                            current = Some((target, msg, v));
                        }
                    }
                    if let Some((target, msg, _)) = current {
                        self.position(target, msg, p)?;
                    }
                }
                Ok(current)
            })();
            let release = x(
                "xtest_fake_input",
                self.conn
                    .xtest_fake_input(BUTTON_RELEASE_EVENT, 1, CURRENT_TIME, NONE, 0, 0, 0),
            )
            .and_then(|_| x("flush", self.conn.flush()));
            let current = span?;
            release?;
            let Some((target, msg, version)) = current else {
                return Err(Error(format!(
                    "no drop-aware window under ({}, {}); the system never offered the drop to anything",
                    to.0, to.1
                )));
            };
            self.report.version = version;
            self.report.target_window = target;
            self.report.target_pid = window_pid(&self.conn, target, self.a.wm_pid)?;
            self.report.target_is_app = self.report.target_pid == Some(app_pid);
            if !self.report.accepted {
                self.send(msg, self.a.leave, [self.win, 0, 0, 0, 0])?;
                self.pump(Duration::from_millis(200), |_| false)?;
                return Ok(());
            }
            self.send(msg, self.a.drop, [self.win, 0, self.time, 0, 0])?;
            self.report.dropped = true;
            let finished = self.a.finished;
            if let Some(Event::ClientMessage(ev)) = self.pump(
                FINISH_WAIT,
                |e| matches!(e, Event::ClientMessage(c) if c.type_ == finished),
            )? {
                let d = ev.data.as_data32();
                self.report.finished = true;
                if version >= 5 {
                    self.report.finished_accepted = Some(d[1] & 1 == 1);
                    self.report.finished_action = Some(self.atom_name(d[2]));
                }
            }
            Ok(())
        }

        fn server_time(&mut self) -> Result<u32> {
            x(
                "change_property",
                self.conn.change_property8(
                    PropMode::REPLACE,
                    self.win,
                    self.a.stamp,
                    AtomEnum::STRING,
                    b"",
                ),
            )?;
            x("flush", self.conn.flush())?;
            let stamp = self.a.stamp;
            match self.pump(
                STATUS_WAIT,
                |e| matches!(e, Event::PropertyNotify(p) if p.atom == stamp),
            )? {
                Some(Event::PropertyNotify(p)) => Ok(p.time),
                _ => Err(Error("the X server sent no timestamp".into())),
            }
        }

        fn motion(&self, p: (i32, i32)) -> Result<()> {
            x(
                "xtest_fake_input",
                self.conn.xtest_fake_input(
                    MOTION_NOTIFY_EVENT,
                    0,
                    CURRENT_TIME,
                    self.root,
                    p.0 as i16,
                    p.1 as i16,
                    0,
                ),
            )?;
            x("flush", self.conn.flush())?;
            Ok(())
        }

        fn position(&mut self, target: Window, msg: Window, p: (i32, i32)) -> Result<()> {
            let xy = ((p.0 as u32 & 0xffff) << 16) | (p.1 as u32 & 0xffff);
            self.send(
                msg,
                self.a.position,
                [self.win, 0, xy, self.time, self.a.action_copy],
            )?;
            self.report.positions_sent += 1;
            let status = self.a.status;
            if let Some(Event::ClientMessage(ev)) = self.pump(STATUS_WAIT, |e| {
                matches!(e, Event::ClientMessage(c) if c.type_ == status && c.data.as_data32()[0] == target)
            })? {
                let d = ev.data.as_data32();
                self.report.status_received = true;
                self.report.accepted = d[1] & 1 == 1;
                self.report.action = Some(self.atom_name(d[4]));
            }
            Ok(())
        }

        /// The topmost drop-aware window under a screen point, the window its messages go to (its
        /// `XdndProxy`, if any) and its protocol version.
        fn aware_at(&self, p: (i32, i32)) -> Result<Option<(Window, Window, u32)>> {
            let mut w = self.root;
            loop {
                let r = x(
                    "translate_coordinates",
                    x(
                        "translate_coordinates",
                        self.conn
                            .translate_coordinates(self.root, w, p.0 as i16, p.1 as i16),
                    )?
                    .reply(),
                )?;
                let child = r.child;
                if child == NONE {
                    return Ok(None);
                }
                if child != self.win {
                    let aw = x(
                        "get_property",
                        x(
                            "get_property",
                            self.conn.get_property(
                                false,
                                child,
                                self.a.aware,
                                AtomEnum::ATOM,
                                0,
                                1,
                            ),
                        )?
                        .reply(),
                    )?;
                    if let Some(version) = aw.value32().and_then(|mut v| v.next()) {
                        let px = x(
                            "get_property",
                            x(
                                "get_property",
                                self.conn.get_property(
                                    false,
                                    child,
                                    self.a.proxy,
                                    AtomEnum::WINDOW,
                                    0,
                                    1,
                                ),
                            )?
                            .reply(),
                        )?;
                        let msg = px.value32().and_then(|mut v| v.next()).unwrap_or(child);
                        return Ok(Some((child, msg, version)));
                    }
                }
                w = child;
            }
        }

        fn send(&self, to: Window, kind: Atom, data: [u32; 5]) -> Result<()> {
            let ev = ClientMessageEvent::new(32, to, kind, data);
            x(
                "send_event",
                self.conn.send_event(false, to, EventMask::NO_EVENT, ev),
            )?;
            x("flush", self.conn.flush())?;
            Ok(())
        }

        /// Reads events until one satisfies `want` or `wait` passes, answering the target's reads of
        /// the drag data meanwhile.
        fn pump(
            &mut self,
            wait: Duration,
            mut want: impl FnMut(&Event) -> bool,
        ) -> Result<Option<Event>> {
            let until = Instant::now() + wait;
            loop {
                while let Some(ev) = x("poll_for_event", self.conn.poll_for_event())? {
                    if let Event::SelectionRequest(req) = &ev {
                        self.answer(req)?;
                    }
                    if want(&ev) {
                        return Ok(Some(ev));
                    }
                }
                if Instant::now() >= until {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn answer(&mut self, req: &SelectionRequestEvent) -> Result<()> {
            let property = if req.property == NONE {
                req.target
            } else {
                req.property
            };
            let mut granted = NONE;
            if req.selection == self.a.selection {
                if req.target == self.a.targets {
                    let mut list = vec![self.a.targets];
                    list.extend(&self.types);
                    x(
                        "change_property",
                        self.conn.change_property32(
                            PropMode::REPLACE,
                            req.requestor,
                            property,
                            self.a.atom,
                            &list,
                        ),
                    )?;
                    granted = property;
                } else if let Some((t, bytes)) = self.data.iter().find(|(t, _)| *t == req.target) {
                    x(
                        "change_property",
                        self.conn.change_property8(
                            PropMode::REPLACE,
                            req.requestor,
                            property,
                            *t,
                            bytes,
                        ),
                    )?;
                    granted = property;
                }
                let name = self.atom_name(req.target);
                if self.type_names.contains(&name) {
                    self.report.data_requested.push(name);
                }
            }
            let reply = SelectionNotifyEvent {
                response_type: SELECTION_NOTIFY_EVENT,
                sequence: 0,
                time: req.time,
                requestor: req.requestor,
                selection: req.selection,
                target: req.target,
                property: granted,
            };
            x(
                "send_event",
                self.conn
                    .send_event(false, req.requestor, EventMask::NO_EVENT, reply),
            )?;
            x("flush", self.conn.flush())?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_list_percent_encodes_and_ends_lines_in_crlf() {
        let body = uri_list(&[
            PathBuf::from("/tmp/run 1/a#b.png"),
            PathBuf::from("/tmp/x.png"),
        ]);
        assert_eq!(
            String::from_utf8(body).unwrap(),
            "file:///tmp/run%201/a%23b.png\r\nfile:///tmp/x.png\r\n"
        );
    }

    #[test]
    fn fixtures_outside_the_temp_directory_are_refused_by_name_only() {
        let e = fixture_names(&[PathBuf::from("/etc/hostname")]).unwrap_err();
        assert!(e.0.contains("`hostname`"), "{}", e.0);
        assert!(!e.0.contains("/etc"), "{}", e.0);
        assert!(fixture_names(&[]).is_err());
    }

    #[test]
    fn a_report_without_a_system_status_is_not_a_drop() {
        let r = DropReport {
            dropped: true,
            accepted: true,
            finished_accepted: Some(true),
            ..DropReport::default()
        };
        assert!(!r.system_answered());
        assert!(!r.completed());
    }

    #[test]
    fn the_offered_uris_are_built_from_the_canonical_paths() {
        let dir = std::env::temp_dir().join(format!("rightkit-os-drop-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let file = dir.join("a b.txt");
        std::fs::write(&file, b"x").unwrap();
        let real = file.canonicalize().unwrap();
        let dotted = dir.join("sub").join("..").join("a b.txt");
        let checked = checked_fixtures(std::slice::from_ref(&dotted)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(checked, vec![("a b.txt".to_string(), real.clone())]);
        assert!(!checked[0].1.to_string_lossy().contains(".."));
        let want = format!("file://{}\r\n", percent_encode_path(&real));
        let real_paths: Vec<PathBuf> = checked.into_iter().map(|(_, p)| p).collect();
        assert_eq!(uri_list(&real_paths), want.into_bytes());
        let raw = String::from_utf8(uri_list(&[dotted])).unwrap();
        assert!(raw.contains("/sub/../"), "{raw}");
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_path_is_encoded_from_its_raw_bytes() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let p = PathBuf::from(OsStr::from_bytes(b"/tmp/a\xff\xfeb.png"));
        let body = uri_list(&[p]);
        assert_eq!(body, b"file:///tmp/a%FF%FEb.png\r\n".to_vec());
    }

    #[test]
    fn a_new_target_does_not_inherit_the_previous_status() {
        let mut r = DropReport {
            status_received: true,
            accepted: true,
            action: Some("XdndActionCopy".into()),
            ..DropReport::default()
        };
        r.reset_target_status();
        assert!(!r.status_received && !r.accepted && r.action.is_none());
    }
}
