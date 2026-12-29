//! mpv as a supervised helper process (gap G4), or, with the `libmpv` feature, inside the host process
//! (`EmbeddedMpv`). The points below describe the helper; both take the same controls and report the same state.
//!
//! * One helper per [`Mpv`]: an owned child (`rightkit-child-process`), contained, killed with its tree, never orphaned.
//! * Control is mpv's JSON IPC over a private per-launch channel: a Unix socket inside a fresh `0700` directory on
//!   macOS and Linux, a named pipe with a 128-bit random name on Windows. Never a TCP port.
//! * Only typed [`Control`]s and validated [`Source`]s reach mpv. A source is handed over through IPC `loadfile`,
//!   never on the command line, so it never shows up in a process listing. No script, config or user option loads.
//! * State is folded into one [`PlayerState`] with a session id per load; messages of an earlier file are dropped,
//!   and position ticks are published at most about four times a second.
//!
//! Hardware decode is asked for with `hwdec=auto-safe`; what was actually used is `hwdec_current` in the state.

#[cfg(feature = "libmpv")]
mod embedded;
mod find;
mod ipc;
mod state;
#[cfg(any(windows, all(target_os = "macos", feature = "libmpv")))]
pub mod surface;

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use rightkit_child_process::{OwnedChild, OwnedCommand};
use rightkit_sidecar::{read_json_line_async, FrameError};
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

#[cfg(feature = "libmpv")]
pub use embedded::{EmbeddedConfig, EmbeddedMpv};
pub use find::find_mpv;
pub use state::{Chapter, PlayerState, Status, Track};

use state::{Publish, Reducer};

/// How long the helper has to open its IPC channel after launch.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a quitting helper gets before its tree is killed.
const QUIT_GRACE: Duration = Duration::from_secs(2);
/// Minimum gap between two position-only publications (about 4 Hz).
const TICK: Duration = Duration::from_millis(250);
/// Longest line accepted from the helper; a longer one is dropped without being held in memory.
const MAX_LINE: usize = 8 * 1024 * 1024;

/// Fixed protocol list for the demuxer's nested opens (HLS segments and the like).
const PROTOCOL_WHITELIST: &str = "[file,http,https,tcp,tls,crypto]";

#[derive(Debug, Clone)]
pub struct MpvConfig {
    /// Absolute path to a verified mpv executable (see [`find_mpv`]).
    pub binary: PathBuf,
    /// Windows: render into this native window handle (`--wid`). `None` gives mpv its own window.
    pub wid: Option<i64>,
    /// Title of mpv's own window when it has one.
    pub title: String,
    /// Extra flags chosen by the host from its own fixed set (for example `--fs`). Each must start with `--`
    /// and is refused if it names an option that loads code, config or a different IPC channel.
    pub extra_safe_flags: Vec<String>,
}

/// What to play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// `https://…`, or `http://127.0.0.1:<port>/…` (the local stream server). Nothing else.
    Url(String),
    /// An existing local file, by absolute path. The host resolves it from its own file grant, never from UI text.
    File(PathBuf),
}

/// Presentation presets for subtitles. Each preset writes all four underlying mpv properties
/// (`sub-border-style`, `sub-back-color`, `sub-outline-size`, `sub-shadow-offset`) so switching
/// presets never leaves stale styling behind.
///
/// Under mpv's default settings, ASS/SSA subtitle tracks keep their own embedded styling; these
/// presets govern plain-text subtitles (SRT, WebVTT, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SubtitleStyle {
    /// Clean white text with visible drop shadow and outline, no background box.
    DropShadow,
    /// Semi-transparent dark backdrop box behind subtitle lines.
    TranslucentBox,
    /// High-contrast opaque dark backdrop box for bright scenes.
    HighContrastBox,
}

/// The typed command set. There is no raw mpv command.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Control {
    Pause,
    Resume,
    TogglePause,
    SeekAbsolute(f64),
    SeekRelative(f64),
    /// 0 to 130.
    Volume(f64),
    /// 0.25 to 4.
    Speed(f64),
    AudioTrack(i64),
    /// `None` turns subtitles off.
    SubtitleTrack(Option<i64>),
    /// Attach and select an external subtitle file or HTTPS URL (`sub-add`).
    ///
    /// Fetching an `https://` URL can block `control()` until the remote resource responds; call
    /// `control()` off the UI thread when attaching remote subtitles.
    AddSubtitle {
        source: Source,
        title: Option<String>,
        lang: Option<String>,
    },
    /// Subtitle timing offset in seconds, clamped to `-60.0..=60.0` (non-finite refused).
    SubtitleDelay(f64),
    /// Subtitle font scale multiplier, clamped to `0.5..=2.5` (non-finite refused).
    SubtitleScale(f64),
    /// Vertical subtitle position (`50..=100`, where `100` is the bottom edge).
    SubtitlePos(i64),
    /// Visual presentation preset (sets `sub-border-style`, `sub-back-color`, `sub-outline-size`, `sub-shadow-offset`).
    SubtitleStyle(SubtitleStyle),
    /// Keep mpv's own window above other windows.
    KeepAbove(bool),
    /// mpv's own window, full screen or not.
    FullScreen(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MpvError {
    /// The binary is missing or could not be started.
    Launch(String),
    /// The helper did not open its IPC channel in time.
    Connect(String),
    /// The helper is gone.
    NotRunning,
    /// The source or a flag was refused before anything was sent.
    Refused(String),
}

impl fmt::Display for MpvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MpvError::Launch(e) => write!(f, "mpv could not start: {e}"),
            MpvError::Connect(e) => write!(f, "mpv control channel: {e}"),
            MpvError::NotRunning => write!(f, "mpv is not running"),
            MpvError::Refused(e) => write!(f, "refused: {e}"),
        }
    }
}

