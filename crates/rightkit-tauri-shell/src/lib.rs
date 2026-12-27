//! rightkit-tauri-shell: the shared Tauri shell for desktop apps.
//!
//! What every desktop app needs around its own UI: a hardened webview, window state, a native
//! menu, a tray, single instance, deep links, autostart, a rich clipboard, a hang watchdog and
//! the window-to-engine seam. Layout is NOT part of the shell (the sidebar/titlebar layout lives
//! in `@rightkit/react-shell`, optional and replaceable); this crate is the behaviour underneath.
//!
//! ```text
//! tauri::Builder::default()
//!     .plugin(rightkit_tauri_shell::Shell::builder("myapp").app_name("MyApp").tray(spec).build().plugin())
//!     .invoke_handler(rightkit_tauri_shell::handler![my_app_command])
//!     .run(tauri::generate_context!())
//! ```
//!
//! See `API.md` for per-app migration.

#[cfg(feature = "app-lock")]
pub mod app_lock;
pub mod associations;
// Runtime-neutral capabilities split out of this crate (#956), re-exported at their old paths.
pub use rightkit_autostart::{autostart, login_item};
pub use rightkit_deep_link::deep_link;
pub use rightkit_instance::{instance, single_instance};
pub use rightkit_presence::presence;
/// Cross-process wake-up signals (Darwin notifications, Windows named events) for a native companion
/// (#867): `post`, `Watcher`, `Lease`, `LeaseMonitor`.
pub use rightkit_signal as signal;
#[cfg(feature = "agent-room")]
pub mod agent_room;
pub mod b64;
#[cfg(feature = "background-update")]
pub mod background_update;
#[cfg(feature = "background-update")]
pub mod background_update_session;
pub mod blocking_task;
pub mod boot;
pub mod broker;
#[cfg(feature = "engine")]
pub mod bundled_program;
pub mod caller_gate;
pub mod carry_on;
#[cfg(feature = "cli-accounts")]
pub mod cli_accounts;
pub mod clipboard;
pub mod close_policy;
pub mod command_policy;
pub mod commands;
#[cfg(feature = "companion")]
pub mod companion_tie;
pub mod consent;
#[cfg(feature = "viewer")]
pub mod content_webview;
#[cfg(feature = "crash")]
pub mod crash_commands;
#[cfg(feature = "crash")]
pub mod crash_hang;
#[cfg(feature = "daemon-host")]
pub mod daemon_env;
#[cfg(feature = "daemon-host")]
pub mod daemon_host;
#[cfg(all(feature = "license", feature = "daemon-host"))]
pub mod daemon_license;
pub mod daemon_rpc;
#[cfg(feature = "daemon-stream")]
pub mod daemon_stream;
#[cfg(all(feature = "companion", target_os = "macos"))]
pub mod darwin_notices;
pub mod devtools;
#[cfg(feature = "dictation")]
pub mod dictation_commands;
#[cfg(feature = "engine")]
pub mod engine;
#[cfg(feature = "logs")]
pub mod engine_log;
pub mod entitlement_backend;
mod entropy;
pub mod error;
pub mod external_link;
#[cfg(feature = "resident-attach")]
pub mod first_run;
pub mod frameless;
pub mod harden;
#[cfg(feature = "host-services")]
pub mod host;
#[cfg(all(feature = "companion", any(windows, target_os = "macos")))]
pub mod hub_notices;
pub mod hub_window;
pub mod idle;
#[cfg(feature = "image-pixels")]
pub mod image_pixels;
pub mod install_location;
pub mod instance_claim;
pub mod key_slot;
pub mod launch_handoff;
pub mod launch_origin;
pub mod lifecycle;
#[cfg(feature = "companion")]
pub mod liveness;
#[cfg(feature = "logs")]
pub mod logs_commands;
#[cfg(target_os = "macos")]
pub mod macos_dock;
#[cfg(target_os = "macos")]
mod macos_dock_onboarding;
pub mod macos_settings;
pub mod main_reveal;
pub mod menu;
#[cfg(all(feature = "menubar-helper", target_os = "macos"))]
pub mod menubar_helper;
pub mod mini_window;
pub mod modules;
pub mod nav;
pub mod notify;
#[cfg(feature = "resident-attach")]
pub mod open_main;
pub mod open_paths;
pub mod open_url;
pub mod opener;
pub mod os_settings;
#[cfg(feature = "overlay")]
pub mod overlay_host;
#[cfg(feature = "companion")]
pub mod owned_view;
pub mod patch_keys;
#[cfg(feature = "pdf-host")]
pub mod pdf_host;
pub mod pending_route;
#[cfg(all(windows, feature = "dialog"))]
mod pick_shortcut;
pub mod platform_init;
#[cfg(feature = "viewer")]
pub mod preview;
#[cfg(feature = "viewer")]
pub mod print;
#[cfg(feature = "quick-fill")]
pub mod quick_fill;
pub mod quit;
pub mod recovery;
pub mod relaunch;
#[cfg(feature = "resident-attach")]
pub mod resident_attach;
pub mod run_support;
pub mod save_pdf;
pub mod script_actions;
pub mod self_test;
pub mod session_launch;
pub mod shortcut_routing;
pub mod single_instance_host;
#[cfg(feature = "viewer")]
pub mod site;
#[cfg(feature = "start-refusal")]
pub mod start_refusal;
pub mod startup;
pub mod startup_cache;
pub mod startup_error;
pub mod startup_extension;
pub mod startup_log;
pub mod startup_park;
pub mod startup_steps;
#[cfg(feature = "viewer")]
pub mod stream;
pub mod surface;
pub mod tray;
pub mod tray_state;
#[cfg(feature = "update")]
pub mod update;
pub mod url_queue;
pub mod wallpaper;
pub mod watchdog;
pub mod watchdog_log;
pub mod webview2_env;
pub mod webview2_menu;
pub mod window_motion;
pub mod window_state;
#[cfg(feature = "workspace-tools")]
pub mod workspace_tools;
/// The `windows` / `webview2-com` generation selected by `wv2-0_39`.
#[cfg(windows)]
pub(crate) mod winapi {
    #[cfg(not(feature = "wv2-0_39"))]
    compile_error!("rightkit-tauri-shell on Windows needs `wv2-0_39` (Tauri 2.12, in default features); with default-features = false add it, e.g. features = [\"wv2-0_39\"]");
    pub use ::{webview2_com_039 as webview2_com, windows_062 as windows};
}
mod permissions;
mod shell_window;
pub mod windows;
#[cfg(all(feature = "companion", windows))]
pub mod windows_notices;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use tauri::menu::{CheckMenuItem, MenuItem};
use tauri::plugin::{Builder as PluginBuilder, TauriPlugin};
use tauri::{AppHandle, Manager, Wry};

pub use associations::{AssociationGroup, AssociationSpec};
pub use autostart::{AutostartMigration, AutostartOptions, LegacyAutostartNames, MacosBackend};
pub use broker::PathBroker;
pub use clipboard::{ClipboardItem, ClipboardOptions, ClipboardPolicy, ImagePreference};
#[cfg(feature = "viewer")]
pub use content_webview::{ContentProfile, ContentWebviewSpec};
pub use devtools::{ContentWebview, DevToolsError, DevToolsGate, DevToolsPolicy, WebviewDecision};
pub use error::ShellError;
pub use harden::{disable_browser_accelerators, Hardening, HardeningScript};
pub use idle::{
    IdleErrorCallback, IdleFailure, IdlePhase, IdleTransition, IdleTransitionCallback,
    IdleTransitionKind, IdleTrigger,
};
pub use login_item::LoginItemStatus;
pub use menu::{
    BuiltinItem, BuiltinMenu, MenuEntry, MenuGroup, MenuItemState, MenuOverride, MenuPlacement,
    MenuPlatform, MenuSlot, MenuSpec, OverrideRole,
};
pub use modules::{Module, ModuleSet, ShellPlugin, ShellPluginBuilder};
pub use nav::{NavDecision, NavPolicy};
pub use open_paths::EVENT_OPEN_PATHS;
pub use opener::{ExternalOpener, ExternalRefusal, PolicyOpener, SystemOpener};
pub use os_settings::SettingsPane;
pub use presence::{AutoPrefs, PresenceState};
#[cfg(feature = "viewer")]
pub use preview::{PreviewLimits, PreviewStore};
pub use recovery::{MigrationOutcome, RecoverySpec};
pub use single_instance::{
    ClaimFailure, ClaimOptions, ClaimOutcome, InstanceMessage, LegacySingleInstanceNames,
    SingleInstance, SingleInstanceGuard,
};
#[cfg(feature = "viewer")]
pub use site::SitePolicy;
#[cfg(feature = "viewer")]
pub use stream::{StreamEvent, StreamEventKind, StreamObserver, StreamPolicy};
pub use surface::{
    SurfaceActivation, SurfaceClose, SurfacePlacement, SurfaceRegistry, SurfaceReport, SurfaceSpec,
};
pub use tray::{LeftClick, TraySpec};
pub use watchdog::{
    CaptureConfig, CaptureOutcome, CaptureRequest, ShellRuntimeStatus, StallReport, StopReport,
    WatchdogConfig, WatchdogEvent, WatchdogHandle, WatchdogStatus,
};

pub const EVENT_MENU: &str = "rightkit-shell://menu";
pub const EVENT_TRAY: &str = "rightkit-shell://tray";
pub const EVENT_DEEP_LINK: &str = "rightkit-shell://deep-link";
pub const EVENT_SECOND_INSTANCE: &str = "rightkit-shell://second-instance";
pub const EVENT_STALL: &str = "rightkit-shell://stall";
pub const EVENT_ENGINE: &str = "rightkit-shell://engine";
pub const EVENT_WINDOW: &str = "rightkit-shell://window";
/// A drop on a window (#746, #995): `{ paths, x, y }`. `paths` are the dropped files the path broker
/// has granted to the window (a drop is a person's choice, so it is a grant); `x` and `y` are the drop
/// position in logical pixels of the window, for the renderer to map onto its own drop zones.
pub const EVENT_DROP: &str = "rightkit-shell://drop";
/// A snapshot for the renderer (#746): `{ seq, snapshot }`. `seq` rises by one per emitted snapshot,
/// process-wide, so a renderer that takes the highest `seq` never applies a stale or partial state.
pub const EVENT_SNAPSHOT: &str = "rightkit-shell://snapshot";

static SNAPSHOT_SEQ: Mutex<u64> = Mutex::new(0);

/// Emit `snapshot` to the window `label` as `{ seq, snapshot }` (#746, see [`EVENT_SNAPSHOT`]). The
/// sequence number is taken and the event emitted under one lock, so the events leave in `seq` order
/// and a renderer never sees a state older than one it has applied.
pub fn emit_snapshot(
    app: &AppHandle<Wry>,
    label: &str,
    snapshot: serde_json::Value,
) -> tauri::Result<()> {
    use tauri::Emitter;
    let mut seq = SNAPSHOT_SEQ.lock().unwrap_or_else(|e| e.into_inner());
    *seq += 1;
    app.emit_to(
        label,
        EVENT_SNAPSHOT,
        serde_json::json!({"seq": *seq, "snapshot": snapshot}),
    )
}
pub const EVENT_IDLE: &str = "rightkit-shell://idle";
pub const EVENT_PRESENCE: &str = "rightkit-shell://presence";
/// Emitted instead of exiting when the host opted into [`ShellBuilder::quit_drain`].
pub const EVENT_QUIT_REQUESTED: &str = "rightkit-shell://quit-requested";

type MenuCallback = Arc<dyn Fn(&AppHandle<Wry>, &str) + Send + Sync>;
type CloseHook = Arc<dyn Fn(&AppHandle<Wry>, &str) -> CloseDecision + Send + Sync>;
type NewWindowRouter = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// The app's answer to a window close request (see [`ShellBuilder::on_close_requested`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseDecision {
    /// Let the close proceed under the shell's own rules (window-state save, close-to-tray).
    Allow,
    /// Keep the window open. The close request is refused; the person may ask again.
    Prevent,
    /// Keep the window open because the app will close it itself, once its work is done, with
    /// `rk_shell_force_close`. Same effect as `Prevent` in the shell.
    Defer,
}
type PresenceCallback = Arc<dyn Fn(&AppHandle<Wry>, PresenceState) + Send + Sync>;
type VisibilityCallback = Arc<dyn Fn(&AppHandle<Wry>, lifecycle::Visibility) + Send + Sync>;
type RevealDecider = lifecycle::RevealDecider<AppHandle<Wry>>;

/// What closing the main window does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CloseBehavior {
    /// Closing the last window quits (the default).
    #[default]
    Quit,
    /// Closing hides the main window; the app keeps running (what `close_to_tray(true)` does).
    HideToTray,
    /// Like `HideToTray`, and on macOS the app also drops to an Accessory app (no Dock icon, no menu
    /// bar) while hidden and returns to Regular when revealed. On other platforms it is `HideToTray`.
    HideToBackground,
    /// Closing the main window destroys it and the app keeps running (#414): a tray or menu-bar
    /// host reveals it again by recreating the main window from the app's `tauri.conf.json` entry
    /// with the shell's window policy. The renderer's state is lost with the window; the app keeps
    /// what it needs in its own store.
    DestroyAndRecreate,
}

