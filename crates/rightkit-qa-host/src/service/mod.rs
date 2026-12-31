#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod file_drop;
mod handler;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod input;
#[cfg(all(target_os = "macos", feature = "live-window-test"))]
#[path = "../../tests/live_window/hook.rs"]
pub mod live;
#[cfg(target_os = "macos")]
mod mac_chord;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod native;
#[cfg(windows)]
mod native_input;
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "native_input_other.rs"]
mod native_input;
#[cfg(any(windows, target_os = "macos"))]
mod native_window;
#[cfg(target_os = "linux")]
#[path = "native_window_other.rs"]
mod native_window;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod orders;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod owner;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod page;
#[cfg(windows)]
mod panel_input;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod position;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod probe;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod session;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod token;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod viewport;

#[cfg(any(windows, target_os = "macos"))]
use native_window::Finder;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use native_window::NativeTarget;
use rightkit_daemon::PeerPolicy;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use tauri::plugin::TauriPlugin;
use tauri::{AppHandle, Runtime};

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
const MUTE_JS: &str = include_str!("../mute_media.js");

type CommandFn<R> = Box<dyn Fn(&AppHandle<R>, Value) -> Result<Value, CommandError> + Send + Sync>;

#[derive(Clone, Debug)]
pub struct CommandError {
    pub code: &'static str,
    pub message: String,
}

#[derive(Clone, Copy, Debug)]
pub struct OwnerSession {
    pub hidden: bool,
    pub mute: bool,
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub use session::{admit_dev_entry, isolated_engine, session_suite};

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub fn owner_session() -> Option<OwnerSession> {
    session::current()
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn owner_session() -> Option<OwnerSession> {
    None
}

pub(crate) struct SignedApp {
    pub app: &'static str,
    pub commands: &'static [&'static str],
    pub signer: PeerPolicy,
}

pub struct Control<R: Runtime> {
    app: &'static str,
    commands: HashMap<&'static str, CommandFn<R>>,
    signed_apps: Vec<SignedApp>,
    storage_keys: &'static [&'static str],
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    natives: Vec<NativeTarget>,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    dev_read: Option<owner::DevRead>,
}

pub fn builder<R: Runtime>(app: &'static str) -> Control<R> {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    session::open(app);
    Control {
        app,
        commands: HashMap::new(),
        signed_apps: Vec::new(),
        storage_keys: &[],
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        natives: Vec::new(),
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        dev_read: None,
    }
}

impl<R: Runtime> Control<R> {
    /// Register one observation for an admitted dev entry only. The callback must
    /// validate target identity and must not change state or log reply data.
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub fn dev_read(mut self, name: &'static str, read: fn(&Value) -> Option<Value>) -> Self {
        self.dev_read = Some(owner::DevRead { name, read });
        self
    }

