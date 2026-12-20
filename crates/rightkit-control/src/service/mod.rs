mod handler;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod input;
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
    }
}

impl<R: Runtime> Control<R> {
    pub fn product_command<F>(mut self, name: &'static str, f: F) -> Self
    where
        F: Fn(&AppHandle<R>, Value) -> Result<Value, CommandError> + Send + Sync + 'static,
    {
        self.commands.insert(name, Box::new(f));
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

    #[cfg(not(any(windows, target_os = "macos")))]
    pub fn native_window_in(
        self,
        _label: &'static str,
        _find: fn() -> Option<(u32, isize)>,
    ) -> Self {
        self
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub fn build(self) -> TauriPlugin<R> {
        let Control {
            app,
            commands,
            signed_apps,
            storage_keys,
            natives,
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
                        natives,
                        placement,
                        storage_keys,
                    },
                )
            })
            .build()
    }

    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    pub fn build(self) -> TauriPlugin<R> {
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