/// What hiding the main window does to its webview (#955).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WebviewLifecycle {
    /// Hiding keeps the window and its webview alive (the default). WebView2 keeps its browser
    /// process tree resident while hidden; the idle controller may suspend it.
    #[default]
    KeepAlive,
    /// Hiding the main window (a close request that hides, the tray toggle, `rk_shell_window`
    /// `hide`) destroys it instead, so the webview and its WebView2 processes can end, and the next
    /// reveal recreates it from the app's `tauri.conf.json` entry with the shell's window policy.
    /// It implies [`CloseBehavior::DestroyAndRecreate`]'s keep-running rule: the app does not exit
    /// when the last window is gone. The renderer's state is lost with the window; the app keeps
    /// what it needs in its own store. The window's saved geometry is written before it goes.
    /// Whether the WebView2 process tree really exits is a Windows measurement (#955).
    DestroyOnHide,
}

/// Everything the shell shares at runtime (managed Tauri state).
pub struct ShellState {
    // Read only by the macOS native-dispatch path.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) main_thread_id: std::thread::ThreadId,
    pub app_id: String,
    pub app_name: String,
    pub main_label: String,
    pub nav: Arc<NavPolicy>,
    pub opener: Arc<dyn ExternalOpener>,
    /// Capture kinds the host allowed its own pages ([`ShellBuilder::allow_capture`]).
    pub(crate) capture_allowed: Vec<tauri::webview::PermissionKind>,
    pub frameless: bool,
    /// WebView2 user data folder for windows built through `windows::builder`/`open` (see
    /// [`ShellBuilder::webview_data_directory`]).
    pub webview_data_directory: Option<PathBuf>,
    pub close_to_tray: bool,
    /// `CloseBehavior::HideToBackground`: hide and reveal also change the macOS activation policy.
    pub hide_to_background: bool,
    /// `CloseBehavior::DestroyAndRecreate`: closing the main window destroys it, the process keeps running.
    pub destroy_on_close: bool,
    /// [`ShellBuilder::quit_through_close`].
    pub quit_through_close: bool,
    /// A quit has asked the main window to close and that close request has not arrived yet.
    pub(crate) quit_close_sent: AtomicBool,
    /// The main window's last close request came from a quit: the app exits once the window is gone.
    pub(crate) quit_when_closed: AtomicBool,
    /// `WebviewLifecycle::DestroyOnHide`: hiding the main window destroys it.
    pub destroy_on_hide: bool,
    pub on_visibility: Option<VisibilityCallback>,
    /// The app's close hook (see [`ShellBuilder::on_close_requested`]).
    pub close_hook: Option<CloseHook>,
    /// The app's `NewWindowRequested` router (see [`ShellBuilder::on_new_window`]).
    pub new_window_router: Option<NewWindowRouter>,
    /// The app's consent setup for non-web link schemes (see [`ShellBuilder::protocol_consent`]).
    pub protocol_consent: Option<Arc<consent::ProtocolConsent>>,
    /// Labels the app approved to close through `rk_shell_force_close`; each is let through once.
    pub close_approved: Mutex<Vec<String>>,
    /// Modal child label to the parent label it disabled (see `WindowSpec::modal`).
    pub modal_children: Mutex<HashMap<String, String>>,
    /// One-shot payloads waiting for their window (see `WindowSpec::payload`).
    pub payloads: Mutex<HashMap<String, serde_json::Value>>,
    pub(crate) activation: lifecycle::ActivationTracker,
    /// The host's window-visibility policy, obeyed by [`lifecycle::reveal_mode`].
    pub show_policy: lifecycle::ShowPolicy,
    /// The opt-in quit drain (see [`quit`]).
    pub quit: Arc<quit::QuitGate>,
    pub windows: Arc<window_state::WindowStateStore>,
    pub deep: deep_link::DeepLinkQueue,
    pub schemes: Vec<String>,
    pub frontend_ready: AtomicBool,
    pub exiting: AtomicBool,
    pub traffic: frameless::TrafficLights,
    pub autostart: autostart::AutostartSpec,
    pub menu_items: Mutex<HashMap<String, MenuItem<Wry>>>,
    pub menu_checks: Mutex<HashMap<String, CheckMenuItem<Wry>>>,
    pub menu_rows: Mutex<Vec<(String, String)>>,
    pub tray: Option<tray::TrayRuntime>,
    pub on_menu: Option<MenuCallback>,
    /// The app's drop policy (see [`ShellBuilder::file_drop`]).
    pub(crate) file_drop: Option<open_paths::DropPolicy>,
    #[cfg(feature = "engine")]
    pub engine: Option<Arc<engine::EngineHost>>,
    pub hosted: Mutex<Option<rightkit_daemon::Hosted>>,
    pub single_instance: Mutex<String>,
    /// Grants for files the person handed to the app (see [`broker`]).
    pub broker: Arc<PathBroker>,
    pub notifications: notify::NotificationState,
    pub presence: Arc<presence::PresenceDnd>,
    pub idle: Option<idle::IdleHost>,
    pub recovery: Option<recovery::RecoveryStore>,
    /// Result of the startup cache-directory repair (`None` when disabled).
    pub cache_repair: Mutex<Option<(PathBuf, recovery::CacheDirOutcome)>>,
    /// First scheme registered with [`ShellBuilder::stream_protocol`]; the default for `rk_shell_stream_grant`.
    #[cfg(feature = "viewer")]
    pub stream_scheme: Option<String>,
    /// Every scheme registered with [`ShellBuilder::stream_protocol`].
    #[cfg(feature = "viewer")]
    pub stream_schemes: Vec<String>,
    /// Scheme registered with [`ShellBuilder::site_protocol`].
    #[cfg(feature = "viewer")]
    pub site_scheme: Option<String>,
    #[cfg(feature = "viewer")]
    pub site_policy: site::SitePolicy,
    /// Modules this app installed (see [`Module`]).
    pub modules: ModuleSet,
    pub clipboard: clipboard::ClipboardPolicy,
    /// Read-side clipboard options (Windows image preference, opt-in unknown formats).
    pub clipboard_options: clipboard::ClipboardOptions,
    /// Per-app temp directory for clipboard images.
    pub clipboard_dir: PathBuf,
}

/// Called on the first instance when a later launch forwards its argv and working directory.
pub type SecondInstanceCallback = Arc<dyn Fn(&AppHandle<Wry>, &[String], &str) + Send + Sync>;

pub struct ShellBuilder {
    app_id: String,
    app_name: String,
    main_label: String,
    hardening: Hardening,
    hardening_script: HardeningScript,
    policy_main_only: bool,
    devtools_policy: DevToolsPolicy,
    content_webviews: Vec<ContentWebview>,
    capture_allowed: Vec<tauri::webview::PermissionKind>,
    nav: NavPolicy,
    broker_only_navigation: bool,
    extra_internal_schemes: Vec<String>,
    opener: Arc<dyn ExternalOpener>,
    external_open_policy: Option<opener::ExternalOpenPolicy>,
    single_instance: bool,
    close_to_tray: bool,
    hide_to_background: bool,
    destroy_on_close: bool,
    quit_through_close: bool,
    webview_lifecycle: WebviewLifecycle,
    on_visibility: Option<VisibilityCallback>,
    owner_session: bool,
    close_hook: Option<CloseHook>,
    new_window_router: Option<NewWindowRouter>,
    protocol_consent: Option<Arc<consent::ProtocolConsent>>,
    never_show: bool,
    start_accessory: bool,
    never_show_env: Vec<String>,
    never_show_env_values: Vec<(String, String)>,
    reveal_on_reopen: bool,
    lifecycle_only: bool,
    qa_instance_exempt: bool,
    on_second_instance_reveal: Option<RevealDecider>,
    quit_drain: Option<std::time::Duration>,
    frameless: bool,
    webview_data_directory: Option<PathBuf>,
    show_on_ready: Option<bool>,
    state_dir: Option<PathBuf>,
    schemes: Vec<String>,
    menu: Option<MenuSpec>,
    tray: Option<TraySpec>,
    watchdog: Option<WatchdogConfig>,
    on_menu: Option<MenuCallback>,
    file_drop: Option<open_paths::DropPolicy>,
    on_second_instance: Option<SecondInstanceCallback>,
    #[cfg(feature = "viewer")]
    streams: Vec<(String, StreamPolicy)>,
    #[cfg(feature = "viewer")]
    site: Option<(String, site::SitePolicy)>,
    modules: ModuleSet,
    clipboard: clipboard::ClipboardPolicy,
    clipboard_options: clipboard::ClipboardOptions,
    idle_on_error: Option<idle::IdleErrorCallback>,
    idle_on_transition: Option<idle::IdleTransitionCallback>,
    autostart: autostart::AutostartOptions,
    recovery: Option<RecoverySpec>,
    idle_after: Option<std::time::Duration>,
    idle_options: Option<idle::IdleOptions>,
    cache_dir: Option<PathBuf>,
    repair_cache: Option<bool>,
    on_presence: Option<PresenceCallback>,
    #[cfg(feature = "engine")]
    engine: Option<engine::EngineSpec>,
    #[cfg(feature = "engine")]
    engine_policy: engine::EnginePolicy,
    #[cfg(feature = "viewer")]
    previews: Vec<(String, Arc<preview::PreviewStore>)>,
    surfaces: Vec<SurfaceSpec>,
    surface_fallback: Option<(std::time::Duration, Option<String>)>,
}

pub struct Shell {
    cfg: ShellBuilder,
}

impl Shell {
    /// `app_id`: lowercase letters, digits and `-` (it names the single-instance service and the
    /// LaunchAgent / registry entry), at most 40 characters.
    pub fn builder(app_id: &str) -> ShellBuilder {
        ShellBuilder {
            app_id: app_id.to_owned(),
            app_name: app_id.to_owned(),
            main_label: "main".into(),
            hardening: Hardening::default(),
            hardening_script: HardeningScript::default(),
            policy_main_only: false,
            devtools_policy: DevToolsPolicy::default(),
            content_webviews: Vec::new(),
            capture_allowed: Vec::new(),
            nav: NavPolicy::default(),
            broker_only_navigation: false,
            extra_internal_schemes: Vec::new(),
            opener: Arc::new(SystemOpener),
            external_open_policy: None,
            single_instance: true,
            close_to_tray: false,
            hide_to_background: false,
            destroy_on_close: false,
            quit_through_close: false,
            webview_lifecycle: WebviewLifecycle::KeepAlive,
            on_visibility: None,
            owner_session: false,
            close_hook: None,
            new_window_router: None,
            protocol_consent: None,
            never_show: false,
            start_accessory: false,
            never_show_env: Vec::new(),
            never_show_env_values: Vec::new(),
            reveal_on_reopen: true,
            lifecycle_only: false,
            qa_instance_exempt: false,
            on_second_instance_reveal: None,
            quit_drain: None,
            frameless: false,
            webview_data_directory: None,
            show_on_ready: None,
            state_dir: None,
            schemes: Vec::new(),
            menu: None,
            tray: None,
            watchdog: Some(WatchdogConfig::default()),
            on_menu: None,
            file_drop: None,
            on_second_instance: None,
            #[cfg(feature = "viewer")]
            streams: Vec::new(),
            #[cfg(feature = "viewer")]
            site: None,
            modules: ModuleSet::all(),
            clipboard: clipboard::ClipboardPolicy::default(),
            clipboard_options: clipboard::ClipboardOptions::default(),
            idle_on_error: None,
            idle_on_transition: None,
            autostart: autostart::AutostartOptions::default(),
            recovery: None,
            idle_after: None,
            idle_options: None,
            cache_dir: None,
            repair_cache: None,
            on_presence: None,
            #[cfg(feature = "viewer")]
            previews: Vec::new(),
            surfaces: Vec::new(),
            surface_fallback: None,
            #[cfg(feature = "engine")]
            engine: None,
            #[cfg(feature = "engine")]
            engine_policy: Default::default(),
        }
    }
}