    pub fn product_command<F>(mut self, name: &'static str, f: F) -> Self
    where
        F: Fn(&AppHandle<R>, Value) -> Result<Value, CommandError> + Send + Sync + 'static,
    {
        self.commands.insert(name, Box::new(f));
        self
    }

    /// Register product commands whose one handler takes text arguments: `null` arrives as
    /// empty, a string as itself, anything else as its JSON. A failure answers `command_failed`
    /// with `code: message`.
    pub fn text_commands<F>(mut self, names: &[&'static str], handler: F) -> Self
    where
        F: Fn(&str, &str) -> Result<Value, rightkit_daemon::ServiceError> + Send + Sync + 'static,
    {
        let handler = std::sync::Arc::new(handler);
        for &name in names {
            let handler = handler.clone();
            self = self.product_command(name, move |_app, args| {
                let args = match args {
                    Value::Null => String::new(),
                    Value::String(text) => text,
                    other => other.to_string(),
                };
                handler(name, &args).map_err(|error| CommandError {
                    code: "command_failed",
                    message: format!("{}: {}", error.code, error.message),
                })
            });
        }
        self
    }

    /// The page `localStorage` keys the owner door's `storage` order may read. Name only keys
    /// whose values are not secret (a settings flag, never a token): the order refuses every
    /// other key, and an app that names none answers every `storage` order with `not_allowed`.
    pub fn readable_storage_keys(mut self, keys: &'static [&'static str]) -> Self {
        self.storage_keys = keys;
        self
    }

    pub fn allow_signed_app(
        mut self,
        app: &'static str,
        commands: &'static [&'static str],
        signer: PeerPolicy,
    ) -> Self {
        self.signed_apps.push(SignedApp {
            app,
            commands,
            signer,
        });
        self
    }

    #[cfg(windows)]
    pub fn native_window(mut self, label: &'static str, find: fn() -> Option<isize>) -> Self {
        self.natives.push(NativeTarget {
            label,
            find: Finder::Own(find),
        });
        self
    }

    /// Windows only. Registers a panel this process paints itself, such as a dictation pill, that
    /// its test build never shows and that answers posted pointer messages (`offscreen-qa` in
    /// `rightkit-overlay-win`). It is `native_window`, and in a hidden owner session
    /// `native_input` also takes `move`, `click` and `leave` for it, with
    /// `target: {across, down}`: parts of its width and height, from 0 to 1.
    #[cfg(windows)]
    pub fn native_panel(mut self, label: &'static str, find: fn() -> Option<isize>) -> Self {
        self.natives.push(NativeTarget {
            label,
            find: Finder::Panel(find),
        });
        self
    }
    #[cfg(not(windows))]
    pub fn native_panel(self, _label: &'static str, _find: fn() -> Option<isize>) -> Self {
        self
    }
    #[cfg(not(windows))]
    pub fn native_window(self, _label: &'static str, _find: fn() -> Option<isize>) -> Self {
        self
    }

    /// Registers a window of another process of the same app. On macOS it is read-only: the
    /// owner door's `ax` and `screenshot` read it and `native_input` is refused. `find` must
    /// return a positive process id and a positive `CGWindowID`, taken from an application
    /// that has already validated the process as its own signed target; the service proves
    /// that this process owns that window and that the application is unchanged, before and
    /// after every read, but it cannot tell whether the target is the right one.
    #[cfg(any(windows, target_os = "macos"))]
    pub fn native_window_in(
        mut self,
        label: &'static str,
        find: fn() -> Option<(u32, isize)>,
    ) -> Self {
        self.natives.push(NativeTarget {
            label,
            find: Finder::Other(find),
        });
        self
    }

    /// Windows only. Registers a never-shown, offscreen window of another process of the same
    /// signed app, such as a layered notch panel that `PrintWindow` cannot capture. In a normal
    /// session it is `native_window_in`: `ax`, `screenshot` and `native_input` work as they do
    /// there. In an authenticated hidden owner session `ax` is read through UI Automation as
    /// usual, `screenshot` asks `read_png(pid, hwnd)` for a PNG of the window instead of
    /// capturing it, and `native_input` is refused. Nothing falls back to `PrintWindow` or any
    /// other screen capture when the reader answers nothing.
    ///
    /// `find` is the same as for `native_window_in`: a positive process id and a positive window
    /// handle, taken from an application that has already validated the process as its own
    /// signed target. For a hidden read the service proves, before and after it, that the
    /// process is live with an executable name, path and start time, that it owns that live,
    /// non-visible window, and that `find` names exactly the same process id and handle again,
    /// so an ambiguous or swapped window or a reused process id returns an error and no
    /// evidence. Before it calls `read_png` it reads the window's UI Automation tree and refuses
    /// a truncated one, or one with a secure or editable node. An image that is not a whole PNG
    /// of at most 8 MiB, and a reader that panics, are refused.
    ///
    /// The app is trusted for the image: its view must show only non-sensitive, read-only
    /// controls, and `read_png` must read that one window. The service does not mask or redact
    /// it.
    #[cfg(windows)]
    pub fn native_window_in_with_hidden_png(
        mut self,
        label: &'static str,
        find: fn() -> Option<(u32, isize)>,
        read_png: fn(u32, isize) -> Option<Vec<u8>>,
    ) -> Self {
        self.natives.push(NativeTarget {
            label,
            find: Finder::HiddenPng(native_window::HiddenPng { find, read_png }),
        });
        self
    }

    /// macOS only. Registers the window of a child process of the same signed app that renders
    /// a hidden, offscreen, read-only panel of its own, for authenticated owner QA. The owner
    /// door's `ax` and `screenshot` ask the child's own code for the evidence instead of
    /// reading the desktop, so the host needs no Accessibility or Screen Recording grant for
    /// it, and nothing falls back to those grants when a reader answers nothing.
    ///
    /// `find` is the same as for `native_window_in`: a positive process id and a positive
    /// `CGWindowID`. `read_ax(pid, window)` returns the root of the live native node tree of
    /// the child's own AppKit view in the `ax` node schema; `read_png(pid, window)` returns a
    /// PNG of that same view. Both get the pinned process id and window id.
    ///
    /// The service calls a reader only in a hidden owner session, only for an authenticated
    /// owner `ax` or `screenshot` request, and only after proving that the finder's process
    /// is a bundled application that owns exactly that window. It asks `find` again after the
    /// read and proves the same process, window, bundle identity, start time and path, so a
    /// swapped window or a reused process id returns an error and no evidence. A tree with a
    /// secure or editable node, an unknown field, or more than 6000 nodes, 40 levels or 4 MiB
    /// of text, and an image that is not a whole PNG of at most 8 MiB, are refused. Whether
    /// the window is visible and where it is come from the window list, not from the child.
    ///
    /// The child is trusted for what it returns: its view must show only non-sensitive,
    /// read-only controls, with no editable or secure field and no data of the user, and the
    /// two readers must read that one view. The service cannot check that, and it does not
    /// mask or redact the child's evidence. `native_input` is refused, as for every macOS
    /// native window.
    #[cfg(target_os = "macos")]
    pub fn native_child_window(
        mut self,
        label: &'static str,
        find: fn() -> Option<(u32, isize)>,
        read_ax: fn(u32, u32) -> Option<Value>,
        read_png: fn(u32, u32) -> Option<Vec<u8>>,
    ) -> Self {
        self.natives.push(NativeTarget {
            label,
            find: Finder::Child(native_window::ChildReaders {
                find,
                read_ax,
                read_png,
            }),
        });
        self
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    pub fn native_window_in(
        self,
        _label: &'static str,
        _find: fn() -> Option<(u32, isize)>,
    ) -> Self {
        self
    }

    /// Attach the service to `builder` only in an owner session: a normal start carries no
    /// control plugin.
    pub fn attach_in_owner_session(self, builder: tauri::Builder<R>) -> tauri::Builder<R> {
        if owner_session().is_some() {
            self.attach(builder)
        } else {
            builder
        }
    }

    /// Attach the service to `builder`, for an entry that runs only as an admitted session. A hidden
    /// session never takes the front: macOS puts an app in front as it starts, hidden window or not.
    pub fn attach(self, builder: tauri::Builder<R>) -> tauri::Builder<R> {
        #[cfg(target_os = "macos")]
        let builder = if owner_session().is_some_and(|session| session.hidden) {
            native::mute_tooltips();
            builder.activate_ignoring_other_apps(false)
        } else {
            builder
        };
        builder.plugin(self.service())
    }

    #[deprecated(
        since = "0.4.2",
        note = "a plugin alone lets a hidden session take the front of a Mac: use attach or attach_in_owner_session"
    )]
    pub fn build(self) -> TauriPlugin<R> {
        self.service()
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    fn service(self) -> TauriPlugin<R> {
        let Control {
            app,
            commands,
            signed_apps,
            storage_keys,
            natives,
            dev_read,
        } = self;
        let owner = session::open(app);
        let commands = Arc::new(commands);
        let signed_apps = Arc::new(signed_apps);
        let natives = Arc::new(natives);
        let placement = Arc::new(viewport::PlacementGate::default());
        let mut plugin = tauri::plugin::Builder::<R>::new("rightkit-control");
        if owner.is_some_and(|opened| opened.session.mute) {
            plugin = plugin.js_init_script(MUTE_JS.to_string());
        }
        plugin
            .setup(move |handle, _| {
                handler::start(
                    handle,
                    app,
                    owner,
                    commands,
                    signed_apps,
                    owner::OwnerParts {
                        dev_read,
                        natives,
                        placement,
                        storage_keys,
                    },
                )
            })
            .build()
    }

    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    fn service(self) -> TauriPlugin<R> {
        let Control {
            app,
            commands,
            signed_apps,
            storage_keys: _,
        } = self;
        let commands = Arc::new(commands);
        let signed_apps = Arc::new(signed_apps);
        tauri::plugin::Builder::<R>::new("rightkit-control")
            .setup(move |handle, _| handler::start(handle, app, commands, signed_apps))
            .build()
    }
}
