//! mpv inside the host process, through libmpv loaded at run time.
//!
//! * The same typed [`Control`]s, validated [`Source`]s and [`PlayerState`] as the helper backend: no raw command
//!   reaches libmpv, and no script, config or user option loads.
//! * libmpv is opened from an absolute path the host verified, so an LGPL build stays a replaceable library.
//! * Windows renders into a child window ([`crate::surface`], the `wid` option). macOS has no such option for an
//!   embedded player, so a render thread draws into the view [`crate::surface`] made.
//! * The library is never unloaded: libmpv and the FFmpeg behind it keep process-wide state.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::ipc::{self, Incoming};
use crate::state::Reducer;
use crate::{
    control_commands, key_bindings, load_commands, lock, Control, MpvError, PlayerState, Shared,
    Source, PROTOCOL_WHITELIST, TICK,
};

#[cfg(target_os = "macos")]
#[path = "render_macos.rs"]
mod render;

const EVENT_SHUTDOWN: c_int = 1;
const EVENT_START_FILE: c_int = 6;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
const EVENT_CLIENT_MESSAGE: c_int = 16;
const EVENT_PROPERTY_CHANGE: c_int = 22;
const FORMAT_STRING: c_int = 1;
/// The major client API version this crate is written against.
const API_MAJOR: std::ffi::c_ulong = 2;