impl ShellBuilder {
    pub fn app_name(mut self, name: &str) -> Self {
        self.app_name = name.to_owned();
        self
    }
    pub fn main_label(mut self, label: &str) -> Self {
        self.main_label = label.to_owned();
        self
    }
    pub fn hardening(mut self, h: Hardening) -> Self {
        self.hardening = h;
        self
    }
    /// Select DOM script injection scope for the full plugin (default: all frames).
    /// Native hardening & navigation policy still apply when the script is off.
    pub fn hardening_script(mut self, scope: HardeningScript) -> Self {
        self.hardening_script = scope;
        self
    }
    /// Keep the webview policy (hardening script, native hardening, navigation policy) to the
    /// [`ShellBuilder::main_label`] webview. Every other webview is left to its owner's own policy:
    /// for an app that embeds third-party pages in child views and popups, whose sign-in needs
    /// `window.open` and cross-origin navigation. The DevTools policy still applies to every webview.
    pub fn webview_policy_main_only(mut self) -> Self {
        self.policy_main_only = true;
        self
    }
    /// Who may use DevTools. The default, `DevToolsPolicy::Denied`, makes no webview of the app
    /// inspectable. [`DevToolsPolicy::ContentOnly`] is a named allowance for an app that renders
    /// opened content (host) and must also register that content with
    /// [`ShellBuilder::content_webview`]. The policy applies whichever modules are installed.
    pub fn devtools_policy(mut self, p: DevToolsPolicy) -> Self {
        self.devtools_policy = p;
        self
    }
    /// Register a webview that renders opened content as inspectable under
    /// [`DevToolsPolicy::ContentOnly`]. The main webview can never be registered, and setup fails
    /// with a typed [`DevToolsError`] when the content webview could reach the app's IPC.
    pub fn content_webview(mut self, c: ContentWebview) -> Self {
        self.content_webviews.push(c);
        self
    }
    /// Lets the app's own pages use `kind` (camera, microphone or display capture) in the app windows
    /// the shell builds. Each is refused otherwise, and a content window is always refused. A window
    /// declared in `tauri.conf.json` is Tauri's and is not covered.
    pub fn allow_capture(mut self, kind: tauri::webview::PermissionKind) -> Self {
        self.capture_allowed.push(kind);
        self
    }
    pub fn nav_policy(mut self, p: NavPolicy) -> Self {
        self.nav = p;
        self
    }
    /// Make the navigation policy intercept only the broker hop (`NavPolicy::broker_host`): that
    /// host is handled as [`NavPolicy::decide_broker`] says, and every other top-level navigation
    /// is left to Tauri untouched (no system-browser hand-off, no blocking). Off by default, where
    /// the policy decides every navigation. Without a broker host nothing is intercepted. Does not
    /// change window-open handling.
    pub fn broker_only_navigation(mut self) -> Self {
        self.broker_only_navigation = true;
        self
    }
    /// Treat `scheme` as the app's own content: the webview loads it in place. Adds to
    /// `nav_policy` whatever order they are called in. See [`NavPolicy::with_internal_scheme`].
    ///
    /// # Panics
    /// Panics on a scheme that is empty, malformed, or a web or script scheme (`http`, `https`,
    /// `file`, `javascript`, ...): a programmer error at startup, like an invalid app id.
    pub fn internal_scheme(mut self, scheme: &str) -> Self {
        nav::validate_internal_scheme(scheme).expect("rightkit-tauri-shell: internal_scheme");
        self.extra_internal_schemes.push(scheme.to_owned());
        self
    }
    /// Replace the system link handler (tests, or an app that routes links itself).
    pub fn opener(mut self, o: impl ExternalOpener) -> Self {
        self.opener = Arc::new(o);
        self
    }
    /// Ask the host before the shell opens a link outside the app: `rk_shell_open_external`, a
    /// top-level navigation or `window.open` sent to the system browser (content webviews and the
    /// PDF view included) and an allowed protocol-consent link. `Err` opens nothing, and
    /// `rk_shell_open_external` rejects with the refusal text. It wraps [`ShellBuilder::opener`]
    /// whatever order they are called in. Without this call every link the shell's own rules admit
    /// is opened, as before.
    pub fn external_open_policy(
        mut self,
        policy: impl Fn(&str) -> Result<(), ExternalRefusal> + Send + Sync + 'static,
    ) -> Self {
        self.external_open_policy = Some(Arc::new(policy));
        self
    }
    pub fn single_instance(mut self, on: bool) -> Self {
        self.single_instance = on;
        self
    }
    /// Closing the main window hides it; the app keeps running in the tray until Quit.
    pub fn close_to_tray(mut self, on: bool) -> Self {
        self.close_to_tray = on;
        if !on {
            self.hide_to_background = false;
        }
        self
    }
    /// What closing the main window does. The last of `close_to_tray` and `close_behavior` wins.
    /// [`CloseBehavior::HideToBackground`] is for an app with no tray: it leaves the Dock while
    /// hidden on macOS and is reachable from wherever the host reveals it (a menu-bar item, a
    /// notch, a hotkey, a second launch).
    pub fn close_behavior(mut self, behavior: CloseBehavior) -> Self {
        self.close_to_tray = matches!(
            behavior,
            CloseBehavior::HideToTray | CloseBehavior::HideToBackground
        );
        self.hide_to_background = behavior == CloseBehavior::HideToBackground;
        self.destroy_on_close = behavior == CloseBehavior::DestroyAndRecreate;
        self
    }
    /// What hiding the main window does to its webview (#955). See [`WebviewLifecycle`].
    pub fn webview_lifecycle(mut self, lifecycle: WebviewLifecycle) -> Self {
        self.webview_lifecycle = lifecycle;
        self
    }
    /// Called after the main window is hidden (close, tray toggle) or revealed (tray, second launch,
    /// Dock reopen, opened URL), on the thread that raised the event. Runs after the shell's own
    /// activation-policy change, so a host can drive its own policy with `close_to_tray(true)`
    /// instead of `HideToBackground`.
    pub fn on_visibility(
        mut self,
        f: impl Fn(&AppHandle<Wry>, lifecycle::Visibility) + Send + Sync + 'static,
    ) -> Self {
        self.on_visibility = Some(Arc::new(f));
        self
    }
    /// A tester drives this process: the main webview stays whole for it. Whatever else the builder
    /// says, the webview is not destroyed on hide or suspended when idle, and `on_visibility` is not
    /// called.
    pub fn owner_session(mut self, on: bool) -> Self {
        self.owner_session = on;
        self
    }
    /// Host-declared "never show": the shell shows, unminimises and focuses no window under any
    /// event (reopen, opened URL, second launch, show-on-ready, tray, the window command,
    /// `windows::open`/`reveal`, window-state restore), and on macOS the activation policy is set
    /// to Prohibited at plugin setup, before any window exists. Absolute: it beats `show_on_ready`,
    /// `second_instance_reveal` and every other visibility option. Default off. See also
    /// [`ShellBuilder::never_show_env`]. The host's own direct window calls are outside the shell.
    /// Start under the macOS Accessory policy (no Dock icon, no menu bar) for an app that starts with
    /// no window and shows its main window later. The shell applies the policy at setup and treats it
    /// as the current policy, so the first foreground reveal makes the app Regular, as usual. Off by
    /// default; a no-op off macOS.
    pub fn start_accessory(mut self, on: bool) -> Self {
        self.start_accessory = on;
        self
    }
    pub fn never_show(mut self, on: bool) -> Self {
        self.never_show = on;
        self
    }
    /// Register an environment variable that means never-show for this process when it is set to
    /// exactly `1`, `true`, `yes` or `on` (ASCII case-insensitive; anything else, including empty,
    /// `0` and unrecognised text, is off; read at each reveal, so a harness can set it before
    /// launch). Call it once per name (host: `RIGHTKIT_QA_NATIVE_REAL`).
    ///
    /// # Panics
    /// Panics on an empty name or one containing `=` or NUL: a programmer error at startup.
    pub fn never_show_env(mut self, name: &str) -> Self {
        assert!(
            !name.is_empty() && !name.contains(['=', '\0']),
            "rightkit-tauri-shell: never_show_env needs a plain environment variable name"
        );
        if !self.never_show_env.iter().any(|n| n == name) {
            self.never_show_env.push(name.to_owned());
        }
        self
    }
    /// Register an environment variable that means never-show only when it is set to exactly
    /// `expected` (case-sensitive, no trimming); any other value, or unset, is off. For a harness
    /// that uses its own token.
    ///
    /// # Panics
    /// Panics on an empty name (or one containing `=` or NUL) or an empty `expected`.
    pub fn never_show_env_value(mut self, name: &str, expected: &str) -> Self {
        assert!(
            !name.is_empty() && !name.contains(['=', '\0']) && !expected.is_empty(),
            "rightkit-tauri-shell: never_show_env_value needs a plain variable name and a non-empty expected value"
        );
        let pair = (name.to_owned(), expected.to_owned());
        if !self.never_show_env_values.contains(&pair) {
            self.never_show_env_values.push(pair);
        }
        self
    }
    /// Whether a macOS Dock reopen with no visible window, and an OS-delivered URL or file
    /// (`RunEvent::Opened`), reveal the main window (default on). Off: both still deliver their
    /// links and nothing is shown, unminimised or focused. Also off when `Module::RevealOnReopen`
    /// is not installed.
    pub fn reveal_on_reopen(mut self, on: bool) -> Self {
        self.reveal_on_reopen = on;
        self
    }
    /// A launch with `RIGHTKIT_QA_HIDDEN=1` neither claims the primary nor forwards to the running
    /// instance, so a hidden QA copy never reveals the user's app and is never revealed by it.
    /// Default off (a hidden QA launch arbitrates like any other).
    pub fn qa_instance_exempt(mut self, on: bool) -> Self {
        self.qa_instance_exempt = on;
        self
    }
    /// Keep the default second-launch behaviour (the `second-instance` event and deep links) but let
    /// the host decide whether it reveals and focuses the main window: `f` returns true to reveal.
    /// Ignored when [`ShellBuilder::on_second_instance`] replaces the default.
    pub fn second_instance_reveal(
        mut self,
        f: impl Fn(&AppHandle<Wry>, &[String], &str) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.on_second_instance_reveal = Some(Arc::new(f));
        self
    }
    /// Quit by closing the main window. Quit from the menu or the tray, and on macOS Dock Quit, a
    /// log out and a `SIGTERM`, then send the window an ordinary close request: the page's own close handler runs, can save,
    /// and can refuse (an unsaved document), which keeps the app open. The app exits once the window
    /// is gone, whatever other windows are open. For apps that ask about unsaved work on close; the
    /// drain below cannot refuse a quit. Off by default. Without a main window a quit is immediate.
    /// A log out is stopped while the window closes: the user logs out again afterwards.
    pub fn quit_through_close(mut self, on: bool) -> Self {
        self.quit_through_close = on;
        self
    }
    /// Let the renderer drain before the app exits. A quit request (tray Quit, Cmd+Q, the last
    /// window closing with a webview still alive) then emits `rightkit-shell://quit-requested`
    /// instead of exiting, and the app exits when the renderer calls `rk_shell_finish_quit` or after
    /// [`quit::DEFAULT_QUIT_DRAIN_BOUND`] (15 s), whichever comes first. Off by default: quit is
    /// immediate. `rk_shell_quit` (and `shell.quit({force: true})`) stays immediate either way.
    pub fn quit_drain(mut self, on: bool) -> Self {
        self.quit_drain = on.then_some(quit::DEFAULT_QUIT_DRAIN_BOUND);
        self
    }
    /// [`ShellBuilder::quit_drain`] with the host-side bound set (clamped to
    /// [`quit::MAX_QUIT_DRAIN_BOUND`], 120 s). Give the renderer's own `quitTimeoutMs` (10 s by
    /// default) less than this so its timeout reports before the host gives up.
    pub fn quit_drain_bound(mut self, bound: std::time::Duration) -> Self {
        self.quit_drain = Some(bound);
        self
    }
    /// Frameless chrome for windows created through `windows::builder`/`open` (see `frameless`).
    pub fn frameless(mut self, on: bool) -> Self {
        self.frameless = on;
        self
    }
    /// The WebView2 user data folder for windows created through `windows::builder`/`open`, set on each
    /// window builder instead of the process environment. Windows only (other platforms ignore it).
    /// Unset: windows keep whatever the environment or `webview2_env` provides.
    pub fn webview_data_directory(mut self, path: impl Into<PathBuf>) -> Self {
        self.webview_data_directory = Some(path.into());
        self
    }
    /// [`ShellBuilder::webview_data_directory`] after creating the folder. When it cannot be created
    /// the folder stays unset.
    pub fn webview_data_directory_if_creatable(self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        match std::fs::create_dir_all(&path) {
            Ok(()) => self.webview_data_directory(path),
            Err(_) => self,
        }
    }
    /// Show the main window when its webview is ready (default on). Calling this is an explicit
    /// visibility decision: `RIGHTKIT_QA_HIDDEN` no longer overrides it. `--background` still does.
    pub fn show_on_ready(mut self, on: bool) -> Self {
        self.show_on_ready = Some(on);
        self
    }
    /// Directory for window-state.json (default: `<app data dir>/shell`).
    pub fn state_dir(mut self, dir: PathBuf) -> Self {
        self.state_dir = Some(dir);
        self
    }
    /// Serve in-memory preview documents over `<scheme>://localhost/<token>` (see [`preview`]).
    /// # Panics
    /// Panics on a malformed scheme (a programmer error at startup).
    #[cfg(feature = "viewer")]
    pub fn preview_protocol(mut self, scheme: &str, store: Arc<preview::PreviewStore>) -> Self {
        let scheme =
            nav::validate_internal_scheme(scheme).expect("rightkit-tauri-shell: preview_protocol");
        self.previews.retain(|(s, _)| *s != scheme);
        self.previews.push((scheme, store));
        self
    }

    /// Declare a window surface (a named shape of the main window: size, minimum, placement,
    /// activation, close behaviour) the renderer selects with `rk_shell_set_surface` (see
    /// [`surface`]). Declare each id once; an invalid or repeated spec fails plugin setup.
    pub fn surface(mut self, spec: SurfaceSpec) -> Self {
        self.surfaces.push(spec);
        self
    }

    /// Bounded first-ready fallback for surfaces: when the main window has not been shaped by
    /// `rk_shell_set_surface` within `wait` (at most 60 s), shape it as `default_surface` and show
    /// it as that surface's activation says. Cancelled by any `set_surface` and by app exit; a
    /// `never_show` host or a background launch is still obeyed.
    pub fn surface_fallback(mut self, wait: std::time::Duration, default_surface: &str) -> Self {
        self.surface_fallback = Some((wait, Some(default_surface.to_owned())));
        self
    }

