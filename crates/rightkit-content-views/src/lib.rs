//! Embedded content web views: remote pages shown as children of an app window.
//!
//! This is the only crate that touches Tauri's unstable multi-webview API, so an upstream
//! change is a one-crate fix. What it guarantees for every view it creates:
//!
//! - **No app capability.** Views and popups are labelled with prefixes no capability may name, and nothing here
//!   reads anything back from a page except its URL and title. Tauri still registers its own scripts (`isTauri`,
//!   `__TAURI_INTERNALS__`) in every view and popup.
//! - **A profile per slot.** On Windows a WebView2 user data folder per slot; on macOS 14+ a
//!   `WKWebsiteDataStore` per slot (derived 16-byte id). Destroying a view never signs anyone out.
//! - **Origin policy.** Every top-level navigation and every popup is checked by the caller's
//!   allow function. `Log` lets it through and reports it; `Enforce` blocks it. Windows asks before
//!   the main frame loads. macOS asks for every frame without saying which, so there a web page is
//!   judged when it takes over the main frame: its first request has been sent by then, and a refused
//!   one closes the view or popup and is reported. `about:` is exempt, a `blob:` page is judged by
//!   the origin that made it, and `data:` has no exemption.
//! - **Popups** (`window.open`, used by sign-in and payment pages) open as separate windows that
//!   inherit the opener's configuration and profile, are held to the same origin and download
//!   rules, are capped per view, and close with it. A popup's own popups are refused.
//! - **Downloads are denied**, and so are the camera, the microphone, notifications, location and
//!   the other device permissions (see `permission`).
//! - **DevTools are off.**
//! - **A left view can be frozen** ([`ContentViews::suspend`]), and shows the app's own colour, not white, until
//!   its page paints ([`ViewSpec::background`]).
//!
//! The caller serialises lifecycle calls. On Windows, creating a web view from a synchronous
//! Tauri command deadlocks, so callers create views from async commands.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tauri::utils::config::BackgroundThrottlingPolicy;
use tauri::webview::{
    DownloadEvent, NewWindowFeatures, NewWindowResponse, PageLoadEvent, PermissionKind,
    PermissionResponse, WebviewBuilder,
};
pub use tauri::window::Color;
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, Runtime, Theme, Webview, WebviewUrl,
    WebviewWindowBuilder, Window, WindowEvent,
};
pub use url::Url;

/// Best-effort pause request. Unconfirmed: players that use Web Audio or auto-advance may
/// ignore it. Destroying the view is the only guarantee that audio has stopped.
///
/// Until [`RELEASE_MEDIA`] runs, media that starts again (a media key, the next item of a playlist) is paused at once.
pub const PAUSE_MEDIA: &str = "(function(){var k='__rkMediaHeld';if(window[k]===undefined){\
document.addEventListener('play',function(e){if(window[k]){try{e.target.pause()}catch(x){}}},true);}\
window[k]=true;document.querySelectorAll('video,audio').forEach(function(m){try{m.pause()}catch(e){}});})();";
/// Lets a page that was paused play again. It stays paused until something starts it.
pub const RELEASE_MEDIA: &str = "if(window.__rkMediaHeld){window.__rkMediaHeld=false}";

/// Puts back the white a browser gives a page that declares no background and no dark scheme, whose dark text would
/// otherwise sit on the view's own colour. Changes nothing on any other page, and reads nothing back. It looks when the
/// document is parsed, and again when its stylesheets have loaded, taking its own white back first.
const PLAIN_PAGE_WHITE: &str = "(function(){var ours=false;\
function bare(e){var s=getComputedStyle(e);return s.backgroundColor==='rgba(0, 0, 0, 0)'&&s.backgroundImage==='none'}\
function apply(){var d=document.documentElement,b=document.body;if(!d)return;\
if(ours&&d.style.backgroundColor==='rgb(255, 255, 255)'){d.style.backgroundColor=''}ours=false;\
if(bare(d)&&(!b||bare(b))&&!/dark/.test(getComputedStyle(d).colorScheme)&&\
!document.querySelector('meta[name=color-scheme][content*=dark]')){d.style.backgroundColor='#fff';ours=true}}\
document.addEventListener('DOMContentLoaded',apply);window.addEventListener('load',apply);})();";

static POPUP_SEQ: AtomicU64 = AtomicU64::new(0);

/// What happens to a navigation the allow function refuses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginPolicy {
    /// Allow it and report it (`on_off_list`). For qualification, so a short list is not
    /// mistaken for a playback failure.
    Log,
    /// Block it and report it.
    Enforce,
}

/// Where a view keeps its cookies and storage.
#[derive(Clone, Debug)]
pub struct ProfileSlot {
    /// Windows: the WebView2 user data folder for this slot.
    pub data_dir: PathBuf,
    /// macOS 14+: the website data store identifier for this slot. Never change the derivation
    /// after first use, or the slot's sign-ins are lost.
    pub store_id: [u8; 16],
}

/// Called with the view key, the refused URL, and whether the view under that key was closed for it (macOS, where a
/// refused main page closes its view; a refused load, frame or popup leaves the view).
pub type OffListHook = Arc<dyn Fn(&str, &Url, bool) + Send + Sync>;
/// Called with the view key and the new document title.
pub type TitleHook = Arc<dyn Fn(&str, String) + Send + Sync>;

/// Called with a view key.
pub type KeyHook = Arc<dyn Fn(&str) + Send + Sync>;
/// Called with a view key and a boolean state (fullscreen or loading).
pub type FlagHook = Arc<dyn Fn(&str, bool) + Send + Sync>;

/// Default maximum time a `hide_until_loaded` view waits before revealing progressively.
pub const DEFAULT_PROGRESSIVE_REVEAL: Duration = Duration::from_millis(1800);

/// Callbacks a view reports through. `on_title` is called on the UI thread, so it must not wait for a lock; the others
/// are called from the async runtime.
#[derive(Clone)]
pub struct ViewHooks {
    /// A navigation or popup the allow function refused (host recorded, URL not stored).
    pub on_off_list: OffListHook,
    /// The document title changed.
    pub on_title: TitleHook,
    /// The engine would not freeze a parked view, and the later tries are used up: it is hidden, silent and paused,
    /// but its scripts still run.
    pub on_still_running: KeyHook,
    /// A view was closed because its page's process died while it was out of sight. The next `create` makes it anew.
    pub on_gone: KeyHook,
    /// An HTML5 fullscreen element inside the view entered (`true`) or exited (`false`) fullscreen (Windows WebView2).
    pub on_fullscreen: FlagHook,
    /// A non-`about:` document in the view started (`true`) or finished (`false`) loading.
    pub on_loading: FlagHook,
}

impl Default for ViewHooks {
    fn default() -> Self {
        Self {
            on_off_list: Arc::new(|_, _, _| {}),
            on_title: Arc::new(|_, _| {}),
            on_still_running: Arc::new(|_| {}),
            on_gone: Arc::new(|_| {}),
            on_fullscreen: Arc::new(|_, _| {}),
            on_loading: Arc::new(|_, _| {}),
        }
    }
}

/// Optional cold-open behaviour for [`ContentViews::create_with`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CreateOptions {
    /// Start the view at `about:blank`, strip host-injected scripts and IPC message handlers before
    /// navigating to `ViewSpec::url`, and strip popup windows synchronously as they open.
    pub strip_host_scripts: bool,
    /// Keep a newly created view hidden until its first non-`about:` page finishes loading (or
    /// `progressive_reveal` elapses), reporting progress via [`ViewHooks::on_loading`].
    pub hide_until_loaded: bool,
    /// Maximum wait before revealing a `hide_until_loaded` view progressively. Defaults to
    /// [`DEFAULT_PROGRESSIVE_REVEAL`] when `None`.
    pub progressive_reveal: Option<Duration>,
}

impl CreateOptions {
    /// Effective progressive reveal deadline for a `hide_until_loaded` view.
    pub fn effective_progressive_reveal(self) -> Duration {
        self.progressive_reveal
            .unwrap_or(DEFAULT_PROGRESSIVE_REVEAL)
    }
}

/// The colour under a page until it paints its own, for each scheme a page can be told (`prefers-color-scheme`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewBackground {
    pub light: Color,
    pub dark: Color,
}

impl ViewBackground {
    fn of(self, theme: Theme) -> Color {
        if theme == Theme::Dark {
            self.dark
        } else {
            self.light
        }
    }
}

/// One view to create.
pub struct ViewSpec {
    /// Caller's key for the view (a service id). The web view label is `prefix + key`.
    pub key: String,
    pub url: Url,
    pub profile: ProfileSlot,
    /// True when a URL may be loaded by this view.
    pub allow: Arc<dyn Fn(&Url) -> bool + Send + Sync>,
    pub policy: OriginPolicy,
    /// A truthful user agent override, when qualification showed the default is refused.
    pub user_agent: Option<String>,
    /// Title for popup windows.
    pub popup_title: String,
    /// What the view shows before its page has painted. `None` keeps the engine's white. Popups stay white.
    ///
    /// The one of the two follows the parent window's theme, which is what the page is told, not the colours the
    /// app draws its own shell in. On macOS the engine also stops drawing its own white, so the window behind
    /// shows through until the page paints, and this colour is what shows past the page's edges.
    pub background: Option<ViewBackground>,
}

