// The drop target the 26b scenarios start as a child process: this same executable, started with
// `--xdnd-target <mode> <dir>`. It is a small X11 client of its own: one top-level window carrying its own
// _NET_WM_PID, and, unless the mode is `unaware`, XdndAware 5. It answers XdndPosition with XdndStatus,
// reads the dropped data through the XdndSelection on XdndDrop, writes what it received into <dir>, and
// answers XdndFinished. Every XDND message it sees or sends is one line of <dir>/events.log, written before
// the answer goes out, so the harness reads a record the target made itself.
//   aware    accepts the drop (XdndStatus accept bit set, action copy)
//   refuse   is XDND-aware but answers every XdndStatus with the accept bit clear
//   withhold is XDND-aware and logs every XdndEnter, XdndPosition, XdndDrop and XdndLeave it receives, but
//            sends no XdndStatus at all, never reads the selection, writes nothing and sends no XdndFinished
//   unaware  has a window and a pid but no XdndAware property, so XDND never reaches it
use std::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
    Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, NONE};

pub const FLAG: &str = "--xdnd-target";
pub const WIN_X: i16 = 100;
pub const WIN_Y: i16 = 100;
pub const WIN_W: u16 = 300;
pub const WIN_H: u16 = 200;

const LIFETIME: Duration = Duration::from_secs(120);
const WAIT: Duration = Duration::from_secs(10);

type Fallible<T> = Result<T, Box<dyn Error>>;

pub fn serve_if_asked() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) != Some(FLAG) {
        return;
    }
    let (Some(mode), Some(dir)) = (args.get(2), args.get(3)) else {
        eprintln!("usage: {FLAG} <aware|refuse|withhold|unaware> <dir>");
        std::process::exit(2);
    };
    match run(mode, Path::new(dir)) {
        Ok(()) => std::process::exit(0),
        Err(e) => {
            eprintln!("xdnd target: {e}");
            std::process::exit(3);
        }
    }
}

struct Atoms {
    aware: Atom,
    enter: Atom,
    position: Atom,
    status: Atom,
    leave: Atom,
    drop: Atom,
    finished: Atom,
    selection: Atom,
    action_copy: Atom,
    type_list: Atom,
    wm_pid: Atom,
    data: Atom,
    uri_list: Atom,
    utf8: Atom,
    plain: Atom,
}

fn intern(conn: &RustConnection, name: &str) -> Fallible<Atom> {
    Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
}

fn name_of(conn: &RustConnection, atom: Atom) -> String {
    if atom == NONE {
        return "None".into();
    }
    conn.get_atom_name(atom)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|reply| String::from_utf8_lossy(&reply.name).into_owned())
        .unwrap_or_else(|| format!("atom{atom}"))
}

struct Target {
    conn: RustConnection,
    a: Atoms,
    win: Window,
    answers: bool,
    accept: bool,
    dir: PathBuf,
    log: File,
    types: Vec<Atom>,
}