    /// URL schemes this app accepts as deep links (`myapp` for `myapp://...`).
    pub fn deep_link_scheme(mut self, scheme: &str) -> Self {
        self.schemes.push(scheme.to_ascii_lowercase());
        self
    }
    pub fn menu(mut self, m: MenuSpec) -> Self {
        self.menu = Some(m);
        self
    }
    pub fn tray(mut self, t: TraySpec) -> Self {
        self.tray = Some(t);
        self
    }
    /// Login-item options: the launch arguments, macOS `LowPriorityIO`, and removing the entry
    /// `tauri-plugin-autostart` wrote (see [`autostart`]).
    pub fn autostart_options(mut self, options: autostart::AutostartOptions) -> Self {
        self.autostart = options;
        self
    }
    /// Called once per stall episode with the stall duration, on the watchdog thread (a host can
    /// write a hang dump here). Applies to the watchdog config in place: call it after
    /// [`ShellBuilder::watchdog`], or it has no effect. No effect when the watchdog is disabled.
    pub fn on_stall(mut self, f: impl Fn(&watchdog::StallReport) + Send + Sync + 'static) -> Self {
        if let Some(config) = self.watchdog.as_mut() {
            config.on_stall = Some(Arc::new(f));
        }
        self
    }
    pub fn watchdog(mut self, w: Option<WatchdogConfig>) -> Self {
        self.watchdog = w;
        self
    }
    /// Rust-side handler for custom menu item clicks (the event is always emitted too).
    /// Replace the default second-launch behaviour (event + reveal the main window) with `f`,
    /// which receives the first instance's handle, the second launch's argv and its cwd, and fully
    /// owns focus. Arbitration is unchanged. URLs on that argv still reach [`open_url`] handlers
    /// and [`open_url::current_urls`] before `f` runs.
    pub fn on_second_instance(
        mut self,
        f: impl Fn(&AppHandle<Wry>, &[String], &str) + Send + Sync + 'static,
    ) -> Self {
        self.on_second_instance = Some(Arc::new(f));
        self
    }
    /// The second-launch behaviour of an app whose installer asks the running instance to save
    /// before it replaces files. A second launch carrying [`lifecycle::PREPARE_SETUP_ARG`] emits
    /// [`lifecycle::EVENT_PREPARE_SETUP`] to the page and shows nothing; any other reveals the main
    /// window. `sent` receives the result of that emit.
    ///
    /// This is an [`ShellBuilder::on_second_instance`] callback: it replaces the default behaviour,
    /// and a later `on_second_instance` call replaces it.
    pub fn prepare_setup_on_second_instance(
        self,
        sent: impl Fn(tauri::Result<()>) + Send + Sync + 'static,
    ) -> Self {
        self.on_second_instance(move |app, argv, _cwd| {
            use tauri::Emitter;
            if lifecycle::wants_prepare_setup(argv) {
                sent(app.emit(lifecycle::EVENT_PREPARE_SETUP, ()));
                return;
            }
            windows::reveal_with(app, None, lifecycle::RevealSource::SecondInstance);
        })
    }
    /// Let the app veto or defer a window close (for example while work is unsaved). `f` runs first in
    /// every close request, before the window-state save and close-to-tray: [`CloseDecision::Allow`]
    /// lets the close proceed, `Prevent` and `Defer` keep the window open. A deferred window is closed
    /// by the app with `rk_shell_force_close`, which the hook does not see again.
    pub fn on_close_requested(
        mut self,
        f: impl Fn(&AppHandle<Wry>, &str) -> CloseDecision + Send + Sync + 'static,
    ) -> Self {
        self.close_hook = Some(Arc::new(f));
        self
    }
    /// Hand a page's `window.open` / `target=_blank` request to the app first (#1053). `f` gets the
    /// URL; returning `true` means the app handled it (it opens the link itself, or shows its own
    /// window) and the shell refuses the new window. `false` leaves the request to the shell's
    /// popup and navigation policy.
    pub fn on_new_window(mut self, f: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        self.new_window_router = Some(Arc::new(f));
        self
    }
    /// Confirm a page's request to open a non-web scheme (`example-app:`, `ms-settings:`; #640) with the
    /// native three-choice dialog: Deny, Allow once, Always allow. A remembered grant opens the link
    /// without asking; a request from a page other than the pinned origin is refused without a
    /// dialog. Without this call such requests are refused, as before. The consent words and the
    /// grant storage are the app's ([`consent::ProtocolConsent`]).
    pub fn protocol_consent(mut self, consent: consent::ProtocolConsent) -> Self {
        self.protocol_consent = Some(Arc::new(consent));
        self
    }
    pub fn on_menu(mut self, f: impl Fn(&AppHandle<Wry>, &str) + Send + Sync + 'static) -> Self {
        self.on_menu = Some(Arc::new(f));
        self
    }
    /// Take files dropped on the main window under the app's own filter and event name instead of
    /// the default [`EVENT_DROP`] delivery (see [`open_paths::DropPolicy`]).
    pub fn file_drop(mut self, policy: open_paths::DropPolicy) -> Self {
        self.file_drop = Some(policy);
        self
    }
    /// Serve broker-granted files over a ranged custom protocol: `<scheme>://localhost/<id>` with
    /// the id from `rk_shell_stream_grant` (see [`stream`]). Off unless this is called.
    #[cfg(feature = "viewer")]
    pub fn stream_protocol(mut self, scheme: &str, policy: StreamPolicy) -> Self {
        let scheme = scheme.to_ascii_lowercase();
        self.streams.retain(|(s, _)| *s != scheme);
        self.streams.push((scheme, policy));
        self
    }
    /// Serve allowlisted subresources of granted site roots over `<scheme>://localhost/<token>/<path>`
    /// (see [`site`]). Granted with the `rk_shell_site_grant` command. Off unless this is called.
    #[cfg(feature = "viewer")]
    pub fn site_protocol(mut self, scheme: &str, policy: site::SitePolicy) -> Self {
        self.site = Some((scheme.to_ascii_lowercase(), policy));
        self
    }
    /// Age after which clipboard temp images are purged (default one hour; see [`clipboard`]).
    pub fn clipboard_purge_after(mut self, age: std::time::Duration) -> Self {
        self.clipboard.purge_after = age;
        self
    }
    /// Read-side clipboard options for `rk_shell_clipboard_read` and `rk_shell_clipboard_item`: the
    /// Windows bitmap preference and the opt-in capture of unknown pasteboard types (see
    /// [`clipboard::ClipboardOptions`]). The default captures no unknown types and prefers PNG.
    pub fn clipboard_options(mut self, options: clipboard::ClipboardOptions) -> Self {
        self.clipboard_options = options;
        self
    }
    /// Enable crash-safe setup recovery commands (see [`recovery`]).
    pub fn recovery(mut self, spec: RecoverySpec) -> Self {
        self.recovery = Some(spec);
        self
    }
    /// Suspend the main webview after it has been hidden this long (see [`idle`]). Off by default.
    pub fn webview_idle(mut self, suspend_after: std::time::Duration) -> Self {
        self.idle_after = Some(suspend_after);
        self
    }
    /// [`ShellBuilder::webview_idle`] with the full option set: the per-host timeout
    /// (`IdleOptions::suspend_after`, default [`idle::DEFAULT_SUSPEND_AFTER`]), starting the timer
    /// when the main window is minimised, hiding the WebView2 controller when the timer fires
    /// instead of at once, and whether idle events are emitted where nothing is suspended. A later
    /// `webview_idle(d)` replaces only the timeout.
    pub fn webview_idle_options(mut self, options: idle::IdleOptions) -> Self {
        self.idle_after = Some(options.suspend_after);
        self.idle_options = Some(options);
        self
    }
    /// Receive suspend and resume failures of the main webview (see [`idle::IdleFailure`]). Without
    /// this, platform failures are silent.
    pub fn webview_idle_on_error(
        mut self,
        f: impl Fn(&idle::IdleFailure) + Send + Sync + 'static,
    ) -> Self {
        self.idle_on_error = Some(Arc::new(f));
        self
    }
    /// Receive one [`idle::IdleTransition`] each time the main webview is really suspended or
    /// resumed (window label and elapsed time), for the host's log. Without this nothing changes.
    pub fn webview_idle_on_transition(
        mut self,
        f: impl Fn(&idle::IdleTransition) + Send + Sync + 'static,
    ) -> Self {
        self.idle_on_transition = Some(Arc::new(f));
        self
    }
    /// App cache directory to keep usable (default: Tauri's app cache dir).
    pub fn cache_dir(mut self, dir: PathBuf) -> Self {
        self.cache_dir = Some(dir);
        self
    }
    /// Repair a dangling symlink / stray file at the cache directory on startup (default on; default
    /// off under `lifecycle_only`, where this call turns it on).
    pub fn repair_cache(mut self, on: bool) -> Self {
        self.repair_cache = Some(on);
        self
    }
    /// Rust-side hook for automatic presence changes (meeting started, fullscreen app, ...).
    pub fn on_presence(
        mut self,
        f: impl Fn(&AppHandle<Wry>, PresenceState) + Send + Sync + 'static,
    ) -> Self {
        self.on_presence = Some(Arc::new(f));
        self
    }
    /// Engine wiring with native method/deadline policy & optional bounded supervision. The
    /// policy is required: a default [`engine::EnginePolicy`] denies every method.
    #[cfg(feature = "engine")]
    pub fn engine_with_policy(
        mut self,
        spec: engine::EngineSpec,
        policy: engine::EnginePolicy,
    ) -> Self {
        self.engine = Some(spec);
        self.engine_policy = policy;
        self
    }
    pub fn build(mut self) -> Shell {
        if self.owner_session {
            self.webview_lifecycle = WebviewLifecycle::KeepAlive;
            self.idle_after = None;
            self.idle_options = None;
            self.on_visibility = None;
        }
        assert!(
            !self.app_id.is_empty()
                && self.app_id.len() <= 40
                && self
                    .app_id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
            "rightkit-tauri-shell: app_id must be lowercase letters, digits and '-' (<= 40 chars)"
        );
        Shell { cfg: self }
    }
}

impl Shell {
    /// Install single-instance arbitration only. Add this plugin FIRST.
    /// Only the builder's app_id is used; arbitration is always enabled.
    /// The callback receives forwarded argv & cwd and owns all second-launch behavior.
    /// Launches are not parked: the callback can run while the app is still starting, before its
    /// windows exist.
    /// No script, navigation policy, window state, presence loop or ShellState is installed.
    /// Keep using the app's own invoke handler; `handler!` requires the full shell.
    pub fn single_instance_plugin(
        self,
        on_second_instance: impl Fn(&AppHandle<Wry>, &[String], &str) + Send + Sync + 'static,
    ) -> TauriPlugin<Wry> {
        if self.cfg.owner_session {
            lifecycle::note_tester();
        }
        let app_id = self.cfg.app_id;
        PluginBuilder::<Wry>::new("rightkit-single-instance")
            .setup(move |app, _api| {
                let handle = app.clone();
                let version = app.package_info().version.to_string();
                let identifier = app.config().identifier.clone();
                let arbitration = instance::arbitrate_with_legacy(
                    &app_id,
                    &version,
                    Some(identifier.as_str()),
                    Arc::new(move |second| {
                        on_second_instance(&handle, &second.argv, &second.cwd);
                    }),
                );
                match arbitration {
                    instance::Arbitration::Primary(hosted) => {
                        app.manage(PluginClaim(single_instance::hold(hosted)));
                    }
                    instance::Arbitration::Secondary => std::process::exit(0),
                    // Fail closed: an undecidable claim must not run as a second primary.
                    instance::Arbitration::Unavailable(why) => {
                        return Err(unavailable_error(&why));
                    }
                    instance::Arbitration::InvalidAppId(e) => return Err(invalid_app_id_error(&e)),
                }
                Ok(())
            })
            .on_event(|app, event| {
                if matches!(event, tauri::RunEvent::Exit) {
                    if let Some(claim) = app.try_state::<PluginClaim>() {
                        single_instance::release(claim.0);
                    }
                }
            })
            .build()
    }

    /// The shell's lifecycle without its webview policy: single instance, close behaviour, tray,
    /// menu, second-launch routing, deep links, quit and the commands, but no hardening init script
    /// or native hardening, no navigation policy, no presence thread, no watchdog and no
    /// window-state restore or save. The same as
    /// `ShellPlugin::builder().shell(self).lifecycle_only()`. [`Shell::plugin`] is unchanged.
    /// Prefer [`Shell::host_windows_plugin`]: lifecycle_only also removes JS hardening and the
    /// navigation policy.
    pub fn lifecycle_plugin(self) -> TauriPlugin<Wry> {
        ShellPlugin::builder().shell(self).lifecycle_only()
    }

    /// The shell for an app that owns its windows: [`ShellPluginBuilder::host_windows`]. The
    /// lifecycle and the webview policy (JS hardening, navigation policy) stay on; window-state
    /// restore, show-on-ready, presence and the watchdog are off. The same as
    /// `ShellPlugin::builder().shell(self).host_windows().build()`. [`Shell::plugin`] is unchanged.
    pub fn host_windows_plugin(self) -> TauriPlugin<Wry> {
        ShellPlugin::builder().shell(self).host_windows().build()
    }

    /// The single Tauri plugin that installs the whole shell, with every module enabled. Add it FIRST
    /// so single-instance arbitration runs before any other plugin does work. To opt modules out, use
    /// [`ShellPlugin::builder`].
    pub fn plugin(self) -> TauriPlugin<Wry> {
        ShellPlugin::builder().shell(self).build()
    }
}

/// `window.__RIGHTKIT_PLATFORM__ = "<name>";`, the same snippet `platformInitializationScript` in
/// `@rightkit/platform-ui` returns, from the compile target. `None` on a target that package does not
/// name (Android), so the renderer keeps its fallback.
pub(crate) fn platform_init_script() -> Option<String> {
    platform_init::script()
}