/// Rectangle in the parent window's logical coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    /// Clamp to the window's inner size, with a minimum usable size.
    pub fn clamped(self, window_w: f64, window_h: f64) -> Rect {
        // `clamp` hands a NaN input straight back.
        let number = |v: f64| if v.is_nan() { 0.0 } else { v };
        let x = number(self.x).clamp(0.0, window_w.max(0.0));
        let y = number(self.y).clamp(0.0, window_h.max(0.0));
        Rect {
            x,
            y,
            width: number(self.width).clamp(1.0, (window_w - x).max(1.0)),
            height: number(self.height).clamp(1.0, (window_h - y).max(1.0)),
        }
    }
}

/// The window the views live in, how they are labelled and how many popups each may hold.
pub struct ViewsConfig {
    /// Label of the parent window.
    pub parent: String,
    /// A view's label is `prefix` + its key. No capability may match it.
    pub prefix: String,
    /// A popup window's label is `popup_prefix` + a number. No capability may match it.
    pub popup_prefix: String,
    /// Popup windows open at one time, per view.
    pub max_popups: usize,
}

/// Popup windows of each view, by key. `views` is never held across a call into Tauri: on Windows those pump
/// messages, and what runs then may take it again, or wait for a thread that wants it.
#[derive(Default)]
struct PopupTable {
    /// One popup is built at a time: the pump can bring a second request in the middle of the first.
    building: AtomicBool,
    views: Mutex<HashMap<String, ViewPopups>>,
}

#[derive(Default)]
struct ViewPopups {
    /// Times the key was closed. A popup built across a close belongs to no view.
    closes: u64,
    labels: Vec<String>,
}

impl PopupTable {
    fn views(&self) -> MutexGuard<'_, HashMap<String, ViewPopups>> {
        self.views.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Claim the build slot for a popup of `key`. None while another popup is being built.
    fn begin(&self, key: &str) -> Option<Build<'_>> {
        if self.building.swap(true, Ordering::Acquire) {
            return None;
        }
        let (closes, open) = self
            .views()
            .get(key)
            .map_or_else(Default::default, |v| (v.closes, v.labels.clone()));
        Some(Build {
            table: self,
            key: key.to_owned(),
            closes,
            open,
        })
    }

    /// Record that the view under `key` closed, and hand over its popups.
    fn close(&self, key: &str) -> Vec<String> {
        let mut views = self.views();
        let view = views.entry(key.to_owned()).or_default();
        view.closes += 1;
        std::mem::take(&mut view.labels)
    }
}

/// The build slot, held while one popup window is made. Dropping it frees the slot.
struct Build<'a> {
    table: &'a PopupTable,
    key: String,
    closes: u64,
    /// The view's popups when the slot was claimed.
    open: Vec<String>,
}

impl Build<'_> {
    /// Add the built popup to its view. False when the view was closed during the build.
    fn commit(mut self, label: String) -> bool {
        let mut views = self.table.views();
        let view = views.entry(self.key.clone()).or_default();
        if view.closes != self.closes {
            return false;
        }
        view.labels = std::mem::take(&mut self.open);
        view.labels.push(label);
        true
    }
}

impl Drop for Build<'_> {
    fn drop(&mut self) {
        self.table.building.store(false, Ordering::Release);
    }
}

type Popups = Arc<PopupTable>;

fn backgrounds(
    pairs: &Mutex<HashMap<String, ViewBackground>>,
) -> MutexGuard<'_, HashMap<String, ViewBackground>> {
    pairs.lock().unwrap_or_else(|p| p.into_inner())
}

/// How long after each refusal a parked view's freeze is asked for again.
const FREEZE_AGAIN: [Duration; 4] = [
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(30),
    Duration::from_secs(120),
];

/// What is known of views out of sight, by label.
#[derive(Default)]
struct Away {
    hidden: HashSet<String>,
    /// Views to be kept frozen, each with the turn it was parked in: an engine answer or a later try from an earlier
    /// turn is ignored.
    parked: HashMap<String, u64>,
    turns: u64,
    silenced: HashSet<String>,
    /// Views whose page process died.
    dead: HashSet<String>,
    /// Newly created views kept hidden until their first page loads (or the progressive deadline fires).
    cold_loading: HashSet<String>,
    /// Profile slot (`store_id`) of each open view, by label. Used to avoid `TrySuspend` freezing
    /// a shared WebView2 profile/site renderer while a sibling view in the same slot is visible.
    profiles: HashMap<String, [u8; 16]>,
    /// Parked views left running because a view of the same slot is visible: frozen when the last such view is
    /// hidden or closed.
    waiting: HashSet<String>,
}

impl Away {
    fn park(&mut self, label: &str) -> u64 {
        self.turns += 1;
        self.parked.insert(label.to_owned(), self.turns);
        self.turns
    }

    fn forget(&mut self, label: &str) {
        self.hidden.remove(label);
        self.parked.remove(label);
        self.silenced.remove(label);
        self.dead.remove(label);
        self.cold_loading.remove(label);
        self.profiles.remove(label);
        self.waiting.remove(label);
    }

    /// True when another non-hidden view shares this view's [`ProfileSlot`].
    fn has_visible_profile_sibling(&self, label: &str) -> bool {
        let Some(slot) = self.profiles.get(label) else {
            return false;
        };
        self.profiles.iter().any(|(other, other_slot)| {
            other != label && other_slot == slot && !self.hidden.contains(other)
        })
    }

    /// Labels of parked siblings sharing `slot` (excluding `label`), moved from `parked` to `waiting`
    /// while leaving them hidden, muted, and paused.
    fn take_parked_profile_siblings(&mut self, label: &str, slot: [u8; 16]) -> Vec<String> {
        let siblings: Vec<String> = self
            .profiles
            .iter()
            .filter(|(other, other_slot)| {
                other.as_str() != label
                    && **other_slot == slot
                    && self.parked.contains_key(other.as_str())
            })
            .map(|(other, _)| other.clone())
            .collect();
        for sibling in &siblings {
            self.parked.remove(sibling);
            self.waiting.insert(sibling.clone());
        }
        siblings
    }

    /// The waiting views of `slot` no visible view holds awake any more, each parked in a new turn.
    fn park_waiting(&mut self, slot: [u8; 16]) -> Vec<(String, u64)> {
        let ready: Vec<String> = self
            .waiting
            .iter()
            .filter(|label| {
                self.profiles.get(*label) == Some(&slot)
                    && self.hidden.contains(*label)
                    && !self.has_visible_profile_sibling(label)
            })
            .cloned()
            .collect();
        ready
            .into_iter()
            .map(|label| {
                self.waiting.remove(&label);
                let turn = self.park(&label);
                (label, turn)
            })
            .collect()
    }
}

/// The part of a set of views that engine callbacks and later tries reach after the call that started them returned.
struct Shared<R: Runtime> {
    app: AppHandle<R>,
    prefix: String,
    hooks: ViewHooks,
    popups: Popups,
    /// The colour pair of each view that has one, by label.
    backgrounds: Arc<Mutex<HashMap<String, ViewBackground>>>,
    away: Mutex<Away>,
}

impl<R: Runtime> Shared<R> {
    fn away(&self) -> MutexGuard<'_, Away> {
        self.away.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn label(&self, key: &str) -> String {
        format!("{}{}", self.prefix, key)
    }

    /// Drop what is known of a view that is gone, and freeze the parked siblings it kept awake.
    fn forget(self: &Arc<Self>, label: &str) {
        let slot = {
            let mut away = self.away();
            let slot = away.profiles.get(label).copied();
            away.forget(label);
            slot
        };
        if let Some(slot) = slot {
            self.freeze_waiting(slot);
        }
    }

    fn turn_of(&self, label: &str) -> Option<u64> {
        self.away().parked.get(label).copied()
    }

    /// Whether a popup opened from the view under `key` is open, `closing` being one on its way out.
    fn popup_open(&self, key: &str, closing: Option<&str>) -> bool {
        let labels = self
            .popups
            .views()
            .get(key)
            .map(|view| view.labels.clone())
            .unwrap_or_default();
        labels.iter().any(|label| {
            Some(label.as_str()) != closing && self.app.get_webview_window(label).is_some()
        })
    }