impl std::error::Error for MpvError {}

type Callback = Arc<dyn Fn(PlayerState) + Send + Sync>;

/// Locks a mutex, recovering the data if another thread panicked while holding it.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Shared between the caller and the IO thread.
struct Shared {
    reducer: Mutex<Reducer>,
    on_state: Callback,
}

impl Shared {
    fn publish(&self) {
        let state = lock(&self.reducer).state.clone();
        (self.on_state)(state);
    }

    /// Folds one message in and publishes what it changed; position ticks at most every [`TICK`].
    fn handle(&self, msg: &ipc::Incoming, last_publish: &mut Instant) {
        let publish = lock(&self.reducer).apply(msg);
        let now = Instant::now();
        let due = match publish {
            Publish::No => false,
            Publish::Now => true,
            Publish::Tick => now.duration_since(*last_publish) >= TICK,
        };
        if due {
            *last_publish = now;
            self.publish();
        }
    }
}

/// A running mpv helper.
pub struct Mpv {
    shared: Arc<Shared>,
    tx: mpsc::UnboundedSender<Value>,
    child: Mutex<Option<OwnedChild>>,
    endpoint: Endpoint,
    io: Option<thread::JoinHandle<()>>,
    /// Disconnects when the IO thread ends; lets shutdown wait on that signal with a deadline.
    io_done: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl Mpv {
    /// Launches the helper and connects to it. `on_state` is called from the IO thread on changes it sees; `load` does not call it for its own.
    pub fn start(
        cfg: MpvConfig,
        on_state: impl Fn(PlayerState) + Send + Sync + 'static,
    ) -> Result<Self, MpvError> {
        if !cfg.binary.is_absolute() || !cfg.binary.is_file() {
            return Err(MpvError::Launch(
                "binary is not an existing absolute path".into(),
            ));
        }
        let args = launch_args(&cfg)?;
        let embedded = cfg.wid.is_some();
        let endpoint = Endpoint::new().map_err(|e| MpvError::Launch(e.to_string()))?;

        let mut command = OwnedCommand::new(&cfg.binary);
        command
            .command_mut()
            .args(&args)
            .arg(format!("--input-ipc-server={}", endpoint.name()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command.kill_on_parent_exit(true);
        let child = command
            .spawn()
            .map_err(|e| MpvError::Launch(e.to_string()))?;

        let shared = Arc::new(Shared {
            reducer: Mutex::new(Reducer::default()),
            on_state: Arc::new(on_state),
        });
        let (tx, rx) = mpsc::unbounded_channel::<Value>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let io_shared = shared.clone();
        let name = endpoint.name();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let io = thread::Builder::new()
            .name("rightkit-mpv-io".into())
            .spawn(move || {
                // Dropped when the thread ends, which disconnects `done_rx`.
                let _done = done_tx;
                io_thread(name, io_shared, rx, ready_tx);
            })
            .map_err(|e| MpvError::Launch(e.to_string()))?;

        let mut mpv = Mpv {
            shared,
            tx,
            child: Mutex::new(Some(child)),
            endpoint,
            io: Some(io),
            io_done: Mutex::new(Some(done_rx)),
        };
        match ready_rx.recv_timeout(CONNECT_TIMEOUT + Duration::from_secs(1)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                mpv.shutdown();
                return Err(MpvError::Connect(e));
            }
            Err(_) => {
                mpv.shutdown();
                return Err(MpvError::Connect("timed out".into()));
            }
        }
        for (id, name) in ipc::OBSERVED {
            mpv.send(ipc::observe(*id, name))?;
        }
        for command in key_bindings(embedded) {
            mpv.send(command)?;
        }
        Ok(mpv)
    }

    /// Starts a new session with `source`, optionally at `start_at` seconds. The previous file, if any, is replaced.
    /// Never calls `on_state` on the caller's thread, so a caller may hold its own lock; read `state()` for the result.
    pub fn load(&self, source: &Source, start_at: Option<f64>) -> Result<(), MpvError> {
        let commands = load_commands(source, start_at)?;
        lock(&self.shared.reducer).begin();
        let sent = commands.into_iter().try_for_each(|c| self.send(c));
        if sent.is_err() {
            // The helper is gone, so nothing will ever end the loading state.
            lock(&self.shared.reducer).fail("helper_exited");
        }
        sent
    }

    pub fn control(&self, c: Control) -> Result<(), MpvError> {
        let commands = control_commands(c)?;
        commands.into_iter().try_for_each(|cmd| self.send(cmd))
    }

    /// The latest folded state.
    pub fn state(&self) -> PlayerState {
        lock(&self.shared.reducer).state.clone()
    }

    /// True while the helper process runs.
    pub fn is_alive(&self) -> bool {
        match lock(&self.child).as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    /// The helper's process id, for the host's process-tree measurements.
    pub fn pid(&self) -> Option<u32> {
        lock(&self.child).as_ref().map(|c| c.id())
    }

    /// Asks mpv to quit, waits briefly, then kills the tree. Nothing is left running.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn send(&self, command: Value) -> Result<(), MpvError> {
        self.tx.send(command).map_err(|_| MpvError::NotRunning)
    }

    /// Tears the helper down. Returns how many teardown steps failed (child kill, IO thread panic or not ending in
    /// time); the helper is gone either way.
    fn shutdown(&mut self) -> usize {
        let mut failed = 0;
        // A closed channel means the IO thread is already gone, so there is nothing to wait for.
        let quit_sent = self.tx.send(json!(["quit"])).is_ok();
        if let Some(mut child) = lock(&self.child).take() {
            let grace = if quit_sent {
                QUIT_GRACE
            } else {
                Duration::ZERO
            };
            failed += usize::from(child.wait_then_kill(grace).is_err());
        }
        if let Some(io) = self.io.take() {
            // The channel closed with the process, so the IO thread ends; do not wait on it forever.
            let done = lock(&self.io_done).take();
            let ended = match done {
                Some(rx) => matches!(
                    rx.recv_timeout(Duration::from_secs(2)),
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
                ),
                None => io.is_finished(),
            };
            if ended {
                failed += usize::from(io.join().is_err());
            } else {
                failed += 1;
            }
        }
        failed += self.endpoint.cleanup();
        failed
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        if lock(&self.child).is_some() || self.io.is_some() {
            self.shutdown();
        }
    }
}

/// Maximum length of a subtitle track title or language tag passed to `sub-add`.
const MAX_SUBTITLE_LABEL_CHARS: usize = 128;

fn validate_label(kind: &str, text: &str) -> Result<String, MpvError> {
    if text.chars().count() > MAX_SUBTITLE_LABEL_CHARS || text.chars().any(char::is_control) {
        return Err(MpvError::Refused(format!("invalid subtitle {kind}")));
    }
    Ok(text.to_owned())
}

/// The mpv IPC command(s) of a typed control.
fn control_commands(c: Control) -> Result<Vec<Value>, MpvError> {
    Ok(match c {
        Control::Pause => vec![ipc::set_property("pause", json!(true))],
        Control::Resume => vec![ipc::set_property("pause", json!(false))],
        Control::TogglePause => vec![json!(["cycle", "pause"])],
        Control::SeekAbsolute(s) => vec![json!(["seek", finite(s)?.max(0.0), "absolute"])],
        Control::SeekRelative(s) => vec![json!(["seek", finite(s)?, "relative"])],
        Control::Volume(v) => vec![ipc::set_property(
            "volume",
            json!(finite(v)?.clamp(0.0, 130.0)),
        )],
        Control::Speed(v) => vec![ipc::set_property(
            "speed",
            json!(finite(v)?.clamp(0.25, 4.0)),
        )],
        Control::AudioTrack(id) => vec![ipc::set_property("aid", json!(id))],
        Control::SubtitleTrack(Some(id)) => vec![ipc::set_property("sid", json!(id))],
        Control::SubtitleTrack(None) => vec![ipc::set_property("sid", json!("no"))],
        Control::AddSubtitle {
            source,
            title,
            lang,
        } => {
            let target = validate_source(&source)?;
            let mut args = vec![json!("sub-add"), json!(target), json!("select")];
            match (title, lang) {
                (Some(t), Some(l)) => {
                    args.push(json!(validate_label("title", &t)?));
                    args.push(json!(validate_label("lang", &l)?));
                }
                (Some(t), None) => {
                    args.push(json!(validate_label("title", &t)?));
                }
                (None, Some(l)) => {
                    args.push(json!(""));
                    args.push(json!(validate_label("lang", &l)?));
                }
                (None, None) => {}
            }
            vec![Value::Array(args)]
        }
        Control::SubtitleDelay(s) => vec![ipc::set_property(
            "sub-delay",
            json!(finite(s)?.clamp(-60.0, 60.0)),
        )],
        Control::SubtitleScale(s) => vec![ipc::set_property(
            "sub-scale",
            json!(finite(s)?.clamp(0.5, 2.5)),
        )],
        Control::SubtitlePos(p) => vec![ipc::set_property("sub-pos", json!(p.clamp(50, 100)))],
        Control::SubtitleStyle(style) => {
            let (border_style, back, outline, shadow) = match style {
                SubtitleStyle::DropShadow => ("outline-and-shadow", "#80000000", 2.5_f64, 2.0_f64),
                SubtitleStyle::TranslucentBox => ("background-box", "#A6000000", 1.0_f64, 4.0_f64),
                SubtitleStyle::HighContrastBox => ("background-box", "#E6000000", 0.5_f64, 4.0_f64),
            };
            vec![
                ipc::set_property("sub-border-style", json!(border_style)),
                ipc::set_property("sub-back-color", json!(back)),
                ipc::set_property("sub-outline-size", json!(outline)),
                ipc::set_property("sub-shadow-offset", json!(shadow)),
            ]
        }
        Control::KeepAbove(on) => vec![ipc::set_property("ontop", json!(on))],
        Control::FullScreen(on) => vec![ipc::set_property("fullscreen", json!(on))],
    })
}

/// The commands that replace the current file with `source`, in order.
fn load_commands(source: &Source, start_at: Option<f64>) -> Result<[Value; 3], MpvError> {
    let target = validate_source(source)?;
    let start = match start_at {
        Some(s) if s.is_finite() && s > 0.0 => format!("{s:.3}"),
        _ => "none".to_owned(),
    };
    // `start` applies to the next file loaded; it is reset on every load.
    Ok([
        ipc::set_property("start", json!(start)),
        ipc::set_property("pause", json!(false)),
        json!(["loadfile", target, "replace"]),
    ])
}

fn finite(v: f64) -> Result<f64, MpvError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(MpvError::Refused("not a finite number".into()))
    }
}

