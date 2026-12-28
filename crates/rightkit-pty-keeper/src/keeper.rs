use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use rightkit_daemon::{Accepted, Conn, Listener, Suite, endpoint_for};
use rightkit_pty::{PtyCommand, PtyReader, PtySize, PtyWriter};
use tokio::io::AsyncReadExt;
use tokio::runtime::{Handle, Runtime};
use tokio::sync::mpsc;

use crate::rules::{Refusal, Scrollback, Table};
use crate::wire::{INPUT, MAX_FRAME, RESIZE};

const MAX_CONNECTIONS: usize = 16;
const VIEWER_CHUNKS: usize = 256;
const WAKE_WAIT: std::time::Duration = std::time::Duration::from_secs(1);
const ALLOW_FILE: &str = "terminal-allowed";

/// The shell a session runs: Windows PowerShell on Windows, else `$SHELL`.
pub fn native_shell() -> Vec<String> {
    if cfg!(windows) {
        vec!["powershell.exe".into(), "-NoLogo".into()]
    } else {
        vec![std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())]
    }
}

/// Whether the owner has allowed the terminal for the keeper of `dir`. Off until [`allow`].
pub fn allowed(dir: &Path) -> bool {
    dir.join(ALLOW_FILE).is_file()
}

/// Turns the permission on or off. Turning it off does not by itself end running sessions;
/// send the keeper a `forbid` request for that (`cli` does).
pub fn allow(dir: &Path, on: bool) -> io::Result<()> {
    if on {
        std::fs::create_dir_all(dir)?;
        return std::fs::write(dir.join(ALLOW_FILE), b"");
    }
    match std::fs::remove_file(dir.join(ALLOW_FILE)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

pub(crate) fn endpoint(dir: &Path) -> io::Result<String> {
    let suite = Suite::at(dir).map_err(io::Error::other)?;
    Ok(endpoint_for(&suite, "terminal"))
}

enum Control {
    Resize(PtySize),
}

struct Live {
    id: u64,
    back: Scrollback,
    viewer: Option<(u64, SyncSender<Vec<u8>>)>,
    input: mpsc::Sender<Vec<u8>>,
    /// Dropping it ends the shell.
    control: mpsc::Sender<Control>,
}

struct Shared {
    dir: PathBuf,
    shell: Vec<String>,
    table: Mutex<Table<Live>>,
    runtime: Handle,
    next: std::sync::atomic::AtomicU64,
    connections: AtomicUsize,
    stop: AtomicBool,
}

impl Shared {
    fn table(&self) -> MutexGuard<'_, Table<Live>> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }
}

/// The running keeper. Dropping it ends every session.
pub struct Server {
    shared: Arc<Shared>,
    listener: Arc<Listener>,
    accept: Option<thread::JoinHandle<()>>,
    runtime: Option<Runtime>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.listener.wake();
        if let Some(accept) = self.accept.take() {
            // The wake-up connects to the endpoint. If its socket file is gone, nothing can
            // reach the accept thread any more, so quitting must not wait for it.
            let until = std::time::Instant::now() + WAKE_WAIT;
            while !accept.is_finished() && std::time::Instant::now() < until {
                thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        self.listener.cleanup();
        self.shared.table().clear();
        if let Some(runtime) = self.runtime.take() {
            // On its own thread: the host may drop the keeper from async code, where tokio
            // panics on a runtime that waits.
            let ending = thread::spawn(move || {
                runtime.shutdown_timeout(std::time::Duration::from_secs(2));
            });
            // A panicked shutdown has nothing left to end.
            let _ = ending.join();
        }
    }
}

/// Starts the keeper for `dir`, running `shell` in each new session. Only the current user can
/// connect. It refuses every session until [`allow`].
pub fn serve(dir: &Path, shell: Vec<String>) -> io::Result<Server> {
    std::fs::create_dir_all(dir)?;
    let endpoint = endpoint(dir)?;
    if let Some(parent) = Path::new(&endpoint).parent().filter(|_| cfg!(unix)) {
        std::fs::create_dir_all(parent)?;
    }
    let listener = Arc::new(Listener::bind(&endpoint, MAX_CONNECTIONS as u32)?);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let shared = Arc::new(Shared {
        dir: dir.to_owned(),
        shell,
        table: Mutex::default(),
        runtime: runtime.handle().clone(),
        next: 1.into(),
        connections: 0.into(),
        stop: false.into(),
    });
    let (at, on) = (shared.clone(), listener.clone());
    let accept = thread::Builder::new()
        .name("rightkit-pty-keeper".into())
        .spawn(move || {
            while !at.stop.load(Ordering::SeqCst) {
                match on.accept() {
                    Ok(Accepted::Conn(conn)) if !at.stop.load(Ordering::SeqCst) => {
                        if at.connections.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                            at.connections.fetch_sub(1, Ordering::SeqCst);
                            continue;
                        }
                        let at = at.clone();
                        thread::spawn(move || {
                            connection(&at, conn);
                            at.connections.fetch_sub(1, Ordering::SeqCst);
                        });
                    }
                    Ok(_) => {}
                    Err(_) => thread::sleep(std::time::Duration::from_millis(200)),
                }
            }
        })?;
    Ok(Server {
        shared,
        listener,
        accept: Some(accept),
        runtime: Some(runtime),
    })
}

fn read_line(reader: &mut dyn Read) -> Option<String> {
    let mut line = Vec::new();
    let mut byte = [0u8];
    while line.len() < 256 {
        reader.read_exact(&mut byte).ok()?;
        if byte[0] == b'\n' {
            return String::from_utf8(line).ok();
        }
        line.push(byte[0]);
    }
    None
}

struct Attached {
    session: u64,
    name: String,
    viewer: u64,
    output: Receiver<Vec<u8>>,
    input: mpsc::Sender<Vec<u8>>,
    /// Weak, so closing the session ends the shell while a client is still attached.
    control: mpsc::WeakSender<Control>,
}

enum Reply {
    Done(String),
    Attached(Attached),
}

fn answer(shared: &Arc<Shared>, line: &str) -> Result<Reply, Refusal> {
    let words: Vec<&str> = line.split_whitespace().collect();
    if words == ["forbid"] {
        shared.table().clear();
        return Ok(Reply::Done(String::new()));
    }
    if !allowed(&shared.dir) {
        shared.table().clear();
        return Err(Refusal::Off);
    }
    match words[..] {
        ["list"] => Ok(Reply::Done(shared.table().names().join(" "))),
        ["close", name] => shared
            .table()
            .remove(name)
            .map(|_| Reply::Done(String::new()))
            .ok_or(Refusal::Missing),
        [verb @ ("new" | "resume"), name, cols, rows] => {
            let cell = |text: &str| text.parse::<u16>().map_err(|_| Refusal::BadRequest);
            let size = PtySize::new(cell(rows)?.clamp(1, 1000), cell(cols)?.clamp(1, 1000));
            let mut table = shared.table();
            let live = if verb == "new" {
                table.add(name, || start(shared, name, size))?
            } else {
                table.get(name)?
            };
            let (send, output) = sync_channel(VIEWER_CHUNKS);
            // The newest viewer takes over; an older, silently lost one is cut off.
            let viewer = shared.id();
            // Under the table lock, so no output falls between the scrollback and the live bytes.
            let _ = send.try_send(live.back.snapshot());
            live.viewer = Some((viewer, send));
            // A full queue means a resize is already waiting; the client sends its size again.
            let _ = live.control.try_send(Control::Resize(size));
            Ok(Reply::Attached(Attached {
                session: live.id,
                name: name.to_owned(),
                viewer,
                output,
                input: live.input.clone(),
                control: live.control.downgrade(),
            }))
        }
        _ => Err(Refusal::BadRequest),
    }
}

fn start(shared: &Arc<Shared>, name: &str, size: PtySize) -> Result<Live, Refusal> {
    let _runtime = shared.runtime.enter();
    let mut command = PtyCommand::from_argv(&shared.shell).map_err(|_| Refusal::Failed)?;
    command.size(size);
    if let Some(home) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) {
        command.current_dir(home);
    }
    let mut child = command.spawn().map_err(|_| Refusal::Failed)?;
    let reader = child.take_reader().map_err(|_| Refusal::Failed)?;
    let writer = child.take_writer().map_err(|_| Refusal::Failed)?;
    let (Some(reader), Some(writer)) = (reader, writer) else {
        return Err(Refusal::Failed);
    };
    let process = child.process_handle().map_err(|_| Refusal::Failed)?;
    let (input, input_rx) = mpsc::channel(64);
    let (control, mut control_rx) = mpsc::channel(8);
    let id = shared.id();
    shared.runtime.spawn(write_input(writer, input_rx));
    shared
        .runtime
        .spawn(read_output(shared.clone(), name.to_owned(), id, reader));
    shared.runtime.spawn(async move {
        let mut exited = tokio::task::spawn_blocking(move || process.wait());
        loop {
            tokio::select! {
                _ = &mut exited => {
                    // Closes the Windows pseudoconsole, so the output ends.
                    let _ = child.try_wait();
                    break;
                }
                next = control_rx.recv() => match next {
                    // A terminal that is already gone needs no size.
                    Some(Control::Resize(size)) => { let _ = child.resize(size); }
                    None => break,
                },
            }
        }
        let _ = child.cancel(Default::default()).await;
    });
    Ok(Live {
        id,
        back: Scrollback::default(),
        viewer: None,
        input,
        control,
    })
}

async fn write_input(mut writer: PtyWriter, mut input: mpsc::Receiver<Vec<u8>>) {
    while let Some(bytes) = input.recv().await {
        if writer.write_input(&bytes).await.is_err() {
            break;
        }
    }
}

async fn read_output(shared: Arc<Shared>, name: String, id: u64, mut reader: PtyReader) {
    let mut chunk = vec![0u8; 4096];
    loop {
        let read = reader.read(&mut chunk).await;
        let mut table = shared.table();
        let Ok(live) = table.get(&name) else { return };
        if live.id != id {
            return;
        }
        match read {
            Ok(n) if n > 0 => {
                live.back.push(&chunk[..n]);
                if let Some((_, send)) = &live.viewer
                    && send.try_send(chunk[..n].to_vec()).is_err()
                {
                    // Too slow: it resumes and reads the scrollback.
                    live.viewer = None;
                }
            }
            _ => {
                table.remove(&name);
                return;
            }
        }
    }
}

fn connection(shared: &Arc<Shared>, conn: Conn) {
    let Conn {
        mut reader,
        mut writer,
        shutdown,
        ..
    } = conn;
    let Some(line) = read_line(&mut reader) else {
        return;
    };
    let attached = match answer(shared, &line) {
        Ok(Reply::Attached(attached)) => attached,
        Ok(Reply::Done(text)) => {
            // A client that left needs no reply.
            let _ = writeln!(writer, "ok {text}");
            return;
        }
        Err(refusal) => {
            let _ = writeln!(writer, "no {refusal}");
            return;
        }
    };
    let Attached {
        session,
        name,
        viewer,
        output,
        input,
        control,
    } = attached;
    let pump = thread::spawn(move || {
        if writeln!(writer, "ok ").is_ok() {
            for bytes in output {
                if writer
                    .write_all(&bytes)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        }
        shutdown();
    });
    // Ends when the client goes, or when `shutdown` cuts it off.
    let _ = read_frames(shared, &mut reader, &input, &control);
    drop((input, control));
    if let Ok(live) = shared.table().get(&name)
        && live.id == session
        && live.viewer.as_ref().is_some_and(|(id, _)| *id == viewer)
    {
        live.viewer = None;
    }
    // A panicked pump has nothing left to write.
    let _ = pump.join();
}

fn read_frames(
    shared: &Shared,
    reader: &mut dyn Read,
    input: &mpsc::Sender<Vec<u8>>,
    control: &mpsc::WeakSender<Control>,
) -> io::Result<()> {
    loop {
        let mut head = [0u8; 3];
        reader.read_exact(&mut head)?;
        let length = usize::from(u16::from_be_bytes([head[1], head[2]]));
        if length > MAX_FRAME {
            return Ok(());
        }
        let mut body = vec![0u8; length];
        reader.read_exact(&mut body)?;
        if !allowed(&shared.dir) {
            return Ok(());
        }
        match (head[0], &body[..]) {
            (INPUT, _) => {
                if input.blocking_send(body).is_err() {
                    return Ok(());
                }
            }
            (RESIZE, &[a, b, c, d]) => {
                let cols = u16::from_be_bytes([a, b]).clamp(1, 1000);
                let rows = u16::from_be_bytes([c, d]).clamp(1, 1000);
                let Some(control) = control.upgrade() else {
                    return Ok(());
                };
                if control
                    .blocking_send(Control::Resize(PtySize::new(rows, cols)))
                    .is_err()
                {
                    return Ok(());
                }
            }
            _ => return Ok(()),
        }
    }
}