    /// Freeze the view under `key`, parked in `turn` and refused `tried` times. Not while it has a popup open (a
    /// sign-in half way): the popup's closing asks again. Nor while a sibling view in the same [`ProfileSlot`] is
    /// visible, so `TrySuspend` never stalls a shared Chromium site renderer or Service Worker: that view's hiding
    /// or closing asks again.
    fn freeze(self: &Arc<Self>, key: String, turn: u64, tried: usize, closing: Option<&str>) {
        let label = self.label(&key);
        if self.turn_of(&label) != Some(turn) || self.popup_open(&key, closing) {
            return;
        }
        {
            let mut away = self.away();
            if away.has_visible_profile_sibling(&label) {
                away.waiting.insert(label);
                return;
            }
        }
        let Some(wv) = self.app.get_webview(&label) else {
            return;
        };
        let (asked, told) = (Arc::clone(self), Arc::clone(self));
        let wanted = move || {
            let away = asked.away();
            away.parked.get(&label).copied() == Some(turn)
                && !away.has_visible_profile_sibling(&label)
        };
        let answer = move |frozen: bool| {
            if !frozen {
                told.refused(key, turn, tried);
            }
        };
        if let Err(e) = engine::freeze(&wv, wanted, answer) {
            eprintln!("freeze {}: {e}", wv.label());
        }
    }

    /// Thaw any parked sibling sharing `slot` before creating or showing `label` so a frozen
    /// sibling cannot stall the shared profile's renderer or Service Worker. Siblings stay hidden,
    /// muted, and paused.
    fn thaw_profile_siblings(&self, label: &str, slot: [u8; 16]) {
        let siblings = self.away().take_parked_profile_siblings(label, slot);
        for sibling in siblings {
            if let Some(wv) = self.app.get_webview(&sibling)
                && let Err(e) = engine::thaw(&wv)
            {
                eprintln!("thaw sibling {sibling}: {e}");
            }
        }
    }

    /// A view of `slot` was hidden or closed: freeze the parked siblings it kept awake.
    fn freeze_waiting(self: &Arc<Self>, slot: [u8; 16]) {
        let ready = self.away().park_waiting(slot);
        for (label, turn) in ready {
            if let Some(key) = label.strip_prefix(self.prefix.as_str()) {
                self.freeze(key.to_owned(), turn, 0, None);
            }
        }
    }

    /// The engine would not freeze a parked view: ask again later, and when the tries are used up, tell the host.
    fn refused(self: &Arc<Self>, key: String, turn: u64, tried: usize) {
        if self.turn_of(&self.label(&key)) != Some(turn) {
            return;
        }
        let shared = Arc::clone(self);
        match FREEZE_AGAIN.get(tried) {
            Some(&gap) => {
                std::thread::spawn(move || {
                    std::thread::sleep(gap);
                    shared.freeze(key, turn, tried + 1, None);
                });
            }
            None => {
                tauri::async_runtime::spawn(async move { (shared.hooks.on_still_running)(&key) });
            }
        }
    }

    /// The page process of the view `label` died. Out of sight, the view is closed and reported gone, so that it is
    /// made anew when next wanted. In sight it is left for the user to reload, and closed if it is hidden first.
    fn died(self: &Arc<Self>, label: &str) {
        let out_of_sight = {
            let mut away = self.away();
            away.dead.insert(label.to_owned());
            away.hidden.contains(label)
        };
        if out_of_sight {
            self.discard(label.to_owned());
        }
    }

    /// Close a dead view on its own turn, never from inside a web view callback.
    fn discard(self: &Arc<Self>, label: String) {
        let shared = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            // A view made anew under the label meanwhile is not dead.
            if !shared.away().dead.contains(&label) {
                return;
            }
            let Some(key) = label.strip_prefix(shared.prefix.as_str()) else {
                return;
            };
            match shared.close(key) {
                Ok(()) => (shared.hooks.on_gone)(key),
                Err(e) => eprintln!("close {label}: {e}"),
            }
        });
    }

    /// Reveal a `hide_until_loaded` view if it has not already been revealed or hidden by the host.
    fn reveal_cold(&self, label: &str) {
        let should_show = {
            let mut away = self.away();
            away.cold_loading.remove(label) && !away.hidden.contains(label)
        };
        if should_show && let Some(wv) = self.app.get_webview(label) {
            if let Err(e) = wv.show() {
                eprintln!("show {label}: {e}");
            }
            if let Err(e) = wv.set_focus() {
                eprintln!("focus {label}: {e}");
            }
        }
    }

    fn close(self: &Arc<Self>, key: &str) -> Result<(), String> {
        let label = self.label(key);
        // The view goes first: a popup being built meanwhile is then either refused or in the list taken next.
        let view_closed = self
            .app
            .get_webview(&label)
            .map_or(Ok(()), |wv| wv.close().map_err(|e| e.to_string()));
        backgrounds(&self.backgrounds).remove(&label);
        if view_closed.is_ok() {
            self.forget(&label);
        }
        let popups = self.popups.close(key);
        // Every popup is asked to close; the view's failure is reported before the first of theirs.
        let mut popup_error = None;
        for label in popups {
            if let Some(w) = self.app.get_webview_window(&label)
                && let Err(e) = w.close()
            {
                popup_error.get_or_insert_with(|| format!("popup {label}: {e}"));
            }
        }
        view_closed.and(popup_error.map_or(Ok(()), Err))
    }
}

/// The embedded views of one parent window.
pub struct ContentViews<R: Runtime> {
    app: AppHandle<R>,
    config: ViewsConfig,
    hooks: ViewHooks,
    popups: Popups,
    /// Labels asked to stay paused. A page that finishes loading while its label is here is paused too.
    held: Arc<Mutex<HashSet<String>>>,
    /// Whether the parent window's theme changes are being listened to.
    following_theme: AtomicBool,
    shared: Arc<Shared<R>>,
    /// Popup windows are built hidden and unfocused: see [`ContentViews::popups_hidden`].
    popups_hidden: bool,
}

fn held(set: &Mutex<HashSet<String>>) -> MutexGuard<'_, HashSet<String>> {
    set.lock().unwrap_or_else(|p| p.into_inner())
}

impl<R: Runtime> ContentViews<R> {
    pub fn new(app: AppHandle<R>, config: ViewsConfig, hooks: ViewHooks) -> Self {
        let popups = Popups::default();
        let shared = Arc::new(Shared {
            app: app.clone(),
            prefix: config.prefix.clone(),
            hooks: hooks.clone(),
            popups: popups.clone(),
            backgrounds: Arc::default(),
            away: Mutex::default(),
        });
        Self {
            app,
            config,
            hooks,
            popups,
            held: Arc::default(),
            following_theme: AtomicBool::new(false),
            shared,
            popups_hidden: false,
        }
    }

    /// Build popup windows hidden and unfocused, for a hidden test run, where a popup must not come to the front. Off by
    /// default: a person has to see a sign-in popup.
    pub fn popups_hidden(mut self, hidden: bool) -> Self {
        self.popups_hidden = hidden;
        self
    }

    pub fn label(&self, key: &str) -> String {
        format!("{}{}", self.config.prefix, key)
    }