/// Options that load code or configuration, or open another control channel. Never accepted from a host.
const FORBIDDEN_FLAGS: &[&str] = &[
    "--script",
    "--scripts",
    "--load-scripts",
    "--config",
    "--include",
    "--input-ipc-server",
    "--input-ipc-client",
    "--input-conf",
    "--ytdl",
    "--script-opts",
    "--profile",
    "--use-filedir-conf",
    "--log-file",
    "--dump-stats",
    "--watch-later-dir",
    "--demuxer-lavf-o",
    "--stream-lavf-o",
    "--load-unsafe-playlists",
];

/// Keys and clicks in the picture do what the host's own controls do. Those the host has to act on are passed to it; an
/// embedded picture has no default bindings, a player in its own window keeps mpv's for the rest.
fn key_bindings(embedded: bool) -> Vec<serde_json::Value> {
    let mut all = vec![
        ipc::bind("SPACE", "cycle pause"),
        ipc::bind("k", "cycle pause"),
        ipc::bind("LEFT", "seek -10"),
        ipc::bind("RIGHT", "seek 30"),
        ipc::forward("UP", "ArrowUp"),
        ipc::forward("DOWN", "ArrowDown"),
        ipc::forward("n", "n"),
        ipc::forward("s", "s"),
    ];
    if embedded {
        all.extend([
            ipc::bind("MBTN_LEFT", "cycle pause"),
            ipc::forward("MBTN_LEFT_DBL", "f"),
            ipc::forward("f", "f"),
            ipc::forward("m", "m"),
            ipc::forward("ESC", "Escape"),
        ]);
    }
    all
}