/// The one startup script of the plugin: the hardening first, then the scripts of the top frame in
/// their order. Each runs in a function of its own whose error is logged, so one that fails does not
/// stop the next. With `all_frames` only the hardening runs in child frames.
fn startup_script(
    hardening: Option<&str>,
    all_frames: bool,
    top_only: &[String],
) -> Option<String> {
    let guarded = |script: &str| {
        format!(
            "try {{ (function () {{\n{script}\n}})(); }} catch (error) {{ console.error(\"rightkit-tauri-shell startup script\", error); }}\n"
        )
    };
    let top: String = top_only.iter().map(|script| guarded(script)).collect();
    // WebView2 injects even main-frame-only scripts into child frames, so the body is guarded as
    // well as asking for native main-frame scope (WKWebView honors that scope).
    match hardening {
        Some(hardening) if all_frames => Some(format!(
            "{}if (window.top === window.self) {{\n{top}}}\n",
            guarded(hardening)
        )),
        None if top.is_empty() => None,
        hardening => Some(format!(
            "if (window.top !== window.self) {{ return; }}\n{}{top}",
            hardening.map(guarded).unwrap_or_default()
        )),
    }
}

/// Whether the webview policy reaches `label`: every webview, or the one it is kept to.
fn policy_covers(only: Option<&str>, label: &str) -> bool {
    only.is_none_or(|only| only == label)
}

/// Build the plugin for `cfg`, honouring `cfg.modules`. Shared by [`Shell::plugin`] and
/// [`ShellPluginBuilder::build`].
pub(crate) fn install(cfg: ShellBuilder) -> TauriPlugin<Wry> {
    if cfg.owner_session {
        lifecycle::note_tester();
    }
    let modules = cfg.modules;
    let mut nav_policy = cfg.nav.clone();
    for scheme in &cfg.extra_internal_schemes {
        nav_policy = nav_policy
            .with_internal_scheme(scheme)
            .expect("rightkit-tauri-shell: internal_scheme");
    }
    let nav = Arc::new(nav_policy);
    // Every link hand-off reads this one opener, so the host policy covers them all.
    let opener: Arc<dyn ExternalOpener> = match cfg.external_open_policy.clone() {
        Some(policy) => Arc::new(PolicyOpener::from_shared(Arc::clone(&cfg.opener), policy)),
        None => Arc::clone(&cfg.opener),
    };
    let hardening = cfg.hardening.clone();
    let script_scope = cfg.hardening_script;
    let (nav_hook, opener_hook) = (Arc::clone(&nav), Arc::clone(&opener));
    let broker_only = cfg.broker_only_navigation;
    let hardening_for_views = hardening.clone();
    // DevTools: the process guard and the gate. A failure is carried to plugin setup, which
    // refuses to start; until then every webview is treated as denied.
    let guard_result = devtools::guard_process_start();
    let gate_result = devtools::build_gate(
        cfg.devtools_policy,
        &cfg.main_label,
        &cfg.content_webviews,
        cfg!(feature = "content-devtools"),
    );
    let gate_for_views = gate_result
        .clone()
        .unwrap_or_else(|_| DevToolsGate::denied(&cfg.main_label));
    let content_labels = gate_for_views.content_labels();
    let harden_webviews = modules.contains(Module::JsHardening);
    let policy_label = cfg.policy_main_only.then(|| cfg.main_label.clone());
    let (nav_scope, view_scope) = (policy_label.clone(), policy_label.clone());
    let show_on_ready_explicit = cfg.show_on_ready;
    // `lifecycle_only` turns ShowOnReady off; only the host's explicit `show_on_ready(true)` brings
    // it back. Every other module set is decided by `modules` alone.
    let show_on_ready_module = lifecycle::show_on_ready_installed(
        modules.contains(Module::ShowOnReady),
        cfg.lifecycle_only,
        show_on_ready_explicit,
    );
    let ready_policy = show_policy_of(&cfg);
    let restore_windows = modules.contains(Module::WindowState);
    let main_label = cfg.main_label.clone();
    #[cfg(feature = "viewer")]
    let previews = cfg.previews.clone();
    #[cfg(feature = "viewer")]
    let (streams, site) = if modules.contains(Module::Stream) {
        (cfg.streams.clone(), cfg.site.clone())
    } else {
        (Vec::new(), None)
    };

    let mut plugin = PluginBuilder::<Wry>::new("rightkit-shell");
    // The browser process may write its port file after the webview is ready: look once more
    // when the first page has loaded.
    plugin = plugin.on_page_load(|webview, payload| {
        if matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
            lifecycle::renderer_gone(webview.app_handle(), webview.label());
        }
        #[cfg(feature = "app-lock")]
        if matches!(payload.event(), tauri::webview::PageLoadEvent::Started)
            && !host::app_lock::invalidate(
                webview.app_handle(),
                Some(webview.label()),
                host::app_lock::LifecycleEvent::Navigation,
            )
        {
            return;
        }
        if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
            if let Err(e) = devtools::verify_after_first_navigation(webview.app_handle()) {
                eprintln!("{e}");
                webview.app_handle().exit(1);
            }
        }
    });
    if modules.contains(Module::NavigationPolicy) {
        plugin = plugin.on_navigation(move |webview, url| {
            if !policy_covers(nav_scope.as_deref(), webview.label()) {
                return true;
            }
            // A popup the shell built is governed by the hooks it was built with.
            if windows::is_popup(webview.label()) {
                return true;
            }
            // A remote-origin content window is governed by its own spec (origin allow-list).
            #[cfg(feature = "viewer")]
            if content_webview::is_content(webview.label()) {
                return true;
            }
            let decision = if broker_only {
                match nav_hook.decide_broker(url) {
                    Some(decision) => decision,
                    None => return true,
                }
            } else {
                nav_hook.decide(url)
            };
            match decision {
                NavDecision::Allow => true,
                NavDecision::External { url } => {
                    if let Err(e) = opener::open_checked(opener_hook.as_ref(), &url) {
                        eprintln!("rightkit-tauri-shell: external link not opened: {e}");
                    }
                    false
                }
                NavDecision::Block => false,
            }
        });
    }
    plugin = plugin
        .on_webview_ready(move |webview| {
            let decision = gate_for_views.decide(webview.label());
            // The DevTools policy is not a module: it applies to every webview, always.
            // A denied webview whose DevTools could not be disabled is refused: it has been
            // closed and reported, and nothing else is set up for it.
            if devtools::apply_native(&webview, decision).is_err() {
                return;
            }
            if harden_webviews && policy_covers(view_scope.as_deref(), webview.label()) {
                harden::apply_native(&webview, &hardening_for_views, decision);
            }
            if let Err(e) = devtools::verify_not_remote_debuggable(webview.app_handle()) {
                eprintln!("{e}");
                webview.app_handle().exit(1);
                return;
            }
            let app = webview.app_handle().clone();
            let label = webview.label().to_owned();
            lifecycle::enforce_never_show(&app, &ready_policy);
            windows::with_placement_announced(&app, &label, || {
                if restore_windows {
                    if let Some(state) = app.try_state::<ShellState>() {
                        if let Err(e) = state.windows.restore(&app, &label) {
                            eprintln!("rightkit-tauri-shell: window {label} not restored: {e}");
                        }
                    }
                }
            });
            if label == main_label
                && lifecycle::show_on_ready_decision(
                    show_on_ready_explicit,
                    show_on_ready_module,
                    lifecycle::launched_in_background(),
                    lifecycle::qa_hidden(),
                )
            {
                if let Some(w) = crate::shell_window::shell_window(&app, &label) {
                    // Through the guard: a never-show host gets nothing here.
                    if let Err(e) = crate::windows::show_window(
                        &app,
                        &w,
                        lifecycle::RevealSource::ShowOnReady,
                        windows::RevealStyle::ShowOnly,
                    ) {
                        eprintln!("rightkit-tauri-shell: window {label} not shown on ready: {e}");
                    }
                }
            }
        })
        .on_event(|app, event| {
            // Before the lifecycle below stops the engine: the system may cut that wait short by ending the process.
            if matches!(event, tauri::RunEvent::Exit) {
                #[cfg(feature = "quick-fill")]
                quick_fill::release(app);
                if let Some(secrets) = app.try_state::<clipboard::SecretClipboard>() {
                    if let Err(e) = secrets.clear() {
                        eprintln!(
                            "rightkit-tauri-shell: the copied secret was not cleared on exit: {e}"
                        );
                    }
                }
            }
            #[cfg(feature = "app-lock")]
            match event {
                tauri::RunEvent::Resumed => {
                    if !host::app_lock::invalidate(
                        app,
                        None,
                        host::app_lock::LifecycleEvent::Resume,
                    ) {
                        return;
                    }
                }
                tauri::RunEvent::WindowEvent {
                    label,
                    event: tauri::WindowEvent::Destroyed,
                    ..
                } if !host::app_lock::invalidate(
                    app,
                    Some(label),
                    host::app_lock::LifecycleEvent::Destruction,
                ) =>
                {
                    return;
                }
                _ => {}
            }
            if app.try_state::<ShellState>().is_some() {
                lifecycle::run_event(app, event);
            }
        })
        .setup(move |app, _api| {
            let app = app.clone();
            if let Err(e) = guard_result {
                eprintln!("{e}");
                return Err(Box::new(e));
            }
            match gate_result {
                Ok(gate) => {
                    app.manage(gate);
                }
                Err(e) => {
                    eprintln!("{e}");
                    return Err(Box::new(e));
                }
            }
            app.manage(clipboard::SecretClipboard::default());
            setup(&app, cfg, nav, opener)
        });
    // Tauri keeps ONE script per plugin: `js_init_script` and `js_init_script_on_all_frames` replace
    // whatever was set before, so everything is joined here and set once.
    let hardening_script =
        (harden_webviews && !matches!(script_scope, HardeningScript::Off)).then(|| {
            let script = hardening.script_for(&content_labels);
            match &policy_label {
                Some(label) => harden::only_in(label, &script),
                None => script,
            }
        });
    // Every profile, `lifecycle_only` included: the first render already knows the OS.
    let mut top_only: Vec<String> = platform_init_script().into_iter().collect();
    // Before Tauri's own drag script sees the press (window capture phase).
    if cfg!(target_os = "macos") {
        top_only.push(include_str!("titlebar_zoom.js").to_owned());
    }
    let all_frames = matches!(script_scope, HardeningScript::AllFrames);
    if let Some(script) = startup_script(hardening_script.as_deref(), all_frames, &top_only) {
        plugin = if hardening_script.is_some() && all_frames {
            plugin.js_init_script_on_all_frames(script)
        } else {
            plugin.js_init_script(script)
        };
    }
    #[cfg(feature = "viewer")]
    for (scheme, policy) in streams {
        plugin = plugin.register_asynchronous_uri_scheme_protocol(
            scheme,
            move |ctx, request, responder| {
                let state = ctx.app_handle().state::<ShellState>();
                stream::serve(&state.broker, &policy, &request, move |response| {
                    responder.respond(response)
                });
            },
        );
    }
    #[cfg(feature = "viewer")]
    if let Some((scheme, policy)) = site {
        plugin = plugin.register_asynchronous_uri_scheme_protocol(
            scheme,
            move |ctx, request, responder| {
                let state = ctx.app_handle().state::<ShellState>();
                site::serve_site_request(&state.broker, &policy, &request, move |response| {
                    responder.respond(response)
                });
            },
        );
    }
    #[cfg(feature = "viewer")]
    for (scheme, store) in previews {
        plugin = plugin.register_asynchronous_uri_scheme_protocol(
            scheme,
            move |_ctx, request, responder| {
                responder.respond(preview::serve_preview_request(&store, &request));
            },
        );
    }
    plugin.build()
}

/// The claim token of the primary the single-instance plugin holds for the process lifetime.
struct PluginClaim(u64);

/// The startup error for an undecidable single-instance claim.
fn unavailable_error(why: &str) -> Box<dyn std::error::Error> {
    format!("rightkit-tauri-shell: single-instance could not be decided, refusing to start as a second primary: {why}").into()
}

/// An app id that cannot name the single-instance service: a programming error, so startup fails
/// with the id and the rule instead of running with single-instance protection silently off.
fn invalid_app_id_error(e: &instance::InvalidAppId) -> Box<dyn std::error::Error> {
    format!("rightkit-tauri-shell: single-instance cannot start, app id is not usable: {e}").into()
}

/// Engine-authored text on its way to the webview: scrubbed, or left out when this build has no
/// scrubber (feature `logs` off).
#[cfg(all(feature = "engine", feature = "logs"))]
fn webview_text(text: &str) -> String {
    rightkit_logs::scrub_text(text)
}

#[cfg(all(feature = "engine", not(feature = "logs")))]
fn webview_text(_: &str) -> String {
    String::new()
}

/// An engine-authored value on its way to the webview, as [`webview_text`].
#[cfg(all(feature = "engine", feature = "logs"))]
fn webview_value(value: &mut serde_json::Value) {
    rightkit_logs::scrub_value(value);
}

#[cfg(all(feature = "engine", not(feature = "logs")))]
fn webview_value(value: &mut serde_json::Value) {
    *value = serde_json::Value::Null;
}

/// A failed engine call as the webview may see it: its message is scrubbed, or left out when this
/// build has no scrubber. `details` is protocol data a host may need intact (a sign-in address, a
/// revision to compare), so it passes through.
#[cfg(feature = "engine")]
fn webview_call_error(mut error: engine::EngineCallError) -> engine::EngineCallError {
    error.message = webview_text(&error.message);
    error
}

/// The supervisor's lifecycle event as the webview may see it.
#[cfg(feature = "engine")]
fn webview_lifecycle_event(mut event: engine::LifecycleEvent) -> engine::LifecycleEvent {
    let scrub = |text: Option<String>| {
        text.map(|text| webview_text(&text))
            .filter(|text| !text.is_empty())
    };
    event.stderr_tail = scrub(event.stderr_tail);
    event.last_exit_reason = scrub(event.last_exit_reason);
    event.message = webview_text(&event.message);
    event
}