    /// The caller's key for a label this set created, if it is one.
    pub fn key_of<'a>(&self, label: &'a str) -> Option<&'a str> {
        label.strip_prefix(self.config.prefix.as_str())
    }

    fn parent(&self) -> Result<Window<R>, String> {
        self.app
            .get_window(&self.config.parent)
            .ok_or_else(|| format!("window {} is missing", self.config.parent))
    }

    fn view(&self, key: &str) -> Option<Webview<R>> {
        self.app.get_webview(&self.label(key))
    }

    pub fn exists(&self, key: &str) -> bool {
        self.view(key).is_some()
    }

    /// Create the view inside `rect` and show it focused.
    pub fn create(&self, spec: ViewSpec, rect: Rect) -> Result<(), String> {
        self.create_with(spec, rect, CreateOptions::default())
    }

    /// Create the view inside `rect` with optional cold-open script stripping and deferred reveal.
    pub fn create_with(
        &self,
        spec: ViewSpec,
        rect: Rect,
        opts: CreateOptions,
    ) -> Result<(), String> {
        let window = self.parent()?;
        let label = self.label(&spec.key);
        let key = spec.key.clone();
        let background = spec.background;
        let profile_slot = spec.profile.store_id;
        let target_url = spec.url.clone();
        let mut builder = self.builder(spec, label.clone(), opts.strip_host_scripts);
        if let Some(pair) = background {
            let theme = window.theme().map_err(|e| e.to_string())?;
            builder = builder.background_color(pair.of(theme));
        }
        // Nothing known of an earlier view under this label applies to the new one.
        {
            let mut away = self.shared.away();
            away.forget(&label);
            away.profiles.insert(label.clone(), profile_slot);
            if opts.hide_until_loaded {
                away.cold_loading.insert(label.clone());
            }
        }
        self.shared.thaw_profile_siblings(&label, profile_slot);
        let webview = window
            .add_child(
                builder,
                LogicalPosition::new(rect.x, rect.y),
                LogicalSize::new(rect.width, rect.height),
            )
            .map_err(|e| {
                // A view that never opened must not count as a visible one.
                self.shared.forget(&label);
                e.to_string()
            })?;
        if opts.hide_until_loaded {
            if let Err(e) = webview.hide() {
                eprintln!("hide {label}: {e}");
            }
            let loading_hook = self.hooks.on_loading.clone();
            let loading_key = key.clone();
            tauri::async_runtime::spawn(async move { loading_hook(&loading_key, true) });
            let shared_reveal = Arc::clone(&self.shared);
            let label_reveal = label.clone();
            let delay = opts.effective_progressive_reveal();
            std::thread::spawn(move || {
                std::thread::sleep(delay);
                shared_reveal.reveal_cold(&label_reveal);
            });
        }
        let (shared, watched) = (Arc::clone(&self.shared), label.clone());
        if let Err(e) = engine::watch(&webview, move || shared.died(&watched)) {
            eprintln!("watch {label}: {e}");
        }
        let fs_hook = self.hooks.on_fullscreen.clone();
        let fs_key = key.clone();
        if let Err(e) = engine::watch_fullscreen(&webview, move |full| {
            let hook = fs_hook.clone();
            let key = fs_key.clone();
            tauri::async_runtime::spawn(async move { hook(&key, full) });
        }) {
            eprintln!("watch fullscreen {label}: {e}");
        }
        if opts.strip_host_scripts {
            let nav_view = webview.clone();
            let fallback_view = webview.clone();
            let fallback_url = target_url.clone();
            let keep = background.is_some().then_some(PLAIN_PAGE_WHITE);
            let started = engine::strip_host_scripts(&webview, keep, move |outcome| {
                if let Err(e) = outcome {
                    eprintln!("strip host scripts: {e}");
                }
                // Spawn off `with_webview` so `navigate` never re-enters a synchronous macOS main-thread lock.
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = nav_view.navigate(target_url) {
                        eprintln!("navigate clean view: {e}");
                    }
                });
            });
            if let Err(e) = started {
                eprintln!("strip host scripts {label}: {e}");
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = fallback_view.navigate(fallback_url) {
                        eprintln!("navigate fallback view: {e}");
                    }
                });
            }
        }
        match background {
            Some(pair) => {
                backgrounds(&self.shared.backgrounds).insert(label, pair);
                self.follow_theme(&window);
            }
            None => {
                backgrounds(&self.shared.backgrounds).remove(&label);
            }
        }
        Ok(())
    }

    /// Repaints every view's base colour when the parent window's theme changes, parked views included.
    fn follow_theme(&self, window: &Window<R>) {
        if self.following_theme.swap(true, Ordering::SeqCst) {
            return;
        }
        let (app, pairs) = (self.app.clone(), Arc::clone(&self.shared.backgrounds));
        window.on_window_event(move |event| {
            let WindowEvent::ThemeChanged(theme) = event else {
                return;
            };
            // Not held across a call into Tauri (see `PopupTable`).
            let views: Vec<_> = backgrounds(&pairs)
                .iter()
                .map(|(label, pair)| (label.clone(), *pair))
                .collect();
            for (label, pair) in views {
                if let Some(wv) = app.get_webview(&label)
                    && let Err(e) = wv.set_background_color(Some(pair.of(*theme)))
                {
                    eprintln!("background of {label}: {e}");
                }
            }
        });
    }

    fn builder(
        &self,
        spec: ViewSpec,
        label: String,
        strip_host_scripts: bool,
    ) -> WebviewBuilder<R> {
        let hooks_title = self.hooks.clone();
        let hooks_loading = self.hooks.clone();
        let key_title = spec.key.clone();
        let key_loading = spec.key.clone();
        let guard = Arc::new(Guard {
            app: self.app.clone(),
            key: spec.key,
            view_label: label.clone(),
            allow: spec.allow,
            policy: spec.policy,
            on_off_list: self.hooks.on_off_list.clone(),
            popups: self.popups.clone(),
            popup_prefix: self.config.popup_prefix.clone(),
            max_popups: self.config.max_popups,
            popup_title: spec.popup_title,
            popups_hidden: self.popups_hidden,
            strip_host_scripts,
            shared: Arc::clone(&self.shared),
        });
        let guard_popup = guard.clone();
        let guard_page = guard.clone();
        let closing = AtomicBool::new(false);
        let held_labels = Arc::clone(&self.held);
        held(&held_labels).remove(&label);
        let shared = Arc::clone(&self.shared);

        let initial_url = if strip_host_scripts {
            Url::parse("about:blank").unwrap_or(spec.url)
        } else {
            spec.url
        };
        let mut builder = WebviewBuilder::new(label, WebviewUrl::External(initial_url))
            .devtools(false)
            .focused(true)
            // macOS 14 and later; a view out of the window is suspended.
            .background_throttling(BackgroundThrottlingPolicy::Suspend)
            .on_permission_request(|_wv, kind| permission(kind))
            .on_navigation(move |url| guard.before_load(url))
            .on_page_load(move |wv, page| {
                let tracked = is_page_load_tracked(page.url());
                if page.event() != PageLoadEvent::Started {
                    if tracked {
                        let hook = hooks_loading.on_loading.clone();
                        let key = key_loading.clone();
                        tauri::async_runtime::spawn(async move { hook(&key, false) });
                        shared.reveal_cold(wv.label());
                    }
                    if held(&held_labels).contains(wv.label()) && wv.eval(PAUSE_MEDIA).is_err() {
                        // A page that cannot be paused must not play unseen.
                        close_later(&guard_page.app, guard_page.view_label.clone());
                    }
                    return;
                }
                if tracked {
                    let hook = hooks_loading.on_loading.clone();
                    let key = key_loading.clone();
                    tauri::async_runtime::spawn(async move { hook(&key, true) });
                }
                // A page that loads has a process again.
                shared.away().dead.remove(wv.label());
                guard_page.committed(page.url(), &guard_page.view_label, &closing);
            })
            .on_new_window(move |url, features| guard_popup.new_window(url, features))
            .on_document_title_changed(move |_wv, title| {
                (hooks_title.on_title)(&key_title, title);
            })
            .on_download(|_wv, event| allows_download(&event));

        #[cfg(windows)]
        {
            builder = builder.data_directory(spec.profile.data_dir.clone());
        }
        #[cfg(target_os = "macos")]
        {
            builder = builder.profile_identifier(spec.profile.store_id);
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            builder = builder.data_directory(spec.profile.data_dir.clone());
        }
        if let Some(ua) = spec.user_agent.as_deref() {
            builder = builder.user_agent(ua);
        }
        if spec.background.is_some() && !strip_host_scripts {
            builder = builder.initialization_script(PLAIN_PAGE_WHITE);
        }
        builder
    }

    /// Show an existing view in `rect`, navigating first when `url` is given.
    pub fn show(&self, key: &str, rect: Rect, url: Option<&Url>) -> Result<(), String> {
        let wv = self.view(key).ok_or_else(|| format!("{key} is not open"))?;
        wv.set_position(LogicalPosition::new(rect.x, rect.y))
            .map_err(|e| e.to_string())?;
        wv.set_size(LogicalSize::new(rect.width, rect.height))
            .map_err(|e| e.to_string())?;
        let (silenced, profile_slot) = {
            let away = self.shared.away();
            (
                away.silenced.contains(wv.label()),
                away.profiles.get(wv.label()).copied(),
            )
        };
        if let Some(slot) = profile_slot {
            self.shared.thaw_profile_siblings(wv.label(), slot);
        }
        engine::thaw(&wv)?;
        if silenced {
            engine::silence(&wv, false)?;
        }
        // Only now: after a failed thaw or unmute the view is still parked, and the next `show` tries again.
        {
            let mut away = self.shared.away();
            away.hidden.remove(wv.label());
            away.parked.remove(wv.label());
            away.waiting.remove(wv.label());
            away.silenced.remove(wv.label());
        }
        let pair = backgrounds(&self.shared.backgrounds)
            .get(wv.label())
            .copied();
        if let Some(pair) = pair {
            let theme = self.parent()?.theme().map_err(|e| e.to_string())?;
            wv.set_background_color(Some(pair.of(theme)))
                .map_err(|e| e.to_string())?;
        }
        held(&self.held).remove(wv.label());
        wv.eval(RELEASE_MEDIA).map_err(|e| e.to_string())?;
        if let Some(u) = url {
            wv.navigate(u.clone()).map_err(|e| e.to_string())?;
        }
        wv.show().map_err(|e| e.to_string())?;
        wv.set_focus().map_err(|e| e.to_string())
    }

    pub fn set_rect(&self, key: &str, rect: Rect) -> Result<(), String> {
        let wv = self.view(key).ok_or_else(|| format!("{key} is not open"))?;
        wv.set_position(LogicalPosition::new(rect.x, rect.y))
            .map_err(|e| e.to_string())?;
        wv.set_size(LogicalSize::new(rect.width, rect.height))
            .map_err(|e| e.to_string())
    }

    pub fn hide(&self, key: &str) -> Result<(), String> {
        let wv = self.view(key).ok_or_else(|| format!("{key} is not open"))?;
        wv.hide().map_err(|e| e.to_string())?;
        let (dead, profile_slot) = {
            let mut away = self.shared.away();
            away.hidden.insert(wv.label().to_owned());
            (
                away.dead.contains(wv.label()),
                away.profiles.get(wv.label()).copied(),
            )
        };
        if let Some(slot) = profile_slot {
            self.shared.freeze_waiting(slot);
        }
        if dead {
            self.shared.discard(wv.label().to_owned());
        }
        Ok(())
    }

    /// The fixed pause request, in force until the view is shown again. Nothing is read back.
    pub fn request_pause(&self, key: &str) -> Result<(), String> {
        let wv = self.view(key).ok_or_else(|| format!("{key} is not open"))?;
        held(&self.held).insert(wv.label().to_owned());
        wv.eval(PAUSE_MEDIA).map_err(|e| e.to_string())
    }

    /// Park a view that was left: silence it, hide it, pause its media, and where the engine can, freeze its scripts
    /// and timers until [`ContentViews::show`] or [`ContentViews::resume`]. The document stays loaded.
    ///
    /// Windows: the view is muted and `TrySuspend` is asked. A view with a popup open (a sign-in half way) is frozen
    /// when the popup closes. A refusal is tried again after growing gaps, and after the last one
    /// `ViewHooks::on_still_running` is called. macOS: all media playback of the view is suspended (macOS 12 and
    /// later); WebKit has no call that stops a hidden view's scripts, timers or requests, so they run, slowed as far
    /// as the engine slows hidden views. Elsewhere: hidden and paused only.
    pub fn suspend(&self, key: &str) -> Result<(), String> {
        let wv = self.view(key).ok_or_else(|| format!("{key} is not open"))?;
        // Silence first: whatever else fails or waits, a parked view makes no sound.
        self.shared.away().silenced.insert(wv.label().to_owned());
        engine::silence(&wv, true)?;
        self.request_pause(key)?;
        self.hide(key)?;
        let turn = self.shared.away().park(wv.label());
        self.shared.freeze(key.to_owned(), turn, 0, None);
        Ok(())
    }

    /// Thaw a suspended view. It stays hidden, silent and paused until it is shown.
    pub fn resume(&self, key: &str) -> Result<(), String> {
        let wv = self.view(key).ok_or_else(|| format!("{key} is not open"))?;
        {
            let mut away = self.shared.away();
            away.parked.remove(wv.label());
            away.waiting.remove(wv.label());
        }
        engine::thaw(&wv)
    }

    /// Whether a popup opened from the view under `key` is still open: a sign-in half way, which a host releasing
    /// parked views for memory keeps to the last.
    pub fn popup_open(&self, key: &str) -> bool {
        self.shared.popup_open(key, None)
    }

    /// The page process of a web view ended. Windows is watched by this crate. macOS tells only the application
    /// (`tauri::Builder::on_web_content_process_terminate`): pass the web view's label here. A label that is not one
    /// of these views is ignored.
    pub fn process_gone(&self, label: &str) {
        if self.key_of(label).is_some() && self.app.get_webview(label).is_some() {
            self.shared.died(label);
        }
    }

    pub fn back(&self, key: &str) -> Result<(), String> {
        self.eval_fixed(key, "history.back()")
    }

    pub fn forward(&self, key: &str) -> Result<(), String> {
        self.eval_fixed(key, "history.forward()")
    }

    fn eval_fixed(&self, key: &str, js: &'static str) -> Result<(), String> {
        let wv = self.view(key).ok_or_else(|| format!("{key} is not open"))?;
        wv.eval(js).map_err(|e| e.to_string())
    }

    pub fn reload(&self, key: &str) -> Result<(), String> {
        let wv = self.view(key).ok_or_else(|| format!("{key} is not open"))?;
        wv.reload().map_err(|e| e.to_string())
    }

    pub fn navigate(&self, key: &str, url: &Url) -> Result<(), String> {
        let wv = self.view(key).ok_or_else(|| format!("{key} is not open"))?;
        wv.navigate(url.clone()).map_err(|e| e.to_string())
    }

    /// The page's current URL (reflects single-page-app route changes).
    pub fn current_url(&self, key: &str) -> Option<Url> {
        self.view(key).and_then(|wv| wv.url().ok())
    }

    /// Destroy the view and its popups. Ok means it is gone.
    pub fn close(&self, key: &str) -> Result<(), String> {
        self.shared.close(key)
    }

    /// Clear a slot's stored data (cookies, storage, cache): the slot is opened hidden at
    /// `about:blank`, cleared through the engine, and closed. The view must be closed first.
    pub fn clear_profile(&self, key: &str, profile: ProfileSlot) -> Result<(), String> {
        if self.exists(key) {
            return Err(format!("{key} is still open"));
        }
        let spec = ViewSpec {
            key: key.to_owned(),
            url: Url::parse("about:blank").map_err(|e| e.to_string())?,
            profile,
            allow: Arc::new(|_| false),
            policy: OriginPolicy::Enforce,
            user_agent: None,
            popup_title: String::new(),
            background: None,
        };
        self.create(
            spec,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
        )?;
        let label = self.label(key);
        let cleared = self
            .app
            .get_webview(&label)
            .ok_or_else(|| "profile view did not open".to_string())
            .and_then(|wv| {
                wv.hide().map_err(|e| e.to_string())?;
                wv.clear_all_browsing_data().map_err(|e| e.to_string())
            });
        let closed = self.close(key);
        cleared.and(closed)
    }

    /// Every view this set currently has, by key.
    pub fn keys(&self) -> Vec<String> {
        self.app
            .webviews()
            .keys()
            .filter_map(|l| self.key_of(l).map(str::to_owned))
            .collect()
    }

    /// The parent's inner size in logical pixels.
    pub fn parent_size(&self) -> Result<(f64, f64), String> {
        let w = self.parent()?;
        let scale = w.scale_factor().map_err(|e| e.to_string())?;
        let size = w
            .inner_size()
            .map_err(|e| e.to_string())?
            .to_logical::<f64>(scale);
        Ok((size.width, size.height))
    }
}