fn launch_args(cfg: &MpvConfig) -> Result<Vec<String>, MpvError> {
    let title: String = cfg
        .title
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    let mut args = vec![
        "--idle=yes".to_owned(),
        "--no-config".to_owned(),
        "--load-scripts=no".to_owned(),
        "--ytdl=no".to_owned(),
        // mpv's own on-screen controller only in its own window: embedded, the host draws the controls, and an OSC
        // under them would wake on every hover and duplicate them.
        format!("--osc={}", if cfg.wid.is_some() { "no" } else { "yes" }),
        "--keep-open=yes".to_owned(),
        "--hwdec=auto-safe".to_owned(),
        "--vo=gpu-next".to_owned(),
        "--force-window=immediate".to_owned(),
        format!(
            "--input-default-bindings={}",
            if cfg.wid.is_some() { "no" } else { "yes" }
        ),
        "--save-position-on-quit=no".to_owned(),
        "--resume-playback=no".to_owned(),
        "--load-unsafe-playlists=no".to_owned(),
        format!("--demuxer-lavf-o-add=protocol_whitelist={PROTOCOL_WHITELIST}"),
        format!("--title={title}"),
    ];
    if let Some(wid) = cfg.wid {
        args.push(format!("--wid={wid}"));
    }
    for flag in &cfg.extra_safe_flags {
        let key = flag.split('=').next().unwrap_or_default();
        let key = key
            .strip_prefix("--no-")
            .map(|k| format!("--{k}"))
            .unwrap_or_else(|| key.to_owned());
        let refused = !flag.starts_with("--")
            || flag.chars().any(char::is_control)
            || FORBIDDEN_FLAGS
                .iter()
                .any(|f| key == *f || key.starts_with(&format!("{f}-")));
        if refused {
            return Err(MpvError::Refused(format!("flag {key}")));
        }
        args.push(flag.clone());
    }
    Ok(args)
}

