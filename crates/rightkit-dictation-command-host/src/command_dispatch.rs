// Typed standalone-command dispatcher — module hub.
//
// Was 4 flat sections pulled in by the include macro (~49KB, zero tests); now real modules with
// the exact same public surface (`command_dispatch::dispatch`,
// `command_dispatch::dispatch_with_last_text`, `DispatchError`,
// `DispatchOutcome`, `DispatchResult`) plus unit tests on the pure logic.
mod entry;
mod keys;
mod mouse;
mod power;
#[cfg(any(target_os = "windows", target_os = "macos"))]
mod screenshot;
mod transforms;

pub use entry::{
    dispatch, dispatch_with_last_text, DispatchError, DispatchOutcome, DispatchResult,
};
pub use transforms::transform_last_paste;

use std::path::{Path, PathBuf};

use rightkit_voice_commands::command::CommandAction;
use rightkit_voice_commands::compound::{
    CompoundHost, Resolution, TargetRef, TargetResolver, VerifiedTarget,
};
use rightkit_voice_commands::destinations::{Destination, DestinationHost, DestinationRegistry};

const REGISTRY_FILE: &str = "destinations.json";

/// What a chained command needs from the app that owns the screen: it finds, reads back and selects
/// ordinal targets, and asks where an unknown name leads.
pub trait ChainUi: Send {
    fn resolve(&mut self, target: &TargetRef) -> Resolution;
    fn read_back(&mut self, target: &VerifiedTarget);
    fn select(&mut self, target: &VerifiedTarget) -> Result<(), String>;
    /// Ask where `name` leads; `None` stops the chain.
    fn ask(&mut self, name: &str) -> Option<Destination>;
}

/// Runs the steps of a chained command through the typed dispatcher and the OS launchers. No step is
/// a shell string.
pub struct DispatchChainHost<'a> {
    ui: &'a mut dyn ChainUi,
    last_text: Option<&'a str>,
}

impl<'a> DispatchChainHost<'a> {
    pub fn new(ui: &'a mut dyn ChainUi, last_text: Option<&'a str>) -> Self {
        Self { ui, last_text }
    }

    fn app_name(&self, app: &Destination) -> Result<String, String> {
        match app {
            Destination::App(name) => {
                crate::app_launch::resolve(name).ok_or_else(|| format!("no app named {name}"))
            }
            _ => Err("that destination is not an app".to_string()),
        }
    }
}

impl TargetResolver for DispatchChainHost<'_> {
    fn resolve(&mut self, target: &TargetRef) -> Resolution {
        self.ui.resolve(target)
    }
}

impl CompoundHost for DispatchChainHost<'_> {
    fn run(&mut self, action: &CommandAction) -> Result<(), String> {
        dispatch_with_last_text(action, self.last_text)
            .map(|_| ())
            .map_err(|error| error.message)
    }

    fn launch(&mut self, query: &str) -> Result<(), String> {
        let name =
            crate::app_launch::resolve(query).ok_or_else(|| format!("no app named {query}"))?;
        self.run(&CommandAction::LaunchApp { name })
    }

    fn read_back(&mut self, target: &VerifiedTarget) {
        self.ui.read_back(target);
    }

    fn select(&mut self, target: &VerifiedTarget) -> Result<(), String> {
        self.ui.select(target)
    }
}

fn open_path(path: &str) -> Result<(), String> {
    let path = Path::new(path);
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let scope = rightkit_child_process::reveal::PathScope::new([parent])
        .map_err(|error| error.to_string())?;
    let opened = if path.is_dir() {
        rightkit_child_process::reveal::open_folder(path, &scope)
    } else {
        rightkit_child_process::reveal::open(path, &scope)
    };
    opened.map_err(|error| error.to_string())
}

#[cfg(target_os = "macos")]
fn open_target_in_app(app: &str, target: &str) -> Result<(), String> {
    let mut command = rightkit_child_process::OwnedCommand::new("/usr/bin/open");
    command
        .command_mut()
        .arg("-a")
        .arg(app)
        .arg(target)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command
        .spawn_uncontained_detached()
        .map(|_| ())
        .map_err(|error| format!("open -a {app:?}: {error}"))
}

#[cfg(not(target_os = "macos"))]
fn open_target_in_app(app: &str, _target: &str) -> Result<(), String> {
    Err(format!(
        "opening something in {app} is not available on this computer"
    ))
}

impl DestinationHost for DispatchChainHost<'_> {
    fn open(&mut self, destination: &Destination) -> Result<(), String> {
        match destination {
            Destination::Url(url) => {
                rightkit_child_process::open_url(url).map_err(|error| error.to_string())
            }
            Destination::App(name) => self.launch(name),
            Destination::Path(path) => open_path(path),
        }
    }

    fn open_in(&mut self, destination: &Destination, app: &Destination) -> Result<(), String> {
        let app = self.app_name(app)?;
        match destination {
            Destination::Url(target) | Destination::Path(target) => {
                open_target_in_app(&app, target)
            }
            Destination::App(_) => Err("an app cannot be opened inside another app".to_string()),
        }
    }

    fn play(&mut self, destination: &Destination) -> Result<(), String> {
        self.open(destination)
    }

    fn ask(&mut self, name: &str) -> Option<Destination> {
        self.ui.ask(name)
    }
}

fn registry_path() -> PathBuf {
    crate::settings::app_data_root().join(REGISTRY_FILE)
}

/// The saved destinations, or an empty registry when none were saved or the file cannot be read.
pub fn load_registry() -> DestinationRegistry {
    std::fs::read(registry_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Save the destinations: written beside the file, then renamed over it, so a crash never leaves half a
/// file.
pub fn save_registry(registry: &DestinationRegistry) -> std::io::Result<()> {
    let path = registry_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(registry).map_err(std::io::Error::other)?;
    std::fs::write(&temp, bytes)?;
    std::fs::rename(&temp, &path)
}