/// What the engine is asked of a view out of sight. Nothing it answers is an error: a runtime too old for a call, or a
/// refusal, leaves the view hidden and paused.
#[cfg(windows)]
mod engine {
    use std::cell::Cell;
    use std::rc::Rc;
    use tauri::{Runtime, Webview};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED, ICoreWebView2, ICoreWebView2_3,
        ICoreWebView2_8,
    };
    use webview2_com::{
        AddScriptToExecuteOnDocumentCreatedCompletedHandler as Added,
        ContainsFullScreenElementChangedEventHandler, ProcessFailedEventHandler,
        TrySuspendCompletedHandler, WindowCloseRequestedEventHandler,
    };
    use windows_core::{BOOL, HSTRING, Interface};

    /// More scripts than a Tauri app registers in one web view.
    const SCRIPTS: u32 = 64;

    /// Hands the view's engine object to `with`, on the view's UI thread.
    fn on_view<R: Runtime>(
        view: &Webview<R>,
        with: impl FnOnce(windows_core::Result<ICoreWebView2>) + Send + 'static,
    ) -> Result<(), String> {
        view.with_webview(move |platform| {
            // SAFETY: runs on the web view's UI thread, with the controller the view owns.
            with(unsafe { platform.controller().CoreWebView2() })
        })
        .map_err(|e| e.to_string())
    }

    pub(super) fn silence<R: Runtime>(view: &Webview<R>, on: bool) -> Result<(), String> {
        on_view(view, move |core| {
            if let Ok(core) = core.and_then(|c| c.cast::<ICoreWebView2_8>()) {
                // SAFETY: on the UI thread, a live engine object.
                unsafe { core.SetIsMuted(on) }.ok();
            }
        })
    }

    /// Asks the engine to freeze a hidden view, unless `wanted` says no by then. `answer` is told whether it did.
    pub(super) fn freeze<R: Runtime>(
        view: &Webview<R>,
        wanted: impl FnOnce() -> bool + Send + 'static,
        answer: impl FnOnce(bool) + Send + 'static,
    ) -> Result<(), String> {
        on_view(view, move |core| {
            if !wanted() {
                return;
            }
            let Ok(core) = core.and_then(|c| c.cast::<ICoreWebView2_3>()) else {
                answer(false);
                return;
            };
            // The engine calls the handler only when it took the request.
            let answer = Rc::new(Cell::new(Some(answer)));
            let told = Rc::clone(&answer);
            let done = TrySuspendCompletedHandler::create(Box::new(move |result, frozen| {
                if let Some(answer) = told.take() {
                    answer(result.is_ok() && frozen);
                }
                Ok(())
            }));
            // SAFETY: on the UI thread; the engine owns the handler until it answers.
            if unsafe { core.TrySuspend(&done) }.is_err()
                && let Some(answer) = answer.take()
            {
                answer(false);
            }
        })
    }

    pub(super) fn thaw<R: Runtime>(view: &Webview<R>) -> Result<(), String> {
        on_view(view, |core| {
            if let Ok(core) = core.and_then(|c| c.cast::<ICoreWebView2_3>()) {
                // SAFETY: on the UI thread, a live engine object.
                unsafe { core.Resume() }.ok();
            }
        })
    }

    /// Calls `died` when the view's page process, or its whole browser process, exits.
    pub(super) fn watch<R: Runtime>(
        view: &Webview<R>,
        died: impl Fn() + Send + 'static,
    ) -> Result<(), String> {
        on_view(view, move |core| {
            let Ok(core) = core else {
                return;
            };
            let handler = ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                // SAFETY: the engine's own arguments, during its event.
                unsafe { args.ProcessFailedKind(&mut kind) }?;
                if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                    || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
                {
                    died();
                }
                Ok(())
            }));
            let mut token = 0i64;
            // SAFETY: on the UI thread; the view keeps the handler for its own life.
            if unsafe { core.add_ProcessFailed(&handler, &mut token) }.is_err() {
                eprintln!("a view's process exit cannot be watched");
            }
        })
    }

    /// Calls `on_close` when the page asks to close itself. The engine's wrapper answers that by destroying only the
    /// web view's own container, which leaves the window around it standing and empty.
    pub(super) fn watch_close<R: Runtime>(
        view: &Webview<R>,
        on_close: impl Fn() + Send + 'static,
    ) -> Result<(), String> {
        on_view(view, move |core| {
            let Ok(core) = core else {
                return;
            };
            let handler = WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                on_close();
                Ok(())
            }));
            let mut token = 0i64;
            // SAFETY: on the UI thread; the view keeps the handler for its own life.
            if unsafe { core.add_WindowCloseRequested(&handler, &mut token) }.is_err() {
                eprintln!("a popup closing itself cannot be seen");
            }
        })
    }

    /// Calls `on_change` whenever an HTML5 fullscreen element enters or leaves fullscreen inside the view.
    pub(super) fn watch_fullscreen<R: Runtime>(
        view: &Webview<R>,
        on_change: impl Fn(bool) + Send + 'static,
    ) -> Result<(), String> {
        on_view(view, move |core| {
            let Ok(core) = core else {
                return;
            };
            let handler =
                ContainsFullScreenElementChangedEventHandler::create(Box::new(move |core, _| {
                    if let Some(core) = core {
                        let mut full = BOOL(0);
                        // SAFETY: live `ICoreWebView2` handed to its own event handler on the UI thread.
                        if unsafe { core.ContainsFullScreenElement(&mut full) }.is_ok() {
                            on_change(full.as_bool());
                        }
                    }
                    Ok(())
                }));
            let mut token = 0i64;
            // SAFETY: on the UI thread; the view keeps the handler for its own life.
            if unsafe { core.add_ContainsFullScreenElementChanged(&handler, &mut token) }.is_err() {
                eprintln!("a view's fullscreen state cannot be watched");
            }
        })
    }

    /// Disables the host web-message channel and removes host-registered document-created scripts
    /// synchronously so popups are also clean before `window.open` navigates them.
    pub(super) fn strip_host_scripts<R: Runtime>(
        view: &Webview<R>,
        keep: Option<&'static str>,
        done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) -> Result<(), String> {
        on_view(view, move |core| {
            let Ok(page) = core else {
                done(Err("CoreWebView2 unavailable".into()));
                return;
            };
            // SAFETY: COM calls on this view's live `ICoreWebView2` on the UI thread.
            let removed = unsafe {
                if let Err(e) = page
                    .Settings()
                    .and_then(|s| s.SetIsWebMessageEnabled(false))
                {
                    done(Err(e.to_string()));
                    return;
                }
                (1..=SCRIPTS)
                    .filter(|number| {
                        page.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(
                            number.to_string(),
                        ))
                        .is_ok()
                    })
                    .count()
            };
            let done_cell = Rc::new(Cell::new(Some(done)));
            let done_cb = Rc::clone(&done_cell);
            let checked = Added::create(Box::new(move |added, name: String| {
                if let Some(cb) = done_cb.take() {
                    cb(match (added, name.parse::<u32>()) {
                        (Err(error), _) => Err(error.to_string()),
                        (Ok(()), Ok(last)) if last <= SCRIPTS && removed > 0 => Ok(()),
                        (Ok(()), _) => {
                            Err(format!("{removed} scripts removed, the next is {name}"))
                        }
                    });
                }
                Ok(())
            }));
            // SAFETY: on the UI thread; WebView2 owns the completion handler until invoked.
            // WebView2 rejects an empty script string with E_INVALIDARG (0x80070057) on popups.
            if let Err(e) = unsafe {
                page.AddScriptToExecuteOnDocumentCreated(
                    &HSTRING::from(keep.unwrap_or(";")),
                    &checked,
                )
            } && let Some(cb) = done_cell.take()
            {
                cb(Err(e.to_string()));
            }
        })
    }
}