fn validate_source(source: &Source) -> Result<String, MpvError> {
    match source {
        Source::Url(url) => {
            if url.len() > 8192 || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
                return Err(MpvError::Refused("malformed url".into()));
            }
            let lower = url.to_ascii_lowercase();
            // The authority ends at the first `/`, `?` or `#`. Only a port may follow the address inside it, so
            // no URL parser can read userinfo and another host out of an accepted string.
            let loopback = lower.strip_prefix("http://127.0.0.1:").is_some_and(|rest| {
                let port = rest.split(['/', '?', '#']).next().unwrap_or_default();
                port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|p| p > 0)
            });
            if lower.starts_with("https://") || loopback {
                Ok(url.clone())
            } else {
                Err(MpvError::Refused(
                    "only https or the local stream server".into(),
                ))
            }
        }
        Source::File(path) => {
            if !path.is_absolute() || !path.is_file() {
                return Err(MpvError::Refused("not an existing absolute file".into()));
            }
            path.to_str()
                .map(str::to_owned)
                .ok_or_else(|| MpvError::Refused("path is not valid UTF-8".into()))
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// IO thread
// ---------------------------------------------------------------------------------------------------------------

fn io_thread(
    name: String,
    shared: Arc<Shared>,
    rx: mpsc::UnboundedReceiver<Value>,
    ready: std::sync::mpsc::Sender<Result<(), String>>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            report_ready(&ready, Err(e.to_string()));
            return;
        }
    };
    runtime.block_on(async move {
        let stream = match connect(&name).await {
            Ok(s) => s,
            Err(e) => {
                report_ready(&ready, Err(e));
                return;
            }
        };
        if !report_ready(&ready, Ok(())) {
            // `start` already gave up waiting, so nobody will use this channel.
            return;
        }
        run_io(stream, shared, rx).await;
    });
}

/// Tells `start` how the connect went. False when `start` has stopped listening.
fn report_ready(
    ready: &std::sync::mpsc::Sender<Result<(), String>>,
    outcome: Result<(), String>,
) -> bool {
    ready.send(outcome).is_ok()
}

#[cfg(unix)]
type Stream = tokio::net::UnixStream;
#[cfg(windows)]
type Stream = tokio::net::windows::named_pipe::NamedPipeClient;

async fn connect(name: &str) -> Result<Stream, String> {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    loop {
        #[cfg(unix)]
        let attempt = tokio::net::UnixStream::connect(name).await;
        #[cfg(windows)]
        let attempt = tokio::net::windows::named_pipe::ClientOptions::new().open(name);
        match attempt {
            Ok(stream) => return Ok(stream),
            Err(e) if Instant::now() >= deadline => return Err(e.to_string()),
            Err(_) => {
                tokio::time::sleep_until(tokio::time::Instant::now() + Duration::from_millis(50))
                    .await
            }
        }
    }
}

async fn run_io<S: AsyncRead + AsyncWrite>(
    stream: S,
    shared: Arc<Shared>,
    rx: mpsc::UnboundedReceiver<Value>,
) {
    let (read, write) = tokio::io::split(stream);
    // A partly read line is lost when its read is dropped, so reading and writing are separate loops: a command
    // never interrupts a line. The first loop to end closes the channel.
    tokio::select! {
        () = read_loop(BufReader::new(read), &shared) => {}
        () = write_loop(write, &shared, rx) => {}
    }
    // Both loops are dropped, and `rx` with them, so a later `load` fails by itself. One accepted while `on_state`
    // held up the ending loop is still loading, and nothing else will ever finish it.
    let stranded = {
        let mut reducer = lock(&shared.reducer);
        let stranded = reducer.state.status == Status::Loading;
        if stranded {
            reducer.fail("helper_exited");
        }
        stranded
    };
    if stranded {
        shared.publish();
    }
}

async fn read_loop<R: AsyncBufRead + Unpin>(mut reader: R, shared: &Shared) {
    let mut buffer = Vec::new();
    let mut last_publish = Instant::now() - TICK;
    loop {
        match read_json_line_async::<_, Value>(&mut reader, &mut buffer, MAX_LINE).await {
            Ok(Some(value)) => {
                let Some(msg) = ipc::parse(&value) else {
                    continue;
                };
                shared.handle(&msg, &mut last_publish);
            }
            // A line that is not JSON or not UTF-8, or one over the limit, is skipped; the reader is at the next line.
            Err(
                FrameError::Json(_) | FrameError::TooLarge { .. } | FrameError::InvalidUtf8 { .. },
            ) => {}
            // The helper closed the channel: it quit or crashed.
            Ok(None) | Err(_) => {
                lock(&shared.reducer).fail("helper_exited");
                shared.publish();
                return;
            }
        }
    }
}