#[repr(C)]
pub(crate) struct Event {
    id: c_int,
    _error: c_int,
    _reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct EventProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct EventEndFile {
    reason: c_int,
    _error: c_int,
}

#[repr(C)]
struct EventClientMessage {
    count: c_int,
    args: *const *const c_char,
}

pub(crate) type Handle = *mut c_void;

macro_rules! api {
    ($($(#[$when:meta])? $field:ident = $symbol:literal : $signature:ty,)*) => {
        /// The libmpv functions this crate calls.
        pub(crate) struct Api {
            $($(#[$when])? pub(crate) $field: $signature,)*
        }

        impl Api {
            fn open(path: &Path) -> Result<Self, MpvError> {
                // SAFETY: loading runs the library's initialisers; the path is the host's verified libmpv.
                let library = unsafe { libloading::Library::new(path) }
                    .map_err(|e| MpvError::Launch(format!("libmpv: {e}")))?;
                let api = Self {
                    $(
                        $(#[$when])?
                        // SAFETY: the signature is the one in libmpv's `client.h` and `render.h` for this symbol.
                        $field: *unsafe { library.get::<$signature>($symbol) }
                            .map_err(|e| MpvError::Launch(format!("libmpv: {e}")))?,
                    )*
                };
                // Never unloaded, so the function pointers above stay valid for the life of the process.
                std::mem::forget(library);
                Ok(api)
            }
        }
    };
}

api! {
    client_api_version = b"mpv_client_api_version\0": unsafe extern "C" fn() -> std::ffi::c_ulong,
    create = b"mpv_create\0": unsafe extern "C" fn() -> Handle,
    initialize = b"mpv_initialize\0": unsafe extern "C" fn(Handle) -> c_int,
    set_option_string = b"mpv_set_option_string\0":
        unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    set_property_string = b"mpv_set_property_string\0":
        unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    command = b"mpv_command\0": unsafe extern "C" fn(Handle, *const *const c_char) -> c_int,
    observe_property = b"mpv_observe_property\0":
        unsafe extern "C" fn(Handle, u64, *const c_char, c_int) -> c_int,
    wait_event = b"mpv_wait_event\0": unsafe extern "C" fn(Handle, f64) -> *mut Event,
    wakeup = b"mpv_wakeup\0": unsafe extern "C" fn(Handle),
    terminate_destroy = b"mpv_terminate_destroy\0": unsafe extern "C" fn(Handle),
    error_string = b"mpv_error_string\0": unsafe extern "C" fn(c_int) -> *const c_char,
    #[cfg(target_os = "macos")]
    render_create = b"mpv_render_context_create\0":
        unsafe extern "C" fn(*mut *mut c_void, Handle, *mut c_void) -> c_int,
    #[cfg(target_os = "macos")]
    render_set_update_callback = b"mpv_render_context_set_update_callback\0":
        unsafe extern "C" fn(*mut c_void, unsafe extern "C" fn(*mut c_void), *mut c_void),
    #[cfg(target_os = "macos")]
    render_update = b"mpv_render_context_update\0": unsafe extern "C" fn(*mut c_void) -> u64,
    #[cfg(target_os = "macos")]
    render = b"mpv_render_context_render\0": unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    #[cfg(target_os = "macos")]
    render_report_swap = b"mpv_render_context_report_swap\0": unsafe extern "C" fn(*mut c_void),
    #[cfg(target_os = "macos")]
    render_free = b"mpv_render_context_free\0": unsafe extern "C" fn(*mut c_void),
}

impl Api {
    fn describe(&self, code: c_int) -> String {
        // SAFETY: mpv returns a static NUL-terminated string for every code, known or not.
        unsafe { CStr::from_ptr((self.error_string)(code)) }
            .to_string_lossy()
            .into_owned()
    }
}

/// The player handle and its functions. libmpv's client API is thread safe for every call made through this, and
/// `wait_event` is only called by the event thread.
#[derive(Clone)]
pub(crate) struct Core {
    pub(crate) api: Arc<Api>,
    pub(crate) handle: Handle,
}

// SAFETY: see the type's note; the handle is destroyed once, by the event thread, after every other user is gone.
unsafe impl Send for Core {}
// SAFETY: as above.
unsafe impl Sync for Core {}

fn c_string(text: &str) -> Result<CString, MpvError> {
    CString::new(text).map_err(|_| MpvError::Refused("text holds a NUL".into()))
}

/// The words of a command built by [`ipc`] or [`control_commands`], as libmpv takes them.
fn words(command: &Value) -> Result<Vec<String>, MpvError> {
    command
        .as_array()
        .ok_or_else(|| MpvError::Refused("not a command".into()))?
        .iter()
        .map(|word| match word {
            Value::String(text) => Ok(text.clone()),
            Value::Bool(on) => Ok(if *on { "yes" } else { "no" }.to_owned()),
            Value::Number(number) => Ok(number.to_string()),
            _ => Err(MpvError::Refused("not a command".into())),
        })
        .collect()
}

/// A property's string form, as the value the helper's JSON channel would have carried.
fn property_value(name: &str, text: &str) -> Value {
    match name {
        "pause" | "idle-active" | "eof-reached" | "paused-for-cache" => json!(text == "yes"),
        "time-pos" | "duration" | "volume" | "speed" | "sub-delay" => text
            .parse::<f64>()
            .map_or(Value::Null, |number| json!(number)),
        "track-list" | "chapter-list" | "mouse-pos" => {
            serde_json::from_str(text).unwrap_or(Value::Null)
        }
        _ => json!(text),
    }
}

impl Core {
    /// # Safety
    /// Call once, with every other user of the handle gone.
    unsafe fn destroy(&self) {
        // SAFETY: the caller's contract.
        unsafe { (self.api.terminate_destroy)(self.handle) };
    }

    fn option(&self, name: &str, value: &str) -> Result<(), MpvError> {
        let (name_c, value_c) = (c_string(name)?, c_string(value)?);
        // SAFETY: a live handle and two NUL-terminated strings that outlive the call.
        let code =
            unsafe { (self.api.set_option_string)(self.handle, name_c.as_ptr(), value_c.as_ptr()) };
        if code < 0 {
            return Err(MpvError::Launch(format!(
                "option {name}: {}",
                self.api.describe(code)
            )));
        }
        Ok(())
    }

    fn run(&self, command: &Value) -> Result<(), MpvError> {
        let words = words(command)?;
        let code = if let [verb, name, value] = words.as_slice() {
            if verb == "set_property" {
                let (name, value) = (c_string(name)?, c_string(value)?);
                // SAFETY: a live handle and two NUL-terminated strings that outlive the call.
                unsafe {
                    (self.api.set_property_string)(self.handle, name.as_ptr(), value.as_ptr())
                }
            } else {
                self.command(&words)?
            }
        } else {
            self.command(&words)?
        };
        if code < 0 {
            return Err(MpvError::Refused(self.api.describe(code)));
        }
        Ok(())
    }

    fn command(&self, words: &[String]) -> Result<c_int, MpvError> {
        let owned = words
            .iter()
            .map(|word| c_string(word))
            .collect::<Result<Vec<_>, _>>()?;
        let mut pointers: Vec<*const c_char> = owned.iter().map(|word| word.as_ptr()).collect();
        pointers.push(std::ptr::null());
        // SAFETY: a NULL-terminated array of NUL-terminated strings, all alive for the call.
        Ok(unsafe { (self.api.command)(self.handle, pointers.as_ptr()) })
    }
}

/// The library to load and where to draw.
#[derive(Debug, Clone)]
pub struct EmbeddedConfig {
    /// Absolute path to a verified libmpv.
    pub library: PathBuf,
    /// A handle from `crate::surface::create_child`. `None` plays sound only.
    pub view: Option<i64>,
}

/// A player inside this process. Dropping it stops playback and frees it.
pub struct EmbeddedMpv {
    core: Core,
    shared: Arc<Shared>,
    quit: Arc<AtomicBool>,
    /// Held while `quit` is set and the event thread woken, and taken by that thread before it frees the player.
    stopping: Arc<Mutex<()>>,
    alive: Arc<AtomicBool>,
    events: Option<thread::JoinHandle<()>>,
    /// Disconnects when the event thread ends.
    events_done: Mutex<std::sync::mpsc::Receiver<()>>,
    #[cfg(target_os = "macos")]
    render: Option<render::Renderer>,
}

impl EmbeddedMpv {
    /// Loads libmpv and starts a player. `on_state` is called from the event thread on changes it sees; `load`
    /// does not call it for its own.
    pub fn start(
        cfg: EmbeddedConfig,
        on_state: impl Fn(PlayerState) + Send + Sync + 'static,
    ) -> Result<Self, MpvError> {
        if !cfg.library.is_absolute() || !cfg.library.is_file() {
            return Err(MpvError::Launch(
                "libmpv is not an existing absolute path".into(),
            ));
        }
        let api = Arc::new(Api::open(&cfg.library)?);
        // SAFETY: takes no arguments.
        let version = unsafe { (api.client_api_version)() };
        if version >> 16 != API_MAJOR {
            return Err(MpvError::Launch(format!(
                "libmpv client API {}, not {API_MAJOR}",
                version >> 16
            )));
        }
        // SAFETY: takes no arguments; null means out of memory or a numeric locale other than "C".
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err(MpvError::Launch("libmpv gave no player".into()));
        }
        let core = Core { api, handle };
        // Until the event thread owns the handle, a failure has to free it here.
        let guard = DestroyOnDrop(Some(core.clone()));
        configure(&core, cfg.view)?;
        // SAFETY: a live handle, initialised once.
        let code = unsafe { (core.api.initialize)(core.handle) };
        if code < 0 {
            return Err(MpvError::Launch(core.api.describe(code)));
        }
        for (id, name) in ipc::OBSERVED {
            let name = c_string(name)?;
            // SAFETY: a live handle and a NUL-terminated name that outlives the call.
            let code = unsafe {
                (core.api.observe_property)(core.handle, *id, name.as_ptr(), FORMAT_STRING)
            };
            if code < 0 {
                return Err(MpvError::Launch(core.api.describe(code)));
            }
        }
        if cfg!(windows) && cfg.view.is_some() {
            for command in key_bindings(true) {
                core.run(&command)?;
            }
        }
        // The renderer has to exist before the first file opens, or mpv turns video off.
        #[cfg(target_os = "macos")]
        let render = cfg
            .view
            .map(|view| render::Renderer::start(core.clone(), view as isize))
            .transpose()?;

        let shared = Arc::new(Shared {
            reducer: Mutex::new(Reducer::default()),
            on_state: Arc::new(on_state),
        });
        let quit = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(AtomicBool::new(true));
        let (thread_core, thread_shared) = (core.clone(), shared.clone());
        let thread_core_end = core.clone();
        let (thread_quit, thread_alive) = (quit.clone(), alive.clone());
        let stopping = Arc::new(Mutex::new(()));
        let thread_stopping = stopping.clone();
        let (done_tx, events_done) = std::sync::mpsc::channel::<()>();
        let events = thread::Builder::new()
            .name("rightkit-mpv-events".into())
            .spawn(move || {
                // Dropped when the thread ends, which disconnects `events_done`.
                let _done = done_tx;
                event_loop(thread_core, &thread_shared, &thread_quit, &thread_alive);
                drop(lock(&thread_stopping));
                // SAFETY: `quit` is only set by `Drop`, after the renderer is gone and with `stopping` held until
                // its last use of the handle; nothing uses the handle after this.
                unsafe { thread_core_end.destroy() };
            })
            .map_err(|e| MpvError::Launch(e.to_string()))?;
        guard.release();
        Ok(Self {
            core,
            shared,
            quit,
            stopping,
            alive,
            events: Some(events),
            events_done: Mutex::new(events_done),
            #[cfg(target_os = "macos")]
            render,
        })
    }

    /// Starts a new session with `source`, optionally at `start_at` seconds.
    pub fn load(&self, source: &Source, start_at: Option<f64>) -> Result<(), MpvError> {
        let commands = load_commands(source, start_at)?;
        if !self.is_alive() {
            return Err(MpvError::NotRunning);
        }
        lock(&self.shared.reducer).begin();
        let sent = commands.iter().try_for_each(|c| self.core.run(c));
        if sent.is_err() {
            lock(&self.shared.reducer).fail("load_failed");
        }
        sent
    }

    pub fn control(&self, c: Control) -> Result<(), MpvError> {
        let commands = control_commands(c)?;
        if !self.is_alive() {
            return Err(MpvError::NotRunning);
        }
        commands.iter().try_for_each(|cmd| self.core.run(cmd))
    }

    /// The latest folded state.
    pub fn state(&self) -> PlayerState {
        lock(&self.shared.reducer).state.clone()
    }

    /// False once mpv has shut itself down.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Stops playback and frees the player.
    pub fn stop(self) {
        drop(self);
    }
}

impl Drop for EmbeddedMpv {
    fn drop(&mut self) {
        // The renderer goes first: libmpv requires it to be freed before the player.
        #[cfg(target_os = "macos")]
        drop(self.render.take());
        {
            let _held = lock(&self.stopping);
            self.quit.store(true, Ordering::SeqCst);
            // SAFETY: the event thread cannot free the player while `stopping` is held.
            unsafe { (self.core.api.wakeup)(self.core.handle) };
        }
        let Some(events) = self.events.take() else {
            return;
        };
        // Dropped from inside `on_state`, the event thread cannot wait for itself; and a host that drops while
        // holding a lock `on_state` wants must not hang. Either way the thread frees the player when it returns.
        if events.thread().id() == thread::current().id() {
            return;
        }
        let ended = matches!(
            lock(&self.events_done).recv_timeout(Duration::from_secs(2)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
        if ended && events.join().is_err() {
            eprintln!("rightkit-mpv: the event thread panicked");
        }
    }
}

struct DestroyOnDrop(Option<Core>);

impl DestroyOnDrop {
    fn release(mut self) {
        self.0 = None;
    }
}

impl Drop for DestroyOnDrop {
    fn drop(&mut self) {
        if let Some(core) = self.0.take() {
            // SAFETY: the handle was never given to an event thread, and every other user is already dropped.
            unsafe { core.destroy() };
        }
    }
}

fn configure(core: &Core, view: Option<i64>) -> Result<(), MpvError> {
    let whitelist = format!("protocol_whitelist={PROTOCOL_WHITELIST}");
    // These keep code, config and other protocols out; a libmpv that refuses one is not used.
    for (name, value) in [
        ("config", "no"),
        ("load-scripts", "no"),
        ("load-unsafe-playlists", "no"),
        ("demuxer-lavf-o", whitelist.as_str()),
        ("terminal", "no"),
        ("idle", "yes"),
        ("keep-open", "yes"),
        ("hwdec", "auto-safe"),
        ("input-default-bindings", "no"),
        ("save-position-on-quit", "no"),
        ("resume-playback", "no"),
    ] {
        core.option(name, value)?;
    }
    match view {
        None => core.option("vo", "null")?,
        Some(_) if cfg!(target_os = "macos") => core.option("vo", "libmpv")?,
        Some(wid) => {
            core.option("wid", &wid.to_string())?;
            core.option("vo", "gpu-next")?;
            core.option("force-window", "immediate")?;
        }
    }
    // Options of parts a build may leave out. Without the part there is nothing to switch off.
    for name in ["ytdl", "osc", "input-media-keys"] {
        match core.option(name, "no") {
            Ok(()) => {}
            Err(MpvError::Launch(_)) => {}
            Err(other) => return Err(other),
        }
    }
    Ok(())
}

fn event_loop(core: Core, shared: &Shared, quit: &AtomicBool, alive: &AtomicBool) {
    let mut last_publish = Instant::now() - TICK;
    while !quit.load(Ordering::SeqCst) {
        // SAFETY: a live handle, and this is the only thread that waits on it. The event and everything it points
        // to stay valid until the next call, and `message` copies what it keeps.
        let message = unsafe { message(&*(core.api.wait_event)(core.handle, 0.25)) };
        let Some(msg) = message else {
            continue;
        };
        if msg == Incoming::Shutdown {
            alive.store(false, Ordering::SeqCst);
        }
        // A panic in the host's `on_state` must not leave a player that nothing can stop.
        let handled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            shared.handle(&msg, &mut last_publish)
        }));
        if handled.is_err() {
            eprintln!("rightkit-mpv: on_state panicked");
        }
    }
    alive.store(false, Ordering::SeqCst);
}

/// # Safety
/// `event` must be what `mpv_wait_event` just returned.
unsafe fn message(event: &Event) -> Option<Incoming> {
    let text = |pointer: *const c_char| {
        // SAFETY: the caller's event holds NUL-terminated strings wherever a `char *` is documented.
        (!pointer.is_null()).then(|| {
            unsafe { CStr::from_ptr(pointer) }
                .to_string_lossy()
                .into_owned()
        })
    };
    match event.id {
        EVENT_SHUTDOWN => Some(Incoming::Shutdown),
        EVENT_START_FILE => Some(Incoming::StartFile),
        EVENT_FILE_LOADED => Some(Incoming::FileLoaded),
        EVENT_END_FILE => {
            // SAFETY: an end-file event's data is `mpv_event_end_file`.
            let end = unsafe { event.data.cast::<EventEndFile>().as_ref() }?;
            Some(Incoming::EndFile {
                reason: end_reason(end.reason).to_owned(),
                error: None,
            })
        }
        EVENT_PROPERTY_CHANGE => {
            // SAFETY: a property event's data is `mpv_event_property`.
            let property = unsafe { event.data.cast::<EventProperty>().as_ref() }?;
            let name = text(property.name)?;
            let data = if property.format == FORMAT_STRING && !property.data.is_null() {
                // SAFETY: with the string format, `data` points to a `char *`.
                text(unsafe { *property.data.cast::<*const c_char>() })
                    .map_or(Value::Null, |value| property_value(&name, &value))
            } else {
                Value::Null
            };
            Some(Incoming::Property { name, data })
        }
        EVENT_CLIENT_MESSAGE => {
            // SAFETY: a client message's data is `mpv_event_client_message` with `count` strings.
            let sent = unsafe { event.data.cast::<EventClientMessage>().as_ref() }?;
            let args: Vec<Value> = (0..usize::try_from(sent.count).ok()?)
                // SAFETY: `i` is below the count mpv gave.
                .filter_map(|i| text(unsafe { *sent.args.add(i) }))
                .map(Value::String)
                .collect();
            ipc::parse(&json!({ "event": "client-message", "args": args }))
        }
        _ => None,
    }
}

/// `mpv_end_file_reason`, in the words the JSON channel uses.
fn end_reason(reason: c_int) -> &'static str {
    match reason {
        0 => "eof",
        2 => "stop",
        3 => "quit",
        4 => "error",
        5 => "redirect",
        _ => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_become_words() {
        let seek = control_commands(Control::SeekRelative(-10.0)).expect("a finite seek");
        assert_eq!(seek.len(), 1);
        assert_eq!(
            words(&seek[0]).expect("words"),
            ["seek", "-10.0", "relative"]
        );
        let pause = ipc::set_property("pause", json!(true));
        assert_eq!(
            words(&pause).expect("words"),
            ["set_property", "pause", "yes"]
        );
        assert!(words(&json!({ "not": "a command" })).is_err());
    }

    #[test]
    fn property_strings_read_like_the_json_channel() {
        assert_eq!(property_value("pause", "yes"), json!(true));
        assert_eq!(property_value("time-pos", "12.500000"), json!(12.5));
        assert_eq!(property_value("duration", "unknown"), Value::Null);
        assert_eq!(
            property_value("track-list", r#"[{"id":1,"type":"audio"}]"#),
            json!([{ "id": 1, "type": "audio" }])
        );
        // A title that looks like a number stays a title.
        assert_eq!(property_value("media-title", "1917"), json!("1917"));
    }
}