#[cfg(target_os = "macos")]
mod engine {
    use block2::Block;
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, sel};
    use tauri::{Runtime, Webview};

    /// Suspends or restores all media playback of the view, Web Audio and unattached players included.
    pub(super) fn silence<R: Runtime>(view: &Webview<R>, on: bool) -> Result<(), String> {
        view.with_webview(move |platform| {
            // SAFETY: on the main thread, `inner` is the view's WKWebView, alive for this call.
            let webview = unsafe { &*platform.inner().cast::<AnyObject>() };
            // macOS 12 and later.
            // SAFETY: every object answers respondsToSelector:.
            let known: bool = unsafe {
                msg_send![webview, respondsToSelector: sel!(setAllMediaPlaybackSuspended:completionHandler:)]
            };
            if known {
                let nobody: *const Block<dyn Fn()> = std::ptr::null();
                // SAFETY: the selector exists, takes a flag and an optional block, and returns nothing.
                let () = unsafe {
                    msg_send![webview, setAllMediaPlaybackSuspended: on, completionHandler: nobody]
                };
            }
        })
        .map_err(|e| e.to_string())
    }

    /// WebKit has no call that freezes a view's scripts.
    pub(super) fn freeze<R: Runtime>(
        _view: &Webview<R>,
        _wanted: impl FnOnce() -> bool + Send + 'static,
        _answer: impl FnOnce(bool) + Send + 'static,
    ) -> Result<(), String> {
        Ok(())
    }

    pub(super) fn thaw<R: Runtime>(_view: &Webview<R>) -> Result<(), String> {
        Ok(())
    }

    /// The application hears of a dead page process: see `ContentViews::process_gone`.
    pub(super) fn watch<R: Runtime>(
        _view: &Webview<R>,
        _died: impl Fn() + Send + 'static,
    ) -> Result<(), String> {
        Ok(())
    }

    /// Not handled: on macOS a popup that closes itself keeps its window.
    pub(super) fn watch_close<R: Runtime>(
        _view: &Webview<R>,
        _on_close: impl Fn() + Send + 'static,
    ) -> Result<(), String> {
        Ok(())
    }

    /// `WKWebView` handles HTML5 fullscreen in its own borderless fullscreen window on macOS.
    pub(super) fn watch_fullscreen<R: Runtime>(
        _view: &Webview<R>,
        _on_change: impl Fn(bool) + Send + 'static,
    ) -> Result<(), String> {
        Ok(())
    }

    /// Removes host-injected user scripts and the `ipc` message handler from the view's
    /// `WKUserContentController`, optionally re-adding `keep` at document start for the main frame.
    pub(super) fn strip_host_scripts<R: Runtime>(
        view: &Webview<R>,
        keep: Option<&'static str>,
        done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) -> Result<(), String> {
        use objc2::runtime::AnyClass;
        use std::ffi::CString;

        view.with_webview(move |platform| {
            // SAFETY: on the main thread, `controller()` is the view's live `WKUserContentController`.
            let controller = unsafe { platform.controller().cast::<AnyObject>().as_ref() };
            let Some(controller) = controller else {
                done(Err("content controller is missing".into()));
                return;
            };
            // SAFETY: `WKUserContentController`, `NSString`, and `WKUserScript` are AppKit/WebKit
            // Foundation classes invoked on the main thread with exact selector signatures.
            unsafe {
                let () = msg_send![controller, removeAllUserScripts];
                if let Some(ns_string_cls) = AnyClass::get(c"NSString") {
                    let ipc_name: *mut AnyObject =
                        msg_send![ns_string_cls, stringWithUTF8String: c"ipc".as_ptr()];
                    if !ipc_name.is_null() {
                        let () = msg_send![controller, removeScriptMessageHandlerForName: ipc_name];
                    }
                    if let Some(source) = keep
                        && let Ok(c_src) = CString::new(source)
                        && let Some(script_cls) = AnyClass::get(c"WKUserScript")
                    {
                        let ns_src: *mut AnyObject =
                            msg_send![ns_string_cls, stringWithUTF8String: c_src.as_ptr()];
                        if !ns_src.is_null() {
                            let alloc: *mut AnyObject = msg_send![script_cls, alloc];
                            // WKUserScriptInjectionTimeAtDocumentStart = 0; forMainFrameOnly = true.
                            let script: *mut AnyObject = msg_send![
                                alloc,
                                initWithSource: ns_src,
                                injectionTime: 0isize,
                                forMainFrameOnly: true
                            ];
                            if !script.is_null() {
                                let () = msg_send![controller, addUserScript: script];
                                let () = msg_send![script, release];
                            }
                        }
                    }
                }
            }
            done(Ok(()));
        })
        .map_err(|e| e.to_string())
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod engine {
    use tauri::{Runtime, Webview};

    pub(super) fn silence<R: Runtime>(_view: &Webview<R>, _on: bool) -> Result<(), String> {
        Ok(())
    }

    pub(super) fn freeze<R: Runtime>(
        _view: &Webview<R>,
        _wanted: impl FnOnce() -> bool + Send + 'static,
        _answer: impl FnOnce(bool) + Send + 'static,
    ) -> Result<(), String> {
        Ok(())
    }

    pub(super) fn thaw<R: Runtime>(_view: &Webview<R>) -> Result<(), String> {
        Ok(())
    }

    pub(super) fn watch<R: Runtime>(
        _view: &Webview<R>,
        _died: impl Fn() + Send + 'static,
    ) -> Result<(), String> {
        Ok(())
    }

    pub(super) fn watch_close<R: Runtime>(
        _view: &Webview<R>,
        _on_close: impl Fn() + Send + 'static,
    ) -> Result<(), String> {
        Ok(())
    }

    pub(super) fn watch_fullscreen<R: Runtime>(
        _view: &Webview<R>,
        _on_change: impl Fn(bool) + Send + 'static,
    ) -> Result<(), String> {
        Ok(())
    }

    pub(super) fn strip_host_scripts<R: Runtime>(
        _view: &Webview<R>,
        _keep: Option<&'static str>,
        done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) -> Result<(), String> {
        done(Ok(()));
        Ok(())
    }
}

/// What a view and every popup opened from it are held to.
struct Guard<R: Runtime> {
    app: AppHandle<R>,
    key: String,
    view_label: String,
    allow: Arc<dyn Fn(&Url) -> bool + Send + Sync>,
    policy: OriginPolicy,
    on_off_list: OffListHook,
    popups: Popups,
    popup_prefix: String,
    max_popups: usize,
    popup_title: String,
    strip_host_scripts: bool,
    shared: Arc<Shared<R>>,
    popups_hidden: bool,
}

/// macOS asks before every frame's navigation and does not say which frame.
const ASKED_FOR_EVERY_FRAME: bool = cfg!(target_os = "macos");

impl<R: Runtime> Guard<R> {
    /// Asked before a load. False cancels it.
    fn before_load(&self, url: &Url) -> bool {
        let web = matches!(url.scheme(), "http" | "https");
        // An embedded frame may be anyone's; `committed` judges the page itself.
        (ASKED_FOR_EVERY_FRAME && web) || self.navigation(url)
    }

    /// Asked once a page has taken over the main frame of the view or popup `label`. Where only the main frame is asked
    /// about, `before_load` has judged it already.
    fn committed(&self, url: &Url, label: &str, closing: &AtomicBool) {
        if !ASKED_FOR_EVERY_FRAME {
            return;
        }
        let verdict = on_commit(permitted(self.allow.as_ref(), url), self.policy, closing);
        if verdict == Commit::Nothing {
            return;
        }
        let view_closed = verdict == Commit::CloseAndReport && label == self.view_label;
        let close = (verdict == Commit::CloseAndReport).then(|| {
            let popups = (label == self.view_label).then(|| self.popups.clone());
            (self.app.clone(), label.to_owned(), popups)
        });
        let (hook, key, refused) = (self.on_off_list.clone(), self.key.clone(), url.clone());
        tauri::async_runtime::spawn(async move {
            // Closed before the report, so the host hears of a view that is going. No other page is put in its place:
            // the refused one could cancel that, or a redirect could bring it back for ever.
            if let Some((app, label, popups)) = close {
                close_now(&app, &label);
                for popup in popups.map(|p| p.close(&key)).unwrap_or_default() {
                    close_now(&app, &popup);
                }
            }
            hook(&key, &refused, view_closed);
        });
    }

    /// Whether `url` may load. A refused URL is reported, and let through under `Log`.
    fn navigation(&self, url: &Url) -> bool {
        if permitted(self.allow.as_ref(), url) {
            return true;
        }
        // The caller's hook runs off the UI thread: one that takes a lock held by a thread waiting on the UI would freeze.
        let (hook, key, refused) = (self.on_off_list.clone(), self.key.clone(), url.clone());
        tauri::async_runtime::spawn(async move { hook(&key, &refused, false) });
        self.policy == OriginPolicy::Log
    }

    fn new_window(self: &Arc<Self>, url: Url, features: NewWindowFeatures) -> NewWindowResponse<R> {
        if !self.navigation(&url) {
            return NewWindowResponse::Deny;
        }
        let Some(mut build) = self.popups.begin(&self.key) else {
            return NewWindowResponse::Deny;
        };
        build
            .open
            .retain(|l| self.app.get_webview_window(l).is_some());
        if build.open.len() >= self.max_popups {
            return NewWindowResponse::Deny;
        }
        let Ok(blank) = Url::parse("about:blank") else {
            return NewWindowResponse::Deny;
        };
        let guard = self.clone();
        let guard_page = self.clone();
        let label = format!(
            "{}{}",
            self.popup_prefix,
            POPUP_SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let (refused_label, page_label) = (label.clone(), label.clone());
        let closing = AtomicBool::new(false);
        let mut popup =
            WebviewWindowBuilder::new(&self.app, label.clone(), WebviewUrl::External(blank))
                .window_features(features)
                .title(self.popup_title.clone())
                .background_color(Color(255, 255, 255, 255))
                .devtools(false)
                .on_permission_request(|_wv, kind| permission(kind))
                .on_navigation(move |url| {
                    let go = guard.before_load(url);
                    if !go {
                        close_later(&guard.app, refused_label.clone());
                    }
                    go
                })
                .on_page_load(move |_window, page| {
                    if page.event() == PageLoadEvent::Started {
                        guard_page.committed(page.url(), &page_label, &closing);
                    }
                })
                .on_download(|_wv, event| allows_download(&event));
        if self.popups_hidden {
            popup = popup.visible(false).focused(false);
        }
        let built = popup.build();
        match built {
            // Messages ran during the build, so the view may be gone: its popup must not outlive it.
            Ok(window) => {
                if self.app.get_webview(&self.view_label).is_some() && build.commit(label) {
                    if self.strip_host_scripts
                        && let Some(popup_wv) = self.app.get_webview(window.label())
                        && let Err(e) = engine::strip_host_scripts(&popup_wv, None, |res| {
                            if let Err(err) = res {
                                eprintln!("strip popup host scripts: {err}");
                            }
                        })
                    {
                        eprintln!("strip popup host scripts: {e}");
                    }
                    // A page that closes its own popup must take the window with it.
                    if let Some(popup_wv) = self.app.get_webview(window.label()) {
                        let (app, popup) = (self.app.clone(), window.label().to_owned());
                        let watched = engine::watch_close(&popup_wv, move || {
                            close_later(&app, popup.clone());
                        });
                        if let Err(e) = watched {
                            eprintln!("watch popup close: {e}");
                        }
                    }
                    // A view parked while it was signing in is frozen once this window has gone.
                    let shared = Arc::clone(&self.shared);
                    let (key, opener) = (self.key.clone(), self.view_label.clone());
                    let popup = window.label().to_owned();
                    window.on_window_event(move |event| {
                        if matches!(event, WindowEvent::Destroyed)
                            && let Some(turn) = shared.turn_of(&opener)
                        {
                            let (shared, key) = (Arc::clone(&shared), key.clone());
                            let popup = popup.clone();
                            // Off this callback: freezing calls back into the window system.
                            tauri::async_runtime::spawn(async move {
                                shared.freeze(key, turn, 0, Some(&popup));
                            });
                        }
                    });
                    NewWindowResponse::Create { window }
                } else {
                    close_later(&self.app, window.label().to_owned());
                    NewWindowResponse::Deny
                }
            }
            Err(_) => NewWindowResponse::Deny,
        }
    }
}

/// What a page that has taken over the main frame calls for.
#[derive(Debug, PartialEq, Eq)]
enum Commit {
    Nothing,
    Report,
    CloseAndReport,
}

/// Under `Enforce` the first refused page closes its view, and `closing` makes that happen once: whatever the view still
/// loads before it is gone is ignored.
fn on_commit(allowed: bool, policy: OriginPolicy, closing: &AtomicBool) -> Commit {
    if allowed {
        Commit::Nothing
    } else if policy == OriginPolicy::Log {
        Commit::Report
    } else if closing.swap(true, Ordering::SeqCst) {
        Commit::Nothing
    } else {
        Commit::CloseAndReport
    }
}

/// Close a view or popup once its own callback has returned.
fn close_later<R: Runtime>(app: &AppHandle<R>, label: String) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { close_now(&app, &label) });
}