async fn write_loop<W: AsyncWrite + Unpin>(
    mut write: W,
    shared: &Shared,
    mut rx: mpsc::UnboundedReceiver<Value>,
) {
    let mut next_id: u64 = 1;
    while let Some(command) = rx.recv().await {
        let line = ipc::request(next_id, command);
        next_id += 1;
        if write.write_all(line.as_bytes()).await.is_err() || write.flush().await.is_err() {
            lock(&shared.reducer).fail("ipc_failed");
            shared.publish();
            return;
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Private channel
// ---------------------------------------------------------------------------------------------------------------

fn random_hex(bytes: usize) -> std::io::Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

/// The per-launch IPC endpoint.
struct Endpoint {
    #[cfg(unix)]
    dir: Option<PathBuf>,
    name: String,
}

impl Endpoint {
    #[cfg(unix)]
    fn new() -> std::io::Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let dir = std::env::temp_dir().join(format!("rk-mpv-{}", random_hex(8)?));
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let name = dir
            .join("ipc")
            .to_str()
            .ok_or_else(|| std::io::Error::other("temp path is not UTF-8"))?
            .to_owned();
        Ok(Self {
            dir: Some(dir),
            name,
        })
    }

    #[cfg(windows)]
    fn new() -> std::io::Result<Self> {
        Ok(Self {
            name: format!(r"\\.\pipe\rk-mpv-{}", random_hex(16)?),
        })
    }

    fn name(&self) -> String {
        self.name.clone()
    }

    /// Removes the private socket directory. Returns 1 when it could not be fully removed, else 0.
    fn cleanup(&mut self) -> usize {
        #[cfg(unix)]
        if let Some(dir) = self.dir.take() {
            return match rightkit_fs::remove_tree(&dir, &rightkit_fs::RemoveOptions::new()) {
                Ok(report) => usize::from(report.retained > 0),
                Err(_) => 1,
            };
        }
        0
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        // Nothing can be done about a leftover directory while dropping; the count is for `shutdown`.
        self.cleanup();
    }
}

// Compile-time check that the players can cross threads.
const _: fn() = || {
    fn is<T: Send + Sync>() {}
    is::<Mpv>();
    #[cfg(feature = "libmpv")]
    is::<EmbeddedMpv>();
};

/// Exposed for hosts that verify a staged binary before use.
pub fn is_executable_file(path: &Path) -> bool {
    path.is_absolute() && path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> MpvConfig {
        MpvConfig {
            binary: PathBuf::from("/usr/bin/mpv"),
            wid: None,
            title: "Player".into(),
            extra_safe_flags: Vec::new(),
        }
    }

    // rk-test: pure
    #[test]
    fn launch_args_are_locked_down() {
        let args = launch_args(&cfg()).unwrap();
        for required in [
            "--no-config",
            "--load-scripts=no",
            "--ytdl=no",
            "--idle=yes",
        ] {
            assert!(args.iter().any(|a| a == required), "{required}");
        }
        assert!(!args.iter().any(|a| a.starts_with("--wid")));
        assert!(args.iter().any(|a| a == "--osc=yes"));
        let mut with_wid = cfg();
        with_wid.wid = Some(1234);
        let embedded = launch_args(&with_wid).unwrap();
        assert!(embedded.iter().any(|a| a == "--wid=1234"));
        assert!(embedded.iter().any(|a| a == "--osc=no"));
    }

    // rk-test: pure
    #[test]
    fn extra_flags_cannot_load_code_or_open_channels() {
        for bad in [
            "--script=/tmp/x.lua",
            "--scripts-append=x",
            "--load-scripts=yes",
            "--config-dir=/tmp",
            "--input-ipc-server=/tmp/s",
            "--no-ytdl",
            "--ytdl-format=best",
            "--stream-lavf-o=protocol_whitelist=all",
            "--load-unsafe-playlists=yes",
            "fs",
            "--title=\nx",
        ] {
            let mut c = cfg();
            c.extra_safe_flags = vec![bad.into()];
            assert!(launch_args(&c).is_err(), "{bad}");
        }
        let mut c = cfg();
        c.extra_safe_flags = vec!["--fs".into(), "--volume=50".into()];
        assert!(launch_args(&c).is_ok());
    }

    // rk-test: pure
    #[test]
    fn sources_are_https_loopback_or_existing_files() {
        assert!(validate_source(&Source::Url("https://example.com/a.mkv".into())).is_ok());
        assert!(validate_source(&Source::Url("http://127.0.0.1:4000/s/abc".into())).is_ok());
        assert!(validate_source(&Source::Url("http://127.0.0.1:4000?t=a@b".into())).is_ok());
        for bad in [
            "http://example.com/a.mkv",
            "http://127.0.0.1.evil.com/a",
            "http://127.0.0.1:1@attacker.example/a.mkv",
            "http://127.0.0.1:80\\@attacker.example/a.mkv",
            "http://127.0.0.1:/a",
            "http://127.0.0.1:0/a",
            "http://127.0.0.1:65536/a",
            "http://localhost:80/a",
            "file:///etc/passwd",
            "ytdl://x",
            "https://a b",
            "",
        ] {
            assert!(validate_source(&Source::Url(bad.into())).is_err(), "{bad}");
        }
        assert!(validate_source(&Source::File(PathBuf::from("relative.mkv"))).is_err());
        assert!(validate_source(&Source::File(PathBuf::from("/definitely/not/here.mkv"))).is_err());
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(validate_source(&Source::File(file.path().to_path_buf())).is_ok());
    }

    // rk-test: pure
    #[test]
    fn subtitle_controls_validate_and_emit_separate_ipc_items() {
        let add = control_commands(Control::AddSubtitle {
            source: Source::Url("https://subs.example.com/en.vtt".into()),
            title: Some("English (CC)".into()),
            lang: Some("eng".into()),
        })
        .unwrap();
        assert_eq!(
            add,
            vec![json!([
                "sub-add",
                "https://subs.example.com/en.vtt",
                "select",
                "English (CC)",
                "eng"
            ])]
        );

        let lang_only = control_commands(Control::AddSubtitle {
            source: Source::Url("https://subs.example.com/fr.srt".into()),
            title: None,
            lang: Some("fre".into()),
        })
        .unwrap();
        assert_eq!(
            lang_only,
            vec![json!([
                "sub-add",
                "https://subs.example.com/fr.srt",
                "select",
                "",
                "fre"
            ])]
        );

        // Refuse bad URLs, control chars, and oversized labels.
        assert!(control_commands(Control::AddSubtitle {
            source: Source::Url("file:///etc/passwd".into()),
            title: None,
            lang: None,
        })
        .is_err());
        assert!(control_commands(Control::AddSubtitle {
            source: Source::Url("https://subs.example.com/a.srt".into()),
            title: Some("bad\nline".into()),
            lang: None,
        })
        .is_err());
        assert!(control_commands(Control::AddSubtitle {
            source: Source::Url("https://subs.example.com/a.srt".into()),
            title: None,
            lang: Some("a".repeat(MAX_SUBTITLE_LABEL_CHARS + 1)),
        })
        .is_err());

        // Refuse NaN and infinity before clamping.
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(control_commands(Control::SubtitleDelay(bad)).is_err());
            assert!(control_commands(Control::SubtitleScale(bad)).is_err());
        }
        assert_eq!(
            control_commands(Control::SubtitleDelay(120.0)).unwrap(),
            vec![json!(["set_property", "sub-delay", 60.0])]
        );
        assert_eq!(
            control_commands(Control::SubtitleScale(0.1)).unwrap(),
            vec![json!(["set_property", "sub-scale", 0.5])]
        );
        assert_eq!(
            control_commands(Control::SubtitlePos(10)).unwrap(),
            vec![json!(["set_property", "sub-pos", 50])]
        );

        // Every SubtitleStyle writes all four mpv properties so switching back leaves no residue.
        for (style, want_border_style) in [
            (SubtitleStyle::DropShadow, "outline-and-shadow"),
            (SubtitleStyle::TranslucentBox, "background-box"),
            (SubtitleStyle::HighContrastBox, "background-box"),
        ] {
            let cmds = control_commands(Control::SubtitleStyle(style)).unwrap();
            assert_eq!(cmds.len(), 4);
            let props: Vec<&str> = cmds.iter().filter_map(|v| v[1].as_str()).collect();
            assert_eq!(
                props,
                vec![
                    "sub-border-style",
                    "sub-back-color",
                    "sub-outline-size",
                    "sub-shadow-offset",
                ]
            );
            assert_eq!(cmds[0][2].as_str(), Some(want_border_style));
        }
    }

    fn shared() -> Arc<Shared> {
        Arc::new(Shared {
            reducer: Mutex::new(Reducer::default()),
            on_state: Arc::new(|_| {}),
        })
    }

    // rk-test: contract
    #[test]
    fn a_command_does_not_cut_a_line_and_a_long_line_is_dropped() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let shared = shared();
            lock(&shared.reducer).begin();
            let (ours, theirs) = tokio::io::duplex(64 * 1024);
            let (tx, rx) = mpsc::unbounded_channel();
            let io = tokio::spawn(run_io(ours, shared.clone(), rx));
            let (read, mut write) = tokio::io::split(theirs);
            let mut sent = tokio::io::AsyncBufReadExt::lines(BufReader::new(read));
            write.write_all(&vec![b'x'; MAX_LINE + 1]).await.unwrap();
            write
                .write_all(b"\n{\"event\":\"start-file\"}\n{\"event\":\"property-change\",")
                .await
                .unwrap();
            // Let the reader take the half line before the command goes out.
            for _ in 0..64 {
                tokio::task::yield_now().await;
            }
            // The command goes out while the second half of the property line is still missing.
            tx.send(json!(["cycle", "pause"])).unwrap();
            assert!(sent.next_line().await.unwrap().is_some());
            write
                .write_all(b"\"name\":\"duration\",\"data\":9.0}\n")
                .await
                .unwrap();
            drop((write, sent));
            io.await.unwrap();
            let state = lock(&shared.reducer).state.clone();
            assert_eq!(state.duration, 9.0);
            assert_eq!(state.error.as_deref(), Some("helper_exited"));
        });
    }

    // rk-test: contract
    #[test]
    fn a_load_accepted_while_the_helper_exits_ends_in_error() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (tx, rx) = mpsc::unbounded_channel();
            let slot = Arc::new(std::sync::OnceLock::<std::sync::Weak<Shared>>::new());
            let seen = slot.clone();
            let loader = tx.clone();
            let loaded = std::sync::atomic::AtomicBool::new(false);
            let shared = Arc::new(Shared {
                reducer: Mutex::new(Reducer::default()),
                on_state: Arc::new(move |_| {
                    if !loaded.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        // What a `load` does while this publish still holds up the reader: `rx` is open.
                        let shared = seen.get().unwrap().upgrade().unwrap();
                        lock(&shared.reducer).begin();
                        loader.send(json!(["loadfile", "a.mkv"])).unwrap();
                    }
                }),
            });
            slot.set(Arc::downgrade(&shared)).unwrap();
            let (ours, theirs) = tokio::io::duplex(1024);
            drop(theirs);
            run_io(ours, shared.clone(), rx).await;
            assert!(tx.is_closed());
            let state = lock(&shared.reducer).state.clone();
            assert_eq!(state.status, Status::Error);
            assert_eq!(state.error.as_deref(), Some("helper_exited"));
        });
    }

    // rk-test: pure
    #[test]
    fn a_load_without_a_helper_ends_in_error() {
        let (tx, rx) = mpsc::unbounded_channel();
        drop(rx);
        let mpv = Mpv {
            shared: shared(),
            tx,
            child: Mutex::new(None),
            endpoint: Endpoint::new().unwrap(),
            io: None,
            io_done: Mutex::new(None),
        };
        let source = Source::Url("https://example.com/a.mkv".into());
        assert_eq!(mpv.load(&source, None), Err(MpvError::NotRunning));
        assert_eq!(mpv.state().status, Status::Error);
        assert_eq!(mpv.state().error.as_deref(), Some("helper_exited"));
    }

    // rk-test: contract
    #[test]
    fn real_mpv_session_when_installed() {
        let Some(binary) = find_mpv(&[], None, None) else {
            eprintln!("mpv not installed; skipped");
            return;
        };
        let states = Arc::new(Mutex::new(Vec::<PlayerState>::new()));
        let sink = states.clone();
        let mut config = cfg();
        config.binary = binary;
        config.extra_safe_flags = vec![
            "--vo=null".into(),
            "--ao=null".into(),
            "--force-window=no".into(),
        ];
        let mpv = Mpv::start(config, move |s| sink.lock().unwrap().push(s)).expect("start");
        assert!(mpv.is_alive());
        mpv.control(Control::Volume(55.0)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while mpv.state().volume != 55.0 && Instant::now() < deadline {
            thread::park_timeout(Duration::from_millis(20));
        }
        assert_eq!(mpv.state().volume, 55.0);
        mpv.send(serde_json::json!(["keypress", "n"])).unwrap();
        wait_for(&mpv, "the key", 5, |s| s.input == "n" && s.input_count == 1);
        let pid = mpv.pid().unwrap();
        mpv.stop();
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists()
                || cfg!(not(target_os = "linux"))
        );
    }

    fn wait_for(
        mpv: &Mpv,
        what: &str,
        secs: u64,
        pred: impl Fn(&PlayerState) -> bool,
    ) -> PlayerState {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            let s = mpv.state();
            if pred(&s) {
                return s;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {s:?}"
            );
            thread::park_timeout(Duration::from_millis(25));
        }
    }

    // rk-test: contract
    #[test]
    fn real_playback_when_mpv_and_ffmpeg_are_installed() {
        let Some(binary) = find_mpv(&[], None, None) else {
            eprintln!("mpv not installed; skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mkv");
        let made = rightkit_child_process::command_std("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=3:size=160x120:rate=25",
            ])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=3"])
            .args(["-shortest", "-c:v", "libx264", "-c:a", "aac"])
            .arg(&clip)
            .status();
        if !made.is_ok_and(|s| s.success()) {
            eprintln!("ffmpeg not available; skipped");
            return;
        }
        let mut config = cfg();
        config.binary = binary;
        config.extra_safe_flags = vec![
            "--vo=null".into(),
            "--ao=null".into(),
            "--force-window=no".into(),
        ];
        let mpv = Mpv::start(config, |_| {}).expect("start");

        mpv.load(&Source::File(clip.clone()), None).unwrap();
        let s = wait_for(&mpv, "playing", 10, |s| {
            s.status == Status::Playing && s.duration > 2.0
        });
        assert_eq!(s.session, 1);
        wait_for(&mpv, "tracks", 5, |s| s.audio_tracks.len() == 1);

        mpv.control(Control::Pause).unwrap();
        wait_for(&mpv, "paused", 5, |s| s.status == Status::Paused);
        mpv.control(Control::SeekAbsolute(2.0)).unwrap();
        wait_for(&mpv, "seeked", 5, |s| s.position >= 1.9);

        // A second load starts a new session; nothing of the first file leaks into it.
        mpv.load(&Source::File(clip.clone()), Some(1.0)).unwrap();
        let s = wait_for(&mpv, "second session playing", 10, |s| {
            s.session == 2 && s.status == Status::Playing
        });
        assert!(s.position >= 0.9, "start position honoured: {s:?}");
        wait_for(&mpv, "ended", 10, |s| s.status == Status::Ended);
        mpv.stop();
    }
}