/// A lifecycle state (`EngineHost::lifecycle` or the start outcome) as the webview may see it.
#[cfg(feature = "engine")]
fn webview_lifecycle_state(mut state: serde_json::Value) -> serde_json::Value {
    for key in ["message", "last_error"] {
        if let Some(serde_json::Value::String(text)) = state.get_mut(key) {
            *text = webview_text(text);
        }
    }
    // The engine's greeting is its own free-form object.
    if let Some(hello) = state.get_mut("hello") {
        webview_value(hello);
    }
    state
}

/// The window-visibility policy a configuration declares.
fn show_policy_of(cfg: &ShellBuilder) -> lifecycle::ShowPolicy {
    lifecycle::ShowPolicy {
        never_show: cfg.never_show,
        never_show_env: cfg.never_show_env.clone(),
        never_show_env_values: cfg.never_show_env_values.clone(),
        reveal_on_reopen: cfg.reveal_on_reopen && cfg.modules.contains(Module::RevealOnReopen),
    }
}

fn setup(
    app: &AppHandle<Wry>,
    cfg: ShellBuilder,
    nav: Arc<NavPolicy>,
    opener: Arc<dyn ExternalOpener>,
) -> Result<(), Box<dyn std::error::Error>> {
    // 0. Never-show: Prohibited before arbitration, menus, tray or any window exists.
    let show_policy = show_policy_of(&cfg);
    lifecycle::enforce_never_show(app, &show_policy);
    if cfg.start_accessory {
        lifecycle::enforce_start_accessory(app);
    }
    // 1. Single-instance arbitration, before anything heavy.
    let mut single = String::from("disabled");
    // A forwarded launch needs `ShellState`, the open-paths queue and the windows: it waits until the
    // app is ready.
    let parked = Arc::new(lifecycle::LaunchPark::new());
    let mode = lifecycle::instance_mode(
        cfg.single_instance,
        cfg.qa_instance_exempt,
        lifecycle::qa_hidden(),
    );
    if mode == lifecycle::InstanceMode::QaExempt {
        single = "qa-exempt".into();
    }
    if mode == lifecycle::InstanceMode::Arbitrate {
        let for_cb = app.clone();
        let park = Arc::clone(&parked);
        let custom = cfg.on_second_instance.clone();
        let decider = cfg.on_second_instance_reveal.clone();
        let version = app.package_info().version.to_string();
        let identifier = app.config().identifier.clone();
        match instance::arbitrate_with_legacy(
            &cfg.app_id,
            &version,
            Some(identifier.as_str()),
            Arc::new(move |s| {
                if let Some((argv, cwd)) = park.offer((s.argv.clone(), s.cwd.clone())) {
                    lifecycle::on_second_launch(
                        &for_cb,
                        custom.as_ref(),
                        &argv,
                        &cwd,
                        decider.as_ref(),
                    )
                }
            }),
        ) {
            instance::Arbitration::Primary(h) => {
                // Held for the process lifetime (or until `SingleInstance::destroy`).
                let _claim = single_instance::hold(h);
                single = "primary".into();
            }
            instance::Arbitration::Secondary => std::process::exit(0),
            // Fail closed: setup errors abort startup instead of running as a second primary.
            instance::Arbitration::Unavailable(why) => return Err(unavailable_error(&why)),
            instance::Arbitration::InvalidAppId(e) => return Err(invalid_app_id_error(&e)),
        }
        // An app opened again at once can start while its last WebView2 processes still hold the
        // profile: creating a window then fails and ends the start.
        #[cfg(windows)]
        if let Ok(default_folder) = app.path().app_local_data_dir() {
            webview2_env::wait_for_released_profile(&default_folder);
        }
    }

    // 2. Shared state.
    let state_dir = match cfg.state_dir.clone() {
        Some(d) => d,
        None => app
            .path()
            .app_data_dir()
            .map(|d| d.join("shell"))
            .unwrap_or_else(|_| std::env::temp_dir().join(&cfg.app_id)),
    };
    lifecycle::take_open_window(&state_dir);
    let exe = std::env::current_exe().unwrap_or_default();
    let tray_runtime = cfg.tray.as_ref().map(|t| tray::TrayRuntime {
        icon: Mutex::new(None),
        ids: Mutex::new(Default::default()),
        show_label: t.show_label.clone(),
        quit_label: t.quit_label.clone(),
    });
    #[cfg(feature = "engine")]
    let engine = cfg.engine.clone().map(|s| {
        Arc::new(engine::EngineHost::with_policy(
            s,
            cfg.engine_policy.clone(),
        ))
    });
    // A lifecycle-only host owns its cache: repair is off unless it asked for it.
    let cache_repair = if lifecycle::repair_cache_enabled(cfg.repair_cache, cfg.lifecycle_only) {
        let dir = cfg
            .cache_dir
            .clone()
            .or_else(|| app.path().app_cache_dir().ok());
        dir.and_then(|d| recovery::ensure_cache_dir(&d).ok().map(|o| (d, o)))
    } else {
        None
    };
    let presence = Arc::new(presence::PresenceDnd::new());
    if cfg.modules.contains(Module::Presence) {
        let (handle, on_presence) = (app.clone(), cfg.on_presence.clone());
        presence::start_loop(Arc::clone(&presence), cfg.app_name.clone(), move |s| {
            use tauri::Emitter;
            let _ = handle.emit(EVENT_PRESENCE, s);
            if let Some(cb) = &on_presence {
                cb(&handle, s);
            }
        });
    }
    let recovery = if cfg.modules.contains(Module::Recovery) {
        cfg.recovery
            .clone()
            .map(|spec| recovery::RecoveryStore::new(spec, &state_dir))
    } else {
        None
    };
    #[cfg(feature = "viewer")]
    let stream_schemes: Vec<String> = if cfg.modules.contains(Module::Stream) {
        cfg.streams.iter().map(|(s, _)| s.clone()).collect()
    } else {
        Vec::new()
    };
    #[cfg(feature = "viewer")]
    let site_scheme = if cfg.modules.contains(Module::Stream) {
        cfg.site.as_ref().map(|(s, _)| s.clone())
    } else {
        None
    };
    let autostart_spec = autostart::AutostartSpec {
        app_id: cfg.app_id.clone(),
        app_name: cfg.app_name.clone(),
        executable: exe,
        options: cfg.autostart.clone(),
        legacy_plugin_name: cfg
            .autostart
            .migrate_from_plugin_entry
            .then(|| app.package_info().name.clone()),
    };
    if cfg.autostart.migrate_from_plugin_entry {
        let legacy = app.package_info().name.clone();
        match autostart::migrate_plugin_entry(&autostart_spec, &legacy) {
            Ok(_) => {}
            // A failed migration must not stop startup: the old entry stays until the next launch.
            Err(e) => eprintln!(
                "rightkit-tauri-shell: could not migrate the tauri-plugin-autostart login entry: {e}"
            ),
        }
    }
    // A lifecycle-only host may move its own entry; two writers would leave two entries.
    if !cfg.lifecycle_only {
        // Off the start: on Windows it asks `reg`.
        let login_entry = autostart_spec.clone();
        std::thread::spawn(move || {
            if let Err(e) = autostart::add_missing_args(&login_entry) {
                eprintln!("rightkit-tauri-shell: the login entry still lacks its arguments: {e}");
            }
        });
    }
    if cfg.autostart.macos_backend == autostart::MacosBackend::ServiceManagement {
        // Move the shell's own LaunchAgent plist to SMAppService (macOS 13+ in a bundle; a no-op elsewhere).
        if let Err(e) = autostart::migrate_launch_agent(&autostart_spec) {
            eprintln!("rightkit-tauri-shell: could not move the LaunchAgent login item to SMAppService: {e}");
        }
    }
    // Window surfaces (see `surface`): declared once, selected by the renderer.
    let surface_registry = surface::SurfaceRegistry::new();
    for spec in &cfg.surfaces {
        surface_registry
            .register(spec.clone())
            .map_err(|e| -> Box<dyn std::error::Error> { Box::new(e) })?;
    }
    if let Some((_, Some(default))) = &cfg.surface_fallback {
        if surface_registry.get(default).is_none() {
            return Err(format!(
                "rightkit-tauri-shell: surface_fallback names the undeclared surface {default:?}"
            )
            .into());
        }
    }
    app.manage(surface_registry);
    // The preview schemes: a webview showing one of them is untrusted content (see `caller_gate`).
    #[cfg(feature = "viewer")]
    app.manage(preview::PreviewOrigins::new(
        cfg.previews.iter().map(|(scheme, _)| scheme.clone()),
    ));
    app.manage(ShellState {
        main_thread_id: std::thread::current().id(),
        app_id: cfg.app_id.clone(),
        app_name: cfg.app_name.clone(),
        main_label: cfg.main_label.clone(),
        nav,
        opener,
        capture_allowed: cfg.capture_allowed.clone(),
        frameless: cfg.frameless && cfg.modules.contains(Module::Frameless),
        webview_data_directory: cfg.webview_data_directory.clone(),
        close_to_tray: cfg.close_to_tray,
        destroy_on_close: cfg.destroy_on_close
            || cfg.webview_lifecycle == WebviewLifecycle::DestroyOnHide,
        destroy_on_hide: cfg.webview_lifecycle == WebviewLifecycle::DestroyOnHide,
        quit_through_close: cfg.quit_through_close,
        quit_close_sent: AtomicBool::new(false),
        quit_when_closed: AtomicBool::new(false),
        hide_to_background: cfg.hide_to_background,
        on_visibility: cfg.on_visibility.clone(),
        close_hook: cfg.close_hook.clone(),
        new_window_router: cfg.new_window_router.clone(),
        protocol_consent: cfg.protocol_consent.clone(),
        close_approved: Mutex::new(Vec::new()),
        modal_children: Mutex::new(HashMap::new()),
        payloads: Mutex::new(HashMap::new()),
        activation: lifecycle::ActivationTracker::starting(cfg.start_accessory),
        show_policy,
        quit: Arc::new(quit::QuitGate::new(cfg.quit_drain)),
        windows: Arc::new(window_state::WindowStateStore::new(state_dir)),
        deep: Default::default(),
        schemes: cfg.schemes.clone(),
        frontend_ready: AtomicBool::new(false),
        exiting: AtomicBool::new(false),
        traffic: Default::default(),
        autostart: autostart_spec,
        menu_items: Mutex::new(HashMap::new()),
        menu_checks: Mutex::new(HashMap::new()),
        menu_rows: Mutex::new(Vec::new()),
        tray: tray_runtime,
        on_menu: cfg.on_menu.clone(),
        file_drop: cfg.file_drop.clone(),
        #[cfg(feature = "engine")]
        engine: engine.clone(),
        hosted: Mutex::new(None),
        single_instance: Mutex::new(single),
        broker: Arc::new(PathBroker::with_app_name(&cfg.app_name)),
        notifications: notify::NotificationState::new(),
        presence,
        idle: cfg.idle_after.map(|d| {
            // `webview_idle(d)` replaces only the timeout; a provider set on the options is kept.
            let mut options = cfg.idle_options.unwrap_or_default();
            options.suspend_after = d;
            idle::IdleHost::new(d)
                .with_options(options)
                .with_on_error(cfg.idle_on_error.clone())
                .with_on_transition(cfg.idle_on_transition.clone())
        }),
        recovery,
        cache_repair: Mutex::new(cache_repair),
        #[cfg(feature = "viewer")]
        stream_scheme: stream_schemes.first().cloned(),
        #[cfg(feature = "viewer")]
        stream_schemes,
        #[cfg(feature = "viewer")]
        site_scheme,
        #[cfg(feature = "viewer")]
        site_policy: cfg
            .site
            .as_ref()
            .map(|(_, p)| p.clone())
            .unwrap_or_default(),
        modules: cfg.modules,
        clipboard: cfg.clipboard,
        clipboard_options: cfg.clipboard_options,
        clipboard_dir: clipboard::clipboard_temp_dir(&cfg.app_id),
    });

    // 3. Native menu.
    if let Some(spec) = &cfg.menu {
        let built = menu::build(
            app,
            &MenuSpec {
                app_name: cfg.app_name.clone(),
                ..spec.clone()
            },
        )?;
        let state = app.state::<ShellState>();
        *state.menu_rows.lock().unwrap_or_else(|e| e.into_inner()) = menu::describe(&built.menu);
        *state.menu_items.lock().unwrap_or_else(|e| e.into_inner()) = built.items;
        *state.menu_checks.lock().unwrap_or_else(|e| e.into_inner()) = built.checks;
        app.set_menu(built.menu)?;
        app.on_menu_event(|app, event| lifecycle::on_menu_event(app, event.id().as_ref()));
    }

    // 4. Tray.
    if let Some(spec) = &cfg.tray {
        let icon = tray::install(app, spec, &cfg.main_label)?;
        let state = app.state::<ShellState>();
        if let Some(rt) = &state.tray {
            *rt.icon.lock().unwrap_or_else(|e| e.into_inner()) = Some(icon);
        }
    }

    // 5. Engine, off the UI thread.
    #[cfg(feature = "engine")]
    if let Some(engine) = engine {
        let handle = app.clone();
        let lifecycle_events = engine.subscribe_lifecycle();
        let supervised = lifecycle_events.is_some();
        if let Some(events) = lifecycle_events {
            let handle = app.clone();
            let host = Arc::downgrade(&engine);
            std::thread::Builder::new()
                .name("rk-shell-engine-events".into())
                .spawn(move || {
                    use tauri::Emitter;
                    loop {
                        let Some(host) = host.upgrade() else { break };
                        if host.is_shutting_down() {
                            break;
                        }
                        match events.recv_timeout(std::time::Duration::from_millis(250)) {
                            Ok(event) => {
                                let _ = handle.emit(
                                    EVENT_ENGINE,
                                    serde_json::json!({
                                        "call": "$lifecycle",
                                        "event": webview_lifecycle_state(host.lifecycle()),
                                        "supervisor": webview_lifecycle_event(event)
                                    }),
                                );
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                })?;
        }
        if let Some(events) = engine.subscribe_events() {
            let handle = app.clone();
            let host = Arc::downgrade(&engine);
            std::thread::Builder::new()
                .name("rk-shell-engine-unsolicited".into())
                .spawn(move || {
                    use tauri::Emitter;
                    loop {
                        let Some(host) = host.upgrade() else { break };
                        if host.is_shutting_down() {
                            break;
                        }
                        match events.recv_timeout(std::time::Duration::from_millis(250)) {
                            Ok(frame) => {
                                let _ = handle.emit(
                                    EVENT_ENGINE,
                                    engine::EngineEvent {
                                        call: "$unsolicited".into(),
                                        id: None,
                                        tag: None,
                                        event: frame["event"].clone(),
                                    },
                                );
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                })?;
        }
        // With a `PresencePolicy` this is the thread that stops an engine nobody uses; otherwise it
        // does nothing. Windows and sessions hold the engine through `EngineHost::hold`.
        engine.start_idle_monitor();
        std::thread::Builder::new()
            .name("rk-shell-engine".into())
            .spawn(move || {
                use tauri::Emitter;
                let payload = match engine.start() {
                    Ok(hello) => serde_json::json!({"state": "ready", "hello": hello}),
                    Err(e) => {
                        serde_json::json!({"state": "error", "code": e.code, "message": e.message})
                    }
                };
                let payload = webview_lifecycle_state(payload);
                engine.set_lifecycle(payload.clone());
                if !supervised {
                    let _ = handle.emit(
                        EVENT_ENGINE,
                        serde_json::json!({"call": "$lifecycle", "event": payload}),
                    );
                }
            })?;
    }

    // 6. Watchdog.
    if cfg.modules.contains(Module::Watchdog) {
        if let Some(w) = cfg.watchdog.clone() {
            watchdog::install(app.clone(), w);
        }
    }

    // 7. First-ready surface fallback (bounded, cancellable, guarded).
    if let Some((wait, default)) = cfg.surface_fallback.clone() {
        surface::arm_fallback(app, cfg.main_label.clone(), wait, default);
    }

    // 8 (queue only). Links and file paths on the launch argv wait for the frontend.
    open_paths::install(app);
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let state = app.state::<ShellState>();
    state
        .deep
        .push_all(argv.iter().map(String::as_str), &state.schemes);
    notify::set_default_app_id(&app.config().identifier);
    open_url::deliver(&argv);
    // Answered at `RunEvent::Ready` (see `lifecycle::run_event`): Tauri creates the configured windows
    // only after plugin setup.
    app.manage(lifecycle::ParkedLaunches {
        park: parked,
        custom: cfg.on_second_instance.clone(),
        decider: cfg.on_second_instance_reveal.clone(),
    });
    Ok(())
}

/// Build the `invoke_handler` with the shell commands plus the app's own.
/// `rightkit_tauri_shell::handler![my_command, other]`.
///
/// Feature `host-services` adds the `rightkit_settings_*` and `rightkit_secrets_*` commands, feature
/// `license` the five `rightkit_license_*` commands, feature `pro-bridge` the five `pro_bridge_*` commands, feature `logs` the `rightkit_logs_*` commands
/// and feature `crash` the renderer error sink `rightkit_crash_window_error` (with or without
/// `host-services`), so an app lists none of them. Every one of them
/// refuses a caller the installed `host::HostCallerPolicy` does not trust (the shell-wide app
/// caller gate when no host services are installed, for the log commands), and answers
/// `permission_denied` or `unsupported` until the app installs the service it needs.
///
/// `relaunch::rightkit_relaunch_for_update` (the PID-ordered restart after an update) is always listed and
/// answers `unsupported` until the app calls `relaunch::install`.
#[macro_export]
macro_rules! handler {
    ($($app_cmd:path),* $(,)?) => {
        $crate::__rk_handler_viewer![
            $crate::commands::rk_shell_open_external,
            $crate::commands::rk_shell_ready,
            $crate::commands::rk_shell_status,
            $crate::commands::rk_shell_window,
            $crate::commands::rk_shell_set_fullscreen,
            $crate::commands::rk_shell_force_close,
            $crate::commands::rk_shell_take_payload,
            $crate::commands::rk_shell_pick_file,
            $crate::commands::rk_shell_pick_folder,
            $crate::commands::rk_shell_open_window,
            $crate::commands::rk_shell_set_tray,
            $crate::commands::rk_shell_set_menu_item_enabled,
            $crate::commands::rk_shell_autostart,
            $crate::commands::rk_shell_open_login_items_settings,
            $crate::commands::rk_shell_clipboard_read,
            $crate::commands::rk_shell_clipboard_write,
            $crate::commands::clipboard_copy_secret,
            $crate::commands::clipboard_clear_secret,
            $crate::commands::rk_shell_engine_call,
            $crate::commands::rk_shell_engine_call_tagged,
            $crate::commands::rk_shell_engine_status,
            $crate::commands::rk_shell_traffic_lights,
            $crate::commands::rk_shell_quit,
            $crate::commands::rk_shell_finish_quit,
            $crate::commands::rk_shell_capabilities,
            $crate::commands::rk_shell_set_theme,
            $crate::commands::rk_shell_notify,
            $crate::commands::rk_shell_notify_status,
            $crate::commands::rk_shell_notify_clear,
            $crate::commands::rk_shell_badge,
            $crate::commands::rk_shell_set_dnd,
            $crate::commands::rk_shell_presence,
            $crate::commands::rk_shell_presence_prefs,
            $crate::commands::rk_shell_presence_probe,
            $crate::commands::rk_shell_presence_evaluate,
            $crate::commands::rk_shell_idle_status,
            $crate::commands::rk_shell_idle_note,
            $crate::commands::rk_shell_path_require,
            $crate::commands::rk_shell_reveal,
            $crate::commands::rk_shell_path_revoke,
            $crate::commands::rk_shell_path_grant_recent,
            $crate::commands::rk_shell_path_regrant_saved,
            $crate::commands::rk_shell_recovery_save,
            $crate::commands::rk_shell_recovery_load,
            $crate::commands::rk_shell_recovery_clear,
            $crate::commands::rk_shell_clipboard_item,
            $crate::commands::rk_shell_set_menu_item_checked,
            $crate::commands::rk_shell_set_menu_state,
            $crate::surface::rk_shell_set_surface,
            $crate::open_paths::rk_shell_open_paths_ready,
            $crate::associations::rk_shell_associations_status,
            $crate::associations::rk_shell_associations_set,
            $crate::associations::rk_shell_open_default_apps,
            $crate::relaunch::rightkit_relaunch_for_update
            $(, $app_cmd)*
        ]
    };
}

// These macros let `handler!` add a feature's commands without the app enabling that
// feature: a `cfg` inside `handler!` itself would be evaluated in the APP crate, so each feature
// gets a pair of macros whose `cfg` is evaluated here.

/// Prepends the viewer commands: stream and site grants, print, preview documents (feature `viewer`).
/// The preview document commands exist only with `host-services`.
#[doc(hidden)]
#[macro_export]
#[cfg(all(feature = "viewer", feature = "host-services"))]
macro_rules! __rk_handler_viewer {
    ($($cmd:tt)*) => {
        $crate::__rk_handler_host![
            $crate::commands::rk_shell_stream_grant,
            $crate::commands::rk_shell_site_grant,
            $crate::commands::rk_shell_site_revoke,
            $crate::print::rk_shell_print,
            $crate::preview::rightkit_preview_register,
            $crate::preview::rightkit_preview_revoke,
            $crate::preview::rightkit_preview_revoke_all,
            $($cmd)*
        ]
    };
}

/// Prepends the viewer commands that need no host services (feature `viewer` without `host-services`).
#[doc(hidden)]
#[macro_export]
#[cfg(all(feature = "viewer", not(feature = "host-services")))]
macro_rules! __rk_handler_viewer {
    ($($cmd:tt)*) => {
        $crate::__rk_handler_host![
            $crate::commands::rk_shell_stream_grant,
            $crate::commands::rk_shell_site_grant,
            $crate::commands::rk_shell_site_revoke,
            $crate::print::rk_shell_print,
            $($cmd)*
        ]
    };
}

/// Passes the list on unchanged (feature `viewer` off).
#[doc(hidden)]
#[macro_export]
#[cfg(not(feature = "viewer"))]
macro_rules! __rk_handler_viewer {
    ($($cmd:tt)*) => {
        $crate::__rk_handler_host![$($cmd)*]
    };
}

/// Prepends the settings and secrets commands (feature `host-services`).
#[doc(hidden)]
#[macro_export]
#[cfg(feature = "host-services")]
macro_rules! __rk_handler_host {
    ($($cmd:tt)*) => {
        $crate::__rk_handler_app_lock![
            $crate::host::settings::rightkit_settings_describe,
            $crate::host::settings::rightkit_settings_get,
            $crate::host::settings::rightkit_settings_patch,
            $crate::host::settings::rightkit_settings_reset,
            $crate::host::settings::rightkit_settings_subscribe,
            $crate::host::settings::rightkit_settings_unsubscribe,
            $crate::host::secrets::rightkit_secrets_presence,
            $crate::host::secrets::rightkit_secrets_set,
            $crate::host::secrets::rightkit_secrets_clear,
            $crate::host::legal::rightkit_legal_receipt_read,
            $crate::host::legal::rightkit_legal_receipt_create,
            $crate::host::legal::rightkit_legal_receipt_reset,
            $($cmd)*
        ]
    };
}

/// Passes the list on unchanged (feature `host-services` off).
#[doc(hidden)]
#[macro_export]
#[cfg(not(feature = "host-services"))]
macro_rules! __rk_handler_host {
    ($($cmd:tt)*) => {
        $crate::__rk_handler_update![$($cmd)*]
    };
}

#[doc(hidden)]
#[macro_export]
#[cfg(feature = "app-lock")]
macro_rules! __rk_handler_app_lock {
    ($($cmd:tt)*) => {
        $crate::__rk_handler_pro_bridge![
            $crate::host::app_lock::rightkit_app_lock_status,
            $crate::host::app_lock::rightkit_app_lock_lock,
            $crate::host::app_lock::rightkit_app_lock_begin_unlock,
            $crate::host::app_lock::rightkit_app_lock_complete_unlock,
            $crate::host::app_lock::rightkit_app_lock_cancel_unlock,
            $($cmd)*
        ]
    };
}
#[doc(hidden)]
#[macro_export]
#[cfg(not(feature = "app-lock"))]
macro_rules! __rk_handler_app_lock {
    ($($cmd:tt)*) => { $crate::__rk_handler_pro_bridge![$($cmd)*] };
}

/// Prepends the Pro bridge commands (feature `pro-bridge`).
#[doc(hidden)]
#[macro_export]
#[cfg(feature = "pro-bridge")]
macro_rules! __rk_handler_pro_bridge {
    ($($cmd:tt)*) => {
        $crate::__rk_handler_license![
            $crate::host::pro_bridge::pro_bridge_status,
            $crate::host::pro_bridge::pro_bridge_set_keychain_sync_enabled,
            $crate::host::pro_bridge::pro_bridge_set_pro_resolution_enabled,
            $crate::host::pro_bridge::pro_bridge_set_sync_enabled,
            $crate::host::pro_bridge::pro_bridge_suppress_consumption,
            $($cmd)*
        ]
    };
}

/// Passes the list on unchanged (feature `pro-bridge` off).
#[doc(hidden)]
#[macro_export]
#[cfg(not(feature = "pro-bridge"))]
macro_rules! __rk_handler_pro_bridge {
    ($($cmd:tt)*) => { $crate::__rk_handler_license![$($cmd)*] };
}

/// Prepends the licence commands (feature `license`).
#[doc(hidden)]
#[macro_export]
#[cfg(feature = "license")]
macro_rules! __rk_handler_license {
    ($($cmd:tt)*) => {
        $crate::__rk_handler_app_update![
            $crate::host::license::rightkit_license_status,
            $crate::host::license::rightkit_license_activate,
            $crate::host::license::rightkit_license_refresh,
            $crate::host::license::rightkit_license_deactivate,
            $crate::host::license::rightkit_license_request_trial,
            $crate::host::license::rightkit_license_link_request,
            $crate::host::license::rightkit_license_link_redeem,
            $crate::host::license::rightkit_license_retry_pending_releases,
            $crate::host::account::rightkit_account_status,
            $crate::host::account::rightkit_account_refresh,
            $crate::host::account::rightkit_account_request_sign_in,
            $crate::host::account::rightkit_account_complete_sign_in,
            $crate::host::account::rightkit_account_sign_out,
            $crate::host::account::rightkit_account_list_devices,
            $crate::host::account::rightkit_account_rename_device,
            $crate::host::account::rightkit_account_remove_device,
            $crate::host::account::rightkit_account_delete,
            $($cmd)*
        ]
    };
}

/// Passes the list on unchanged (feature `license` off).
#[doc(hidden)]
#[macro_export]
#[cfg(not(feature = "license"))]
macro_rules! __rk_handler_license {
    ($($cmd:tt)*) => {
        $crate::__rk_handler_app_update![$($cmd)*]
    };
}

/// Prepends the boot probation and fetch commands (feature `app-update`).
#[doc(hidden)]
#[macro_export]
#[cfg(feature = "app-update")]
macro_rules! __rk_handler_app_update {
    ($($cmd:tt)*) => {
        $crate::__rk_handler_update![
            $crate::host::app_update::rightkit_boot_status,
            $crate::host::app_update::rightkit_boot_stage,
            $crate::host::app_update::rightkit_boot_ok,
            $crate::host::app_update::rightkit_boot_begin,
            $crate::host::app_update::rightkit_app_update_fetch,
            $($cmd)*
        ]
    };
}

/// Passes the list on unchanged (feature `app-update` off).
#[doc(hidden)]
#[macro_export]
#[cfg(not(feature = "app-update"))]
macro_rules! __rk_handler_app_update {
    ($($cmd:tt)*) => { $crate::__rk_handler_update![$($cmd)*] };
}

/// Prepends the update commands (feature `update`).
#[doc(hidden)]
#[macro_export]
#[cfg(feature = "update")]
macro_rules! __rk_handler_update {
    ($($cmd:tt)*) => {
        $crate::__rk_handler_models![
            $crate::update::rightkit_update_check,
            $crate::update::rightkit_update_status,
            $crate::update::rightkit_update_release_status,
            $crate::update::rightkit_update_download,
            $crate::update::rightkit_update_install,
            $crate::update::rightkit_update_cancel,
            $crate::update::rightkit_update_relaunch,
            $crate::update::rightkit_update_set_busy,
            $($cmd)*
        ]
    };
}

/// Passes the list on unchanged (feature `update` off).
#[doc(hidden)]
#[macro_export]
#[cfg(not(feature = "update"))]
macro_rules! __rk_handler_update {
    ($($cmd:tt)*) => {
        $crate::__rk_handler_models![$($cmd)*]
    };
}

/// Prepends the renderer log commands (feature `logs`) and builds the handler.
#[doc(hidden)]
#[macro_export]
#[cfg(feature = "logs")]
macro_rules! __rk_handler_logs {
    ($($cmd:tt)*) => {
        ::tauri::generate_handler![
            $crate::logs_commands::rightkit_logs_write,
            $crate::logs_commands::rightkit_logs_collect,
            $crate::logs_commands::rightkit_logs_clear,
            $crate::logs_commands::rightkit_logs_tail,
            $crate::logs_commands::rightkit_logs_clear_named,
            $crate::logs_commands::rightkit_logs_reveal,
            $($cmd)*
        ]
    };
}

/// Builds the handler (feature `logs` off).
#[doc(hidden)]
#[macro_export]
#[cfg(not(feature = "logs"))]
macro_rules! __rk_handler_logs {
    ($($cmd:tt)*) => {
        ::tauri::generate_handler![$($cmd)*]
    };
}

/// Prepends model commands when the native models owner is enabled.
#[doc(hidden)]
#[macro_export]
#[cfg(feature = "models")]
macro_rules! __rk_handler_models {
    ($($cmd:tt)*) => {
        $crate::__rk_handler_crash![
            $crate::host::models::rightkit_models_list,
            $crate::host::models::rightkit_models_install,
            $crate::host::models::rightkit_models_cancel,
            $crate::host::models::rightkit_models_remove,
            $($cmd)*
        ]
    };
}
#[doc(hidden)]
#[macro_export]
#[cfg(not(feature = "models"))]
macro_rules! __rk_handler_models {
    ($($cmd:tt)*) => { $crate::__rk_handler_crash![$($cmd)*] };
}

/// Prepends the renderer crash sink (feature `crash`), not the watchdog's independent crash adapter.
#[doc(hidden)]
#[macro_export]
#[cfg(feature = "crash")]
macro_rules! __rk_handler_crash {
    ($($cmd:tt)*) => {
        $crate::__rk_handler_pdf![
            $crate::crash_commands::rightkit_crash_window_error,
            $($cmd)*
        ]
    };
}
#[doc(hidden)]
#[macro_export]
#[cfg(not(feature = "crash"))]
macro_rules! __rk_handler_crash {
    ($($cmd:tt)*) => { $crate::__rk_handler_pdf![$($cmd)*] };
}

/// Prepends native PDF owner commands behind the shell's caller/path authorization.
#[doc(hidden)]
#[macro_export]
#[cfg(feature = "pdf-host")]
macro_rules! __rk_handler_pdf {
    ($($cmd:tt)*) => {
        $crate::__rk_handler_logs![
            $crate::pdf_host::rightkit_pdf_open,
            $crate::pdf_host::rightkit_pdf_update,
            $crate::pdf_host::rightkit_pdf_state,
            $crate::pdf_host::rightkit_pdf_find,
            $crate::pdf_host::rightkit_pdf_print,
            $crate::pdf_host::rightkit_pdf_suspend,
            $crate::pdf_host::rightkit_pdf_close,
            $($cmd)*
        ]
    };
}
#[doc(hidden)]
#[macro_export]
#[cfg(not(feature = "pdf-host"))]
macro_rules! __rk_handler_pdf {
    ($($cmd:tt)*) => { $crate::__rk_handler_logs![$($cmd)*] };
}

#[cfg(all(test, feature = "engine"))]
mod webview_lifecycle_tests {
    #[test]
    fn a_failed_call_is_scrubbed_before_it_reaches_the_webview() {
        let raw = "GET https://h.example/o?sig=S1 by ada@example.com";
        let error = super::webview_call_error(crate::engine::EngineCallError {
            code: "failed".into(),
            message: raw.into(),
            origin: "engine",
            details: Some(serde_json::json!({"login_url": raw})),
        });
        assert!(
            !error.message.contains("S1") && !error.message.contains("ada@"),
            "{}",
            error.message
        );
        assert_eq!(error.details, Some(serde_json::json!({"login_url": raw})));
    }

    #[test]
    fn engine_text_is_scrubbed_before_it_reaches_the_webview() {
        let raw = "GET https://h.example/o?fields=a,b&sig=S1 by ada@example.com";
        let event = super::webview_lifecycle_event(crate::engine::LifecycleEvent {
            state: rightkit_job_queue::Lifecycle::Down,
            generation: 1,
            attempt: 1,
            restart_count_window: 0,
            last_exit_code: Some(1),
            last_exit_reason: Some(raw.into()),
            recovery_ms: None,
            stderr_tail: Some(raw.into()),
            restart_on_demand: false,
            message: raw.into(),
        });
        let state = super::webview_lifecycle_state(serde_json::json!({
            "message": raw,
            "last_error": raw,
            "hello": {"note": raw},
        }));
        let out = format!("{event:?} {state}");
        assert!(!out.contains("S1") && !out.contains("ada@"), "{out}");
        assert_eq!(cfg!(feature = "logs"), event.stderr_tail.is_some());
    }
}

#[cfg(test)]
mod platform_init_tests {
    #[test]
    fn platform_script_matches_the_platform_ui_snippet() {
        let script = super::platform_init_script().expect("desktop target");
        let name = if cfg!(target_os = "macos") {
            "macos"
        } else if cfg!(target_os = "windows") {
            "windows"
        } else {
            "linux"
        };
        assert_eq!(
            script,
            format!("window.__RIGHTKIT_PLATFORM__ = \"{name}\";")
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_owner_session_keeps_the_main_webview_whole() {
        let build = |owner| {
            super::Shell::builder("app")
                .owner_session(owner)
                .webview_lifecycle(super::WebviewLifecycle::DestroyOnHide)
                .webview_idle(std::time::Duration::from_secs(60))
                .on_visibility(|_, _| {})
                .build()
                .cfg
        };
        let owner = build(true);
        assert!(owner.webview_lifecycle == super::WebviewLifecycle::KeepAlive);
        assert!(owner.idle_after.is_none() && owner.idle_options.is_none());
        assert!(owner.on_visibility.is_none());
        let person = build(false);
        assert!(person.webview_lifecycle == super::WebviewLifecycle::DestroyOnHide);
        assert!(person.idle_after.is_some() && person.on_visibility.is_some());
    }

    use super::*;
    use tauri::plugin::Plugin;

    #[test]
    fn main_only_policy_guards_the_script_by_the_main_label() {
        let guard = "if (rkLabel ? rkLabel !== \"shell\" : !rkLocal) return;";
        let everywhere = Shell::builder("test-shell").main_label("shell").build();
        let script = everywhere.plugin().initialization_script_2().unwrap();
        assert!(!script.script.contains("rkLabel"));
        for scope in [HardeningScript::AllFrames, HardeningScript::TopFrameOnly] {
            let script = Shell::builder("test-shell")
                .main_label("shell")
                .hardening_script(scope)
                .webview_policy_main_only()
                .build()
                .plugin()
                .initialization_script_2()
                .unwrap()
                .script;
            // The guard returns from the hardening's own function, before the hardening.
            let (before, after) = script.split_once(guard).unwrap();
            assert!(before.contains("(function () {"));
            assert!(!before.contains("root.__rkShell"));
            assert!(after.contains("root.__rkShell"));
        }
    }

    #[test]
    fn main_only_policy_covers_the_main_webview_alone() {
        assert!(policy_covers(None, "svc-video"));
        assert!(policy_covers(Some("main"), "main"));
        for other in ["svc-video", "popup-0", "main-2", ""] {
            assert!(!policy_covers(Some("main"), other));
        }
    }

    #[test]
    fn full_plugin_preserves_all_frame_default_and_supports_top_frame_or_off() {
        let default = Shell::builder("test-shell").build().plugin();
        let script = default.initialization_script_2().unwrap();
        assert!(!script.for_main_frame_only);
        assert!(script.script.contains("root.__rkShell"));
        // The hardening is not behind a top-frame guard: it runs in child frames too.
        let (everywhere, _) = script
            .script
            .split_once("if (window.top === window.self) {")
            .unwrap();
        assert!(everywhere.contains("root.__rkShell"));
        assert!(!everywhere.contains("window.top !== window.self"));

        let top = Shell::builder("test-shell")
            .hardening_script(HardeningScript::TopFrameOnly)
            .build()
            .plugin();
        let script = top.initialization_script_2().unwrap();
        assert!(script.for_main_frame_only);
        // WebView2 injects into child frames too: return before any DOM hardening runs.
        assert!(script
            .script
            .starts_with("if (window.top !== window.self) { return; }"));
        assert!(script.script.contains("root.__rkShell"));

        let off = Shell::builder("test-shell")
            .hardening_script(HardeningScript::Off)
            .build()
            .plugin();
        // Other init scripts (titlebar, platform) may still be set; the DOM hardening must not be.
        assert!(off
            .initialization_script_2()
            .is_none_or(|s| !s.script.contains("root.__rkShell")));
    }

    #[test]
    fn every_hardening_scope_carries_each_script_once_and_the_hardening_first() {
        for scope in [
            HardeningScript::AllFrames,
            HardeningScript::TopFrameOnly,
            HardeningScript::Off,
        ] {
            let plugin = Shell::builder("test-shell")
                .hardening_script(scope)
                .build()
                .plugin();
            let script = plugin
                .initialization_script_2()
                .map(|script| script.script)
                .unwrap_or_default();
            let mut expected = Vec::new();
            if scope != HardeningScript::Off {
                expected.push("root.__rkShell = {".to_owned());
            }
            expected.extend(platform_init_script());
            if cfg!(target_os = "macos") {
                expected.push(include_str!("titlebar_zoom.js").to_owned());
            }
            let places: Vec<usize> = expected
                .iter()
                .map(|part| {
                    assert_eq!(
                        script.matches(part.as_str()).count(),
                        1,
                        "{scope:?}: {part}"
                    );
                    script.find(part.as_str()).unwrap()
                })
                .collect();
            assert!(places.is_sorted(), "{scope:?}: {places:?}");
            // Each script has an error guard of its own.
            assert_eq!(
                script.matches("try { (function () {").count(),
                expected.len()
            );
        }
    }
}

#[cfg(test)]
mod module_tests {
    use super::*;
    use tauri::plugin::Plugin;

    // ---------------------------------------------------------------------------------------------
    // Stream observer
    // ---------------------------------------------------------------------------------------------

    // ---------------------------------------------------------------------------------------------
    // Setup recovery
    // ---------------------------------------------------------------------------------------------

    // ---------------------------------------------------------------------------------------------
    // Modular install
    // ---------------------------------------------------------------------------------------------

    #[test]
    fn opting_out_js_hardening_drops_the_injected_script() {
        let full = ShellPlugin::builder()
            .shell(Shell::builder("test-modular").build())
            .build();
        assert!(full.initialization_script_2().is_some());

        let no_js = ShellPlugin::builder()
            .shell(Shell::builder("test-modular").build())
            .without(Module::JsHardening)
            .build();
        assert_eq!(no_js.name(), "rightkit-shell");
        // Other init scripts (titlebar, platform) may still be set; the DOM hardening must not be.
        assert!(no_js
            .initialization_script_2()
            .is_none_or(|s| !s.script.contains("root.__rkShell")));

        let state_only = ShellPlugin::builder()
            .shell(Shell::builder("test-modular").build())
            .install_state_only();
        assert_eq!(state_only.name(), "rightkit-shell");
        assert!(state_only
            .initialization_script_2()
            .is_none_or(|s| !s.script.contains("root.__rkShell")));
    }

    #[test]
    #[should_panic(expected = "needs .shell")]
    fn a_modular_install_without_a_shell_config_is_a_startup_error() {
        let _ = ShellPlugin::builder().build();
    }

    // ---------------------------------------------------------------------------------------------
    // The broker as a plain library type
    // ---------------------------------------------------------------------------------------------

    // ---------------------------------------------------------------------------------------------
    // Traffic lights without the shell plugin
    // ---------------------------------------------------------------------------------------------
}