/// Not to be called from a web view callback.
fn close_now<R: Runtime>(app: &AppHandle<R>, label: &str) {
    let closed = match app.get_webview_window(label) {
        Some(window) => window.close(),
        None => app.get_webview(label).map_or(Ok(()), |view| view.close()),
    };
    if let Err(e) = closed {
        eprintln!("close {label}: {e}");
    }
}

/// A page's request for a device permission is refused without a prompt. Autoplay and local fonts
/// keep the engine's own rule, and so does a kind this list does not know, so that protected
/// playback is never refused by mistake.
fn permission(kind: PermissionKind) -> PermissionResponse {
    match kind {
        PermissionKind::Camera
        | PermissionKind::Microphone
        | PermissionKind::DisplayCapture
        | PermissionKind::Geolocation
        | PermissionKind::Notifications
        | PermissionKind::ClipboardRead
        | PermissionKind::Sensors
        | PermissionKind::Midi
        | PermissionKind::AutomaticDownloads
        | PermissionKind::FileSystemAccess
        | PermissionKind::WindowManagement => PermissionResponse::Deny,
        _ => PermissionResponse::Default,
    }
}

fn allows_download(event: &DownloadEvent<'_>) -> bool {
    !matches!(event, DownloadEvent::Requested { .. })
}