fn run(mode: &str, dir: &Path) -> Fallible<()> {
    let (aware, answers, accept) = match mode {
        "aware" => (true, true, true),
        "refuse" => (true, true, false),
        "withhold" => (true, false, false),
        "unaware" => (false, false, false),
        other => return Err(format!("unknown mode {other}").into()),
    };
    fs::create_dir_all(dir)?;
    let (conn, screen_num) = x11rb::connect(None)?;
    let (root, white) = {
        let screen = &conn.setup().roots[screen_num];
        (screen.root, screen.white_pixel)
    };
    let a = Atoms {
        aware: intern(&conn, "XdndAware")?,
        enter: intern(&conn, "XdndEnter")?,
        position: intern(&conn, "XdndPosition")?,
        status: intern(&conn, "XdndStatus")?,
        leave: intern(&conn, "XdndLeave")?,
        drop: intern(&conn, "XdndDrop")?,
        finished: intern(&conn, "XdndFinished")?,
        selection: intern(&conn, "XdndSelection")?,
        action_copy: intern(&conn, "XdndActionCopy")?,
        type_list: intern(&conn, "XdndTypeList")?,
        wm_pid: intern(&conn, "_NET_WM_PID")?,
        data: intern(&conn, "RIGHTKIT_QA_XDND_RECEIVED")?,
        uri_list: intern(&conn, "text/uri-list")?,
        utf8: intern(&conn, "UTF8_STRING")?,
        plain: intern(&conn, "text/plain")?,
    };
    let win = conn.generate_id()?;
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        win,
        root,
        WIN_X,
        WIN_Y,
        WIN_W,
        WIN_H,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new().background_pixel(white),
    )?;
    conn.change_property32(
        PropMode::REPLACE,
        win,
        a.wm_pid,
        AtomEnum::CARDINAL,
        &[std::process::id()],
    )?;
    conn.change_property8(
        PropMode::REPLACE,
        win,
        AtomEnum::WM_NAME,
        AtomEnum::STRING,
        b"rightkit-qa registry consumer xdnd target",
    )?;
    if aware {
        conn.change_property32(PropMode::REPLACE, win, a.aware, AtomEnum::ATOM, &[5])?;
    }
    conn.map_window(win)?;
    conn.get_input_focus()?.reply()?;
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("events.log"))?;
    let mut target = Target {
        conn,
        a,
        win,
        answers,
        accept,
        dir: dir.to_path_buf(),
        log,
        types: Vec::new(),
    };
    fs::write(
        dir.join("ready.tmp"),
        format!("pid={} window={win}\n", std::process::id()),
    )?;
    fs::rename(dir.join("ready.tmp"), dir.join("ready"))?;
    let until = Instant::now() + LIFETIME;
    while Instant::now() < until {
        match target.conn.poll_for_event()? {
            Some(Event::ClientMessage(message)) => target.handle(message)?,
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    Ok(())
}

impl Target {
    fn log(&mut self, line: String) -> Fallible<()> {
        writeln!(self.log, "{line}")?;
        self.log.flush()?;
        Ok(())
    }

    fn send(&self, to: Window, kind: Atom, data: [u32; 5]) -> Fallible<()> {
        let event = ClientMessageEvent::new(32, to, kind, data);
        self.conn
            .send_event(false, to, EventMask::NO_EVENT, event)?;
        self.conn.flush()?;
        Ok(())
    }

    fn handle(&mut self, message: ClientMessageEvent) -> Fallible<()> {
        let d = message.data.as_data32();
        let kind = message.type_;
        if kind == self.a.enter {
            let version = d[1] >> 24;
            let mut types: Vec<Atom> = d[2..5].iter().copied().filter(|t| *t != NONE).collect();
            if d[1] & 1 == 1 {
                let reply = self
                    .conn
                    .get_property(false, d[0], self.a.type_list, AtomEnum::ATOM, 0, 256)?
                    .reply()?;
                if let Some(list) = reply.value32() {
                    types = list.collect();
                };
            }
            let names: Vec<String> = types.iter().map(|t| name_of(&self.conn, *t)).collect();
            self.types = types;
            self.log(format!(
                "enter source={} version={version} types={}",
                d[0],
                names.join("|")
            ))
        } else if kind == self.a.position {
            self.log(format!(
                "position source={} x={} y={}",
                d[0],
                d[2] >> 16,
                d[2] & 0xffff
            ))?;
            if !self.answers {
                return Ok(());
            }
            let flags = u32::from(self.accept);
            let action = if self.accept {
                self.a.action_copy
            } else {
                NONE
            };
            self.log(format!(
                "status from={} to={} accept={flags}",
                self.win, d[0]
            ))?;
            self.send(d[0], self.a.status, [self.win, flags, 0, 0, action])
        } else if kind == self.a.leave {
            self.log(format!("leave source={}", d[0]))
        } else if kind == self.a.drop {
            self.on_drop(d)
        } else {
            let name = name_of(&self.conn, kind);
            self.log(format!("message type={name}"))
        }
    }

    fn on_drop(&mut self, d: [u32; 5]) -> Fallible<()> {
        let (source, time) = (d[0], d[2]);
        self.log(format!("drop source={source}"))?;
        if !self.answers {
            return Ok(());
        }
        let wanted = [self.a.uri_list, self.a.utf8, self.a.plain];
        let chosen = wanted.into_iter().find(|t| self.types.contains(t));
        let mut success = false;
        if let (true, Some(kind)) = (self.accept, chosen) {
            self.conn
                .convert_selection(self.win, self.a.selection, kind, self.a.data, time)?;
            self.conn.flush()?;
            if let Some(bytes) = self.read_selection()? {
                let name = name_of(&self.conn, kind);
                fs::write(self.dir.join("received.bin"), &bytes)?;
                fs::write(self.dir.join("received.type"), name.as_bytes())?;
                if kind == self.a.uri_list {
                    self.read_listed_files(&bytes)?;
                }
                self.log(format!("received type={name} bytes={}", bytes.len()))?;
                success = true;
            }
        }
        let action = if success { self.a.action_copy } else { NONE };
        self.log(format!(
            "finished from={} to={source} success={}",
            self.win,
            u32::from(success)
        ))?;
        self.send(
            source,
            self.a.finished,
            [self.win, u32::from(success), action, 0, 0],
        )
    }

    fn read_selection(&mut self) -> Fallible<Option<Vec<u8>>> {
        let until = Instant::now() + WAIT;
        while Instant::now() < until {
            match self.conn.poll_for_event()? {
                Some(Event::SelectionNotify(reply)) if reply.requestor == self.win => {
                    if reply.property == NONE {
                        return Ok(None);
                    }
                    let got = self
                        .conn
                        .get_property(true, self.win, reply.property, NONE, 0, 1 << 16)?
                        .reply()?;
                    return Ok(Some(got.value));
                }
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        Ok(None)
    }

    /// The target does what a file manager's drop target does: it reads each file the list names.
    fn read_listed_files(&self, list: &[u8]) -> Fallible<()> {
        let text = String::from_utf8_lossy(list);
        for (i, line) in text.lines().filter(|l| !l.is_empty()).enumerate() {
            let Some(path) = line.strip_prefix("file://") else {
                return Err(format!("not a file URI: {line}").into());
            };
            // As a URI parser does: a raw `#` ends the path and starts a fragment, so a file name with a `#`
            // in it reaches this target only as %23. A list that offered it raw names a file that is not there.
            let path = path.split('#').next().unwrap_or(path);
            let path = PathBuf::from(std::ffi::OsString::from_vec(percent_decode(path)));
            fs::write(self.dir.join(format!("dropped-{i}.bin")), fs::read(path)?)?;
        }
        Ok(())
    }
}

fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (other, _) => {
                out.push(other);
                i += 1;
            }
        }
    }
    out
}