/// Whether `url` should emit [`ViewHooks::on_loading`] transitions and trigger cold reveal.
fn is_page_load_tracked(url: &Url) -> bool {
    url.scheme() != "about"
}

/// Whether `url` passes the caller's rule. `about:` carries no content of its own. A `blob:` page
/// runs as the origin that made it, so that origin is judged.
fn permitted(allow: &dyn Fn(&Url) -> bool, url: &Url) -> bool {
    match url.scheme() {
        "about" => true,
        "blob" => Url::parse(url.path()).is_ok_and(|origin| allow(&origin)),
        _ => allow(url),
    }
}

/// Derive a stable 16-byte store id from a profile key (FNV-1a, two seeds).
/// DO NOT change after people have signed in: a different id is an empty profile.
pub fn store_id(profile_key: &str) -> [u8; 16] {
    fn fnv1a64(bytes: &[u8], seed: u64) -> u64 {
        let mut hash = seed;
        for b in bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }
    let a = fnv1a64(profile_key.as_bytes(), 0xcbf2_9ce4_8422_2325);
    let b = fnv1a64(profile_key.as_bytes(), 0x8422_2325_cbf2_9ce4);
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&a.to_be_bytes());
    out[8..].copy_from_slice(&b.to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // rk-test: pure
    #[test]
    fn store_id_is_pinned() {
        // Pinned: if this fails, the derivation changed and every sign-in would be lost.
        assert_eq!(
            store_id("netflix"),
            [
                0xbc, 0x15, 0x88, 0x2f, 0xc1, 0x1f, 0x0e, 0xab, 0x1b, 0x92, 0x9e, 0x10, 0x7a, 0x9e,
                0xbe, 0x34,
            ]
        );
        assert_ne!(store_id("netflix"), store_id("prime"));
    }

    // rk-test: pure
    #[test]
    fn the_base_colour_follows_the_scheme_the_page_is_told() {
        let pair = ViewBackground {
            light: Color(255, 255, 255, 255),
            dark: Color(10, 9, 8, 255),
        };
        assert_eq!(pair.of(Theme::Light), pair.light);
        assert_eq!(pair.of(Theme::Dark), pair.dark);
    }

    // rk-test: pure
    #[test]
    fn rect_clamps_into_window() {
        let r = Rect {
            x: -5.0,
            y: 50.0,
            width: 5000.0,
            height: 10.0,
        }
        .clamped(1000.0, 700.0);
        assert_eq!(
            r,
            Rect {
                x: 0.0,
                y: 50.0,
                width: 1000.0,
                height: 10.0
            }
        );
    }

    // rk-test: pure
    #[test]
    fn rect_replaces_nan() {
        let r = Rect {
            x: f64::NAN,
            y: f64::NAN,
            width: f64::NAN,
            height: f64::NAN,
        }
        .clamped(1000.0, 700.0);
        assert_eq!(
            r,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0
            }
        );
    }

    // rk-test: pure
    #[test]
    fn one_popup_builds_at_a_time_with_the_table_free() {
        let table = PopupTable::default();
        let build = table.begin("a").unwrap();
        // What the pump runs during a build must find the lock free.
        assert!(table.views.try_lock().is_ok());
        assert!(table.begin("a").is_none());
        assert!(table.begin("b").is_none());
        assert!(build.commit("p-1".into()));
        assert_eq!(table.begin("a").unwrap().open, ["p-1"]);
        assert_eq!(table.close("a"), ["p-1"]);
    }

    // rk-test: pure
    #[test]
    fn a_popup_built_across_a_close_is_refused() {
        let table = PopupTable::default();
        let build = table.begin("a").unwrap();
        assert!(table.close("a").is_empty());
        assert!(!build.commit("p-1".into()));
        assert!(table.close("a").is_empty());
        // The refused build freed the slot, and a view opened again under the key takes popups.
        assert!(table.begin("a").unwrap().commit("p-2".into()));
    }

    // rk-test: pure
    #[test]
    fn a_refused_start_that_redirects_closes_once_and_is_reported_once() {
        let closing = AtomicBool::new(false);
        let enforce = |allowed| on_commit(allowed, OriginPolicy::Enforce, &closing);
        assert_eq!(enforce(true), Commit::Nothing);
        assert_eq!(enforce(false), Commit::CloseAndReport);
        assert_eq!(enforce(false), Commit::Nothing);
        let log = on_commit(false, OriginPolicy::Log, &AtomicBool::new(false));
        assert_eq!(log, Commit::Report);
    }

    // rk-test: pure
    #[test]
    fn device_permissions_are_refused_and_protected_playback_is_not() {
        for kind in [
            PermissionKind::Camera,
            PermissionKind::Microphone,
            PermissionKind::Notifications,
            PermissionKind::Geolocation,
        ] {
            assert!(matches!(permission(kind), PermissionResponse::Deny));
        }
        for kind in [
            PermissionKind::MediaKeySystemAccess,
            PermissionKind::Autoplay,
        ] {
            assert!(matches!(permission(kind), PermissionResponse::Default));
        }
    }

    // rk-test: pure
    #[test]
    fn data_and_blob_are_no_way_round_the_allow_rule() {
        let allow = |u: &Url| u.scheme() == "https" && u.host_str() == Some("a.example");
        let permits = |u: &str| permitted(&allow, &Url::parse(u).unwrap());
        assert!(permits("about:blank"));
        assert!(permits("about:srcdoc"));
        assert!(permits("https://a.example/"));
        assert!(permits("blob:https://a.example/0b1c"));
        assert!(!permits("https://b.example/"));
        assert!(!permits("data:text/html,<p>x</p>"));
        assert!(!permits("blob:https://b.example/0b1c"));
        assert!(!permits("blob:http://a.example/0b1c"));
        assert!(!permits("blob:null/0b1c"));
        assert!(!permits("blob:blob:https://a.example/0b1c"));
    }

    // rk-test: pure
    #[test]
    fn create_options_defaults_and_page_load_tracking() {
        let defaults = CreateOptions::default();
        assert!(!defaults.strip_host_scripts);
        assert!(!defaults.hide_until_loaded);
        assert_eq!(
            defaults.effective_progressive_reveal(),
            DEFAULT_PROGRESSIVE_REVEAL
        );

        let custom = CreateOptions {
            strip_host_scripts: true,
            hide_until_loaded: true,
            progressive_reveal: Some(Duration::from_millis(900)),
        };
        assert_eq!(
            custom.effective_progressive_reveal(),
            Duration::from_millis(900)
        );
        assert!(!is_page_load_tracked(&Url::parse("about:blank").unwrap()));
        assert!(!is_page_load_tracked(&Url::parse("about:srcdoc").unwrap()));
        assert!(is_page_load_tracked(
            &Url::parse("https://example.com/").unwrap()
        ));
    }

    // rk-test: pure
    #[test]
    fn shared_profile_sibling_blocks_freeze_until_all_siblings_hidden() {
        let mut away = Away::default();
        let shared = store_id("google");
        let other = store_id("prime");
        away.profiles.insert("svc-yt".into(), shared);
        away.profiles.insert("svc-ytm".into(), shared);
        away.profiles.insert("svc-prime".into(), other);

        // Parking yt while ytm is visible must see the visible shared-profile sibling.
        away.hidden.insert("svc-yt".into());
        away.park("svc-yt");
        assert!(away.has_visible_profile_sibling("svc-yt"));
        assert!(!away.has_visible_profile_sibling("svc-prime"));

        // Showing ytm takes any parked shared-profile sibling out of `parked` for thaw.
        assert_eq!(
            away.take_parked_profile_siblings("svc-ytm", shared),
            vec!["svc-yt".to_string()]
        );
        assert!(!away.parked.contains_key("svc-yt"));
        assert!(away.park_waiting(shared).is_empty());

        // Once both shared-profile siblings are hidden, freezing is safe again.
        away.hidden.insert("svc-ytm".into());
        assert!(!away.has_visible_profile_sibling("svc-yt"));
        assert!(!away.has_visible_profile_sibling("svc-ytm"));

        // The view that was woken for its sibling is parked again, once, in a new turn.
        assert!(away.park_waiting(other).is_empty());
        let parked = away.park_waiting(shared);
        assert_eq!(parked.len(), 1);
        assert_eq!(parked[0].0, "svc-yt");
        assert_eq!(away.parked.get("svc-yt"), Some(&parked[0].1));
        assert!(away.park_waiting(shared).is_empty());
    }
}
