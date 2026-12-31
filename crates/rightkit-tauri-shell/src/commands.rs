//! Tauri commands the frontend bridge (`@rightkit/tauri-shell`) calls. Register them with
//! [`crate::handler!`]. They are application commands, so they need no ACL capability entry.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, State, Webview, WebviewWindow, Window, Wry};

use crate::caller_gate::CallerError;
use crate::clipboard::{Board, ClipboardContent, ClipboardItem, SecretClipboard};
use crate::menu::MenuItemState;
use crate::shell_window::shell_window;
use crate::tray::TrayUpdate;
use crate::windows::WindowSpec;
use crate::{b64, Module, ShellState};

/// Refuse a command whose module the app opted out of (see [`crate::modules`]).
pub(crate) fn require(state: &ShellState, module: Module) -> Result<(), ShellError> {
    if state.modules.contains(module) {
        Ok(())
    } else {
        Err(ShellError::Unsupported(format!(
            "module {} is disabled for this app",
            module.name()
        )))
    }
}

/// The first call of every `rk_shell_*` command: ask the host caller policy whether the invoking
/// webview may run `command` (`crate::host::guard_shell_command`, feature `host-services`).
///
/// The caller is the `Webview` Tauri injects into the command (its label and current URL), never an
/// argument. The guard is off until the app enables it with
/// `HostServicesBuilder::guard_shell_commands`; then a content webview, a foreign page, an untrusted
/// window or a disabled command is refused here, before the command reads state or has any effect.
/// Without the `host-services` feature there is nothing to ask and the call is allowed.
pub(crate) fn guard_command(webview: &Webview<Wry>, command: &str) -> Result<(), CallerError> {
    #[cfg(feature = "host-services")]
    {
        crate::host::guard_shell_command(webview, command)
    }
    #[cfg(not(feature = "host-services"))]
    {
        let _ = (webview, command);
        Ok(())
    }
}

/// The longest URL `rk_shell_open_external` hands to the OS.
pub const MAX_EXTERNAL_URL_BYTES: usize = 4096;

/// The URL policy of `rk_shell_open_external` beyond the scheme check in `opener::open_checked`:
/// bounded, and free of spaces (any Unicode whitespace) and control characters (no embedded newline
/// or NUL reaches the OS handler). A space in a real URL is written `%20`.
pub fn external_url_shape_allowed(url: &str) -> bool {
    url.len() <= MAX_EXTERNAL_URL_BYTES && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Open an `http`, `https` or `mailto` link in the OS handler. This is the one `rk_shell_*` command
/// the host guard never refuses (`host::SHELL_GUARD_EXEMPT`, feature `host-services`):
/// the hardening script calls it from every webview, content webviews included. Its own policy
/// is the scheme allowlist plus [`external_url_shape_allowed`], applied to every caller.
#[tauri::command]
pub fn rk_shell_open_external(
    webview: Webview<Wry>,
    url: String,
    state: State<'_, ShellState>,
) -> Result<(), String> {
    guard_command(&webview, "rk_shell_open_external").map_err(|e| e.to_string())?;
    if !external_url_shape_allowed(&url) {
        return Err("blocked: the link is too long or holds a space or control character".into());
    }
    crate::opener::open_checked(state.opener.as_ref(), &url)
}

/// The frontend is listening: deliver queued deep links. Returns launch facts. Any app webview gets
/// the facts; only the main webview's call makes links ready.
#[tauri::command]
pub fn rk_shell_ready(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
    state: State<'_, ShellState>,
) -> Result<Value, ShellError> {
    guard_command(&webview, "rk_shell_ready")?;
    crate::lifecycle::mark_links_ready(webview.label(), &state.main_label, &state.frontend_ready);
    crate::lifecycle::flush_links(&app);
    #[cfg(feature = "engine")]
    let engine = state
        .engine
        .as_ref()
        .map(|e| crate::webview_lifecycle_state(e.lifecycle()));
    #[cfg(not(feature = "engine"))]
    let engine: Option<Value> = None;
    Ok(
        json!({"background": crate::lifecycle::launched_in_background(), "appId": state.app_id, "appName": state.app_name, "engine": engine}),
    )
}

/// Diagnostics for tests and support: menu rows, tray, instance role, nav policy.
#[tauri::command]
pub fn rk_shell_status(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
    state: State<'_, ShellState>,
) -> Result<Value, ShellError> {
    guard_command(&webview, "rk_shell_status")?;
    let tray = app.tray_by_id(crate::tray::TRAY_ID).is_some();
    // Where the OS placed the status item (screen points). Present only once AppKit/the shell
    // gave the item real geometry, which makes this an OS-derived fact, not a registry entry.
    let tray_rect = app
        .tray_by_id(crate::tray::TRAY_ID)
        .and_then(|t| t.rect().ok().flatten())
        .map(|r| {
            let (p, z) = (
                r.position.to_physical::<f64>(1.0),
                r.size.to_physical::<f64>(1.0),
            );
            json!({"x": p.x, "y": p.y, "w": z.width, "h": z.height})
        });
    let menu: Vec<Value> = state
        .menu_rows
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(p, l)| json!({"path": p, "label": l}))
        .collect();
    #[cfg(feature = "content-devtools")]
    let devtools_open = app
        .get_webview_window(&state.main_label)
        .map(|w| w.is_devtools_open())
        .unwrap_or(false);
    #[cfg(not(feature = "content-devtools"))]
    let devtools_open = false;
    let windows: Vec<Value> = app
        .webview_windows()
        .iter()
        .map(|(label, w)| json!({"label": label, "visible": w.is_visible().unwrap_or(false), "title": w.title().unwrap_or_default(), "native": crate::windows::readback(w).map(|native| json!(native)).unwrap_or_else(|e| json!({"error": e}))}))
        .collect();
    let menu_enabled: BTreeMap<String, bool> = state
        .menu_items
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(id, i)| (id.clone(), i.is_enabled().unwrap_or(false)))
        .collect();
    #[allow(unused_mut)]
    let mut status = json!({
        "appId": state.app_id,
        "instance": *state.single_instance.lock().unwrap_or_else(|e| e.into_inner()),
        "tray": tray,
        "trayRect": tray_rect,
        "menu": menu,
        "windows": windows,
        "menuEnabled": menu_enabled,
        "stateDir": state.windows.dir(),
        "devtoolsOpen": devtools_open,
        "modules": state.modules.names(),
        "clipboardDir": state.clipboard_dir,
        "cacheRepair": state.cache_repair.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|(p, o)| json!({"dir": p, "outcome": o})),
    });
    #[cfg(feature = "viewer")]
    if let Some(status) = status.as_object_mut() {
        status.insert("streamScheme".into(), json!(state.stream_scheme));
        status.insert("streamSchemes".into(), json!(state.stream_schemes));
        status.insert("siteScheme".into(), json!(state.site_scheme));
    }
    Ok(status)
}

#[tauri::command]
pub fn rk_shell_window(
    webview: Webview<Wry>,
    action: String,
    window: Window<Wry>,
) -> Result<Option<bool>, String> {
    guard_command(&webview, "rk_shell_window").map_err(|e| e.to_string())?;
    if action == "is-maximized" {
        return window.is_maximized().map(Some).map_err(|e| e.to_string());
    }
    let may_change_state = crate::lifecycle::may_change_state(
        window.app_handle(),
        window.is_visible().unwrap_or(false),
    );
    let r: Result<(), String> = match action.as_str() {
        "minimize" | "maximize" | "unmaximize" | "toggle-maximize" | "fullscreen"
            if !may_change_state =>
        {
            Ok(())
        }
        "minimize" => window.minimize().map_err(|e| e.to_string()),
        "maximize" => window.maximize().map_err(|e| e.to_string()),
        "unmaximize" => window.unmaximize().map_err(|e| e.to_string()),
        "toggle-maximize" => if window.is_maximized().unwrap_or(false) {
            window.unmaximize()
        } else {
            window.maximize()
        }
        .map_err(|e| e.to_string()),
        "fullscreen" => window
            .set_fullscreen(!window.is_fullscreen().unwrap_or(false))
            .map_err(|e| e.to_string()),
        "hide" => {
            let r = crate::windows::hide_or_destroy(window.app_handle(), &window);
            if window.label() == window.app_handle().state::<ShellState>().main_label
                && matches!(r, Ok(false))
            {
                crate::idle::note_hidden(window.app_handle(), false);
            }
            if r.is_ok() && window.label() == window.app_handle().state::<ShellState>().main_label {
                crate::lifecycle::note_visibility(
                    window.app_handle(),
                    crate::lifecycle::Visibility::Hidden,
                );
            }
            r.map(|_| ()).map_err(|e| e.to_string())
        }
        "show" => {
            // The guard decides: never-show makes this a silent no-op.
            let r = crate::windows::show_window(
                window.app_handle(),
                &window,
                crate::lifecycle::RevealSource::WindowCommand,
                crate::windows::RevealStyle::ShowFocus,
            );
            if window.label() == window.app_handle().state::<ShellState>().main_label
                && matches!(r, Ok(true))
            {
                crate::idle::note_visible(window.app_handle());
            }
            r.map(|_| ())
        }
        "close" => window.close().map_err(|e| e.to_string()),
        // Windows brings a dragged window to the front, and the keyboard with it.
        "start-drag" if crate::lifecycle::qa_hidden() => Ok(()),
        "start-drag" => window.start_dragging().map_err(|e| e.to_string()),
        other => return Err(format!("unknown window action {other}")),
    };
    r.map(|()| None)
}

/// Close the calling window past the app's close hook (see `ShellBuilder::on_close_requested`): the
/// app has finished its own work (saved, stopped jobs) and approves the close. The window then closes
/// through the ordinary close path, so the window-state save runs. Without a close hook this is an
/// ordinary close.
#[tauri::command]
pub fn rk_shell_force_close(
    webview: Webview<Wry>,
    window: Window<Wry>,
    state: State<'_, ShellState>,
) -> Result<(), String> {
    guard_command(&webview, "rk_shell_force_close").map_err(|e| e.to_string())?;
    if state.close_hook.is_some() && !crate::lifecycle::approve_close(&state, window.label()) {
        // The approved close is already on its way. A second one would find the approval used up and
        // ask the hook again.
        return Ok(());
    }
    window.close().map_err(|e| {
        // No close request will come to use the approval up.
        crate::lifecycle::forget_close_approval(&state, window.label());
        e.to_string()
    })
}

/// Take the one-shot payload the opener gave the calling window (`WindowSpec::payload`). The first
/// call returns it; every later call returns `null`.
#[tauri::command]
pub fn rk_shell_take_payload(
    webview: Webview<Wry>,
    state: State<'_, ShellState>,
) -> Result<Option<serde_json::Value>, String> {
    guard_command(&webview, "rk_shell_take_payload").map_err(|e| e.to_string())?;
    let label = webview.label().to_owned();
    Ok(state
        .payloads
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&label))
}

/// Options for `rk_shell_pick_file` and `rk_shell_pick_folder` (#746).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickOptions {
    pub title: Option<String>,
    /// A starting folder, a hint only: it grants nothing.
    pub directory: Option<String>,
    /// `(name, extensions)` pairs; none means any file. Extensions carry no dot.
    pub filters: Option<Vec<(String, Vec<String>)>>,
    /// `rk_shell_pick_file` on Windows: answer a picked `.lnk` itself, not what it points at.
    /// Elsewhere it changes nothing.
    #[serde(default)]
    pub keep_shortcuts: bool,
}

impl PickOptions {
    /// Drop a network starting folder that holds nothing opened: the dialog would contact its server.
    /// Only an absolute path is a folder here: Windows also takes `file://server/share`.
    fn without_unopened_directory(mut self, broker: &crate::broker::PathBroker) -> Self {
        self.directory = self.directory.filter(|dir| {
            std::path::Path::new(dir).is_absolute()
                && (broker.refuse_unopened_network(dir).is_ok()
                    || broker.granted_at_or_above_by_text(dir))
        });
        self
    }
}

/// The picked path, canonicalised and granted to the path broker; `None` when the person closed the
/// dialog. The grant is the person's own choice, so the app reads the file without a second prompt.
#[cfg(feature = "dialog")]
fn pick_blocking(
    app: &AppHandle<Wry>,
    options: &PickOptions,
    folder: bool,
) -> Result<Option<String>, ShellError> {
    use tauri_plugin_dialog::Dialog;
    #[cfg(windows)]
    if options.keep_shortcuts && !folder {
        return match crate::pick_shortcut::pick_file(options)? {
            Some(path) => grant_picked(app, &path).map(Some),
            None => Ok(None),
        };
    }
    let dialog = app.try_state::<Dialog<Wry>>().ok_or_else(|| {
        ShellError::Unsupported("the file dialog plugin is not registered by this app".into())
    })?;
    let mut builder = dialog.file();
    if let Some(title) = options.title.as_deref().filter(|t| !t.trim().is_empty()) {
        builder = builder.set_title(title);
    }
    if let Some(dir) = options
        .directory
        .as_deref()
        .filter(|d| !d.trim().is_empty())
    {
        builder = builder.set_directory(dir);
    }
    for (name, extensions) in options.filters.iter().flatten() {
        let refs: Vec<&str> = extensions.iter().map(String::as_str).collect();
        builder = builder.add_filter(name.as_str(), &refs);
    }
    let picked = if folder {
        builder.blocking_pick_folder()
    } else {
        builder.blocking_pick_file()
    };
    let Some(picked) = picked else {
        return Ok(None);
    };
    let path = picked
        .into_path()
        .map_err(|e| ShellError::Io(format!("picked path: {e}")))?;
    grant_picked(app, &path).map(Some)
}

#[cfg(feature = "dialog")]
fn grant_picked(app: &AppHandle<Wry>, path: &std::path::Path) -> Result<String, ShellError> {
    let canonical = std::fs::canonicalize(path)?;
    let state = app.state::<ShellState>();
    state.broker.grant_normalized(canonical)
}

#[cfg(not(feature = "dialog"))]
fn pick_blocking(
    _app: &AppHandle<Wry>,
    _options: &PickOptions,
    _folder: bool,
) -> Result<Option<String>, ShellError> {
    Err(ShellError::Unsupported(
        "the file dialog is not compiled into this build (feature dialog)".into(),
    ))
}

/// Ask the person for a file (#746). Runs off the main thread; resolves to the granted path or `null`.
#[tauri::command]
pub async fn rk_shell_pick_file(
    webview: Webview<Wry>,
    options: PickOptions,
) -> Result<Option<String>, ShellError> {
    guard_command(&webview, "rk_shell_pick_file")?;
    let app = webview.app_handle().clone();
    let options = options.without_unopened_directory(&app.state::<ShellState>().broker);
    tauri::async_runtime::spawn_blocking(move || pick_blocking(&app, &options, false))
        .await
        .map_err(|e| ShellError::Other(format!("file dialog: {e}")))?
}

/// Ask the person for a folder (#746). Runs off the main thread; resolves to the granted path or `null`.
#[tauri::command]
pub async fn rk_shell_pick_folder(
    webview: Webview<Wry>,
    options: PickOptions,
) -> Result<Option<String>, ShellError> {
    guard_command(&webview, "rk_shell_pick_folder")?;
    let app = webview.app_handle().clone();
    let options = options.without_unopened_directory(&app.state::<ShellState>().broker);
    tauri::async_runtime::spawn_blocking(move || pick_blocking(&app, &options, true))
        .await
        .map_err(|e| ShellError::Other(format!("folder dialog: {e}")))?
}

/// Set the window's fullscreen state to `on`. An explicit state, not a toggle: a stale or repeated
/// request lands in the state it names, whatever the window is in when it arrives.
#[tauri::command]
pub fn rk_shell_set_fullscreen(
    webview: Webview<Wry>,
    on: bool,
    window: Window<Wry>,
) -> Result<(), String> {
    guard_command(&webview, "rk_shell_set_fullscreen").map_err(|e| e.to_string())?;
    if !crate::lifecycle::may_change_state(
        window.app_handle(),
        window.is_visible().unwrap_or(false),
    ) {
        return Ok(());
    }
    window.set_fullscreen(on).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rk_shell_open_window(
    webview: Webview<Wry>,
    spec: WindowSpec,
    app: AppHandle<Wry>,
) -> Result<String, String> {
    guard_command(&webview, "rk_shell_open_window").map_err(|e| e.to_string())?;
    crate::windows::open(&app, &spec)
}

#[tauri::command]
pub fn rk_shell_set_tray(
    webview: Webview<Wry>,
    update: TrayUpdate,
    app: AppHandle<Wry>,
) -> Result<(), String> {
    guard_command(&webview, "rk_shell_set_tray").map_err(|e| e.to_string())?;
    crate::tray::update(&app, &update)
}

#[tauri::command]
pub fn rk_shell_set_menu_item_enabled(
    webview: Webview<Wry>,
    id: String,
    enabled: bool,
    state: State<'_, ShellState>,
) -> Result<(), String> {
    guard_command(&webview, "rk_shell_set_menu_item_enabled").map_err(|e| e.to_string())?;
    apply_menu_updates(vec![MenuItemState::new(&id).with_enabled(enabled)], &state)
}

/// Tick or untick a check menu item by id.
#[tauri::command]
pub fn rk_shell_set_menu_item_checked(
    webview: Webview<Wry>,
    id: String,
    checked: bool,
    state: State<'_, ShellState>,
) -> Result<(), String> {
    guard_command(&webview, "rk_shell_set_menu_item_checked").map_err(|e| e.to_string())?;
    apply_menu_updates(vec![MenuItemState::new(&id).with_checked(checked)], &state)
}

/// Change enabled and/or checked state for several menu items in one call (a document switch
/// updates many at once). Valid updates are applied even if others name an unknown id or a
/// non-check item; the refusals come back in one error.
#[tauri::command]
pub fn rk_shell_set_menu_state(
    webview: Webview<Wry>,
    updates: Vec<MenuItemState>,
    state: State<'_, ShellState>,
) -> Result<(), String> {
    guard_command(&webview, "rk_shell_set_menu_state").map_err(|e| e.to_string())?;
    apply_menu_updates(updates, &state)
}

/// The effect shared by the three menu-state commands, run only after each one's caller guard.
fn apply_menu_updates(updates: Vec<MenuItemState>, state: &ShellState) -> Result<(), String> {
    let items = state.menu_items.lock().unwrap_or_else(|e| e.into_inner());
    let checks = state.menu_checks.lock().unwrap_or_else(|e| e.into_inner());
    crate::menu::apply_state(&items, &checks, &updates)
}

/// `enabled = None` reads; `Some(b)` sets and returns the new status.
#[tauri::command]
pub fn rk_shell_autostart(
    webview: Webview<Wry>,
    enabled: Option<bool>,
    state: State<'_, ShellState>,
) -> Result<crate::autostart::AutostartStatus, String> {
    guard_command(&webview, "rk_shell_autostart").map_err(|e| e.to_string())?;
    match enabled {
        Some(on) => crate::autostart::set_enabled(&state.autostart, on),
        None => Ok(crate::autostart::status(&state.autostart)),
    }
}

/// macOS: open System Settings > General > Login Items (`SMAppService.openSystemSettingsLoginItems`),
/// where the user approves a login item whose autostart status is `requiresApproval`. Rejects off macOS
/// and before macOS 13.
#[tauri::command]
pub fn rk_shell_open_login_items_settings(webview: Webview<Wry>) -> Result<(), String> {
    guard_command(&webview, "rk_shell_open_login_items_settings").map_err(|e| e.to_string())?;
    crate::login_item::open_login_items_settings()
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardPayload {
    pub text: Option<String>,
    pub html: Option<String>,
    /// PNG, base64.
    pub png: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
    /// format name -> base64.
    #[serde(default)]
    pub custom: BTreeMap<String, String>,
    /// Private pasteboard name (macOS); omit for the general clipboard.
    pub board: Option<String>,
}

fn board_of(p: &Option<String>) -> Board {
    p.clone().map(Board::Named).unwrap_or(Board::General)
}

#[tauri::command]
pub fn rk_shell_clipboard_read(
    webview: Webview<Wry>,
    board: Option<String>,
    state: State<'_, ShellState>,
) -> Result<ClipboardPayload, String> {
    guard_command(&webview, "rk_shell_clipboard_read").map_err(|e| e.to_string())?;
    require(&state, Module::Clipboard).map_err(|e| e.to_string())?;
    let c = crate::clipboard::read_with(&board_of(&board), &state.clipboard_options)?;
    Ok(ClipboardPayload {
        text: c.text,
        html: c.html,
        png: c.png.map(|p| b64::encode(&p)),
        files: c.files,
        custom: c
            .custom
            .into_iter()
            .map(|(k, v)| (k, b64::encode(&v)))
            .collect(),
        board,
    })
}

#[tauri::command]
pub fn rk_shell_clipboard_write(
    webview: Webview<Wry>,
    payload: ClipboardPayload,
    state: State<'_, ShellState>,
) -> Result<(), String> {
    guard_command(&webview, "rk_shell_clipboard_write").map_err(|e| e.to_string())?;
    require(&state, Module::Clipboard).map_err(|e| e.to_string())?;
    let mut custom = BTreeMap::new();
    for (k, v) in &payload.custom {
        custom.insert(
            k.clone(),
            b64::decode(v).ok_or_else(|| format!("custom format {k} is not base64"))?,
        );
    }
    let png = match &payload.png {
        Some(s) => Some(b64::decode(s).ok_or("png is not base64")?),
        None => None,
    };
    crate::clipboard::write_from_page(
        &state.app_id,
        &board_of(&payload.board),
        ClipboardContent {
            text: payload.text,
            html: payload.html,
            png,
            files: payload.files,
            custom,
        },
    )
}

/// Copy a secret with the OS concealed/transient clipboard markers. Answers whether this OS has such markers.
/// The shell keeps only a keyed hash of what it copied, and clears it at exit if it is still there.
#[tauri::command]
pub fn clipboard_copy_secret(
    webview: Webview<Wry>,
    value: String,
    secrets: State<'_, SecretClipboard>,
    state: State<'_, ShellState>,
) -> Result<bool, String> {
    guard_command(&webview, "clipboard_copy_secret").map_err(|e| e.to_string())?;
    require(&state, Module::Clipboard).map_err(|e| e.to_string())?;
    secrets.copy(&value)?;
    Ok(rightkit_clipboard::concealed_supported())
}

/// Clear the general clipboard only if it still holds the last secret copied through
/// [`clipboard_copy_secret`]. Never overwrites newer clipboard content.
#[tauri::command]
pub fn clipboard_clear_secret(
    webview: Webview<Wry>,
    secrets: State<'_, SecretClipboard>,
    state: State<'_, ShellState>,
) -> Result<bool, String> {
    guard_command(&webview, "clipboard_clear_secret").map_err(|e| e.to_string())?;
    require(&state, Module::Clipboard).map_err(|e| e.to_string())?;
    secrets.clear()
}

/// The typed "open from clipboard" / paste result: files, then a bitmap (written to a granted temp
/// file), then text, then `{"kind":"none"}`. Blocking clipboard work runs off the UI thread.
#[tauri::command]
pub async fn rk_shell_clipboard_item(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
) -> Result<ClipboardItem, ShellError> {
    guard_command(&webview, "rk_shell_clipboard_item")?;
    blocking(move || {
        let state = app.state::<ShellState>();
        require(&state, Module::Clipboard)?;
        require(&state, Module::Broker)?;
        crate::clipboard::take_page_item(
            &state.app_id,
            &state.broker,
            &state.clipboard_dir,
            state.clipboard,
            &state.clipboard_options,
        )
    })
    .await
}

#[tauri::command]
pub async fn rk_shell_engine_call(
    webview: Webview<Wry>,
    method: String,
    params: Option<Value>,
    app: AppHandle<Wry>,
) -> Result<Value, String> {
    guard_command(&webview, "rk_shell_engine_call").map_err(|e| e.to_string())?;
    #[cfg(feature = "engine")]
    {
        // Engine calls block on the sidecar: keep them off the async executor threads.
        tauri::async_runtime::spawn_blocking(move || {
            let state = app.state::<ShellState>();
            let engine = state
                .engine
                .clone()
                .ok_or_else(|| "no engine configured".to_string())?;
            engine
                .call(&app, &method, params.unwrap_or(Value::Null))
                .map_err(|e| format!("{}: {}", e.code, crate::webview_text(&e.message)))
        })
        .await
        .map_err(|e| e.to_string())?
    }
    #[cfg(not(feature = "engine"))]
    {
        let _ = (method, params, app);
        Err("engine feature disabled".into())
    }
}

/// Engine lifecycle snapshot without marking the renderer ready.
#[tauri::command]
pub fn rk_shell_engine_status(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
) -> Result<Option<Value>, ShellError> {
    guard_command(&webview, "rk_shell_engine_status")?;
    #[cfg(feature = "engine")]
    {
        Ok(app
            .state::<ShellState>()
            .engine
            .as_ref()
            .map(|e| crate::webview_lifecycle_state(e.lifecycle())))
    }
    #[cfg(not(feature = "engine"))]
    {
        let _ = app;
        Ok(None)
    }
}

/// Tagged engine call with structured errors. Registered even without `engine`.
#[tauri::command]
pub async fn rk_shell_engine_call_tagged(
    webview: Webview<Wry>,
    method: String,
    params: Option<Value>,
    tag: Option<String>,
    app: AppHandle<Wry>,
) -> Result<Value, Value> {
    guard_command(&webview, "rk_shell_engine_call_tagged").map_err(
        |e| json!({"code": "permission_denied", "message": e.to_string(), "origin": "supervisor"}),
    )?;
    #[cfg(feature = "engine")]
    {
        tauri::async_runtime::spawn_blocking(move || {
            use crate::engine::EngineCallError;
            use tauri::Emitter;
            let engine = app.state::<ShellState>().engine.clone().ok_or_else(
                || json!({"code": "engine_not_running", "message": "no engine configured", "origin": "supervisor"}),
            )?;
            let handle = app.clone();
            engine
                .call_tagged(
                    &method,
                    params.unwrap_or(Value::Null),
                    tag,
                    std::sync::Arc::new(move |event| {
                        let _ = handle.emit(crate::EVENT_ENGINE, event);
                    }),
                )
                .map_err(|e| {
                    let error = crate::webview_call_error(EngineCallError::from(e));
                    serde_json::to_value(error).expect("serializable error")
                })
        })
        .await
        .map_err(|e| json!({"code": "internal", "message": e.to_string(), "origin": "supervisor"}))?
    }
    #[cfg(not(feature = "engine"))]
    {
        let _ = (method, params, tag, app);
        Err(
            json!({"code": "unsupported", "message": "engine feature disabled", "origin": "supervisor"}),
        )
    }
}

#[tauri::command]
pub fn rk_shell_traffic_lights(
    webview: Webview<Wry>,
    dx: f64,
    dy: f64,
    window: WebviewWindow<Wry>,
    state: State<'_, ShellState>,
) -> Result<(), ShellError> {
    guard_command(&webview, "rk_shell_traffic_lights")?;
    state.traffic.set_offset(&window, dx, dy);
    Ok(())
}

#[tauri::command]
pub fn rk_shell_quit(webview: Webview<Wry>, app: AppHandle<Wry>) -> Result<(), ShellError> {
    guard_command(&webview, "rk_shell_quit")?;
    crate::lifecycle::quit(&app);
    Ok(())
}

/// The renderer finished draining after `rightkit-shell://quit-requested`: mark the app exiting,
/// then exit. The `ExitRequested` this raises sees `exiting` and does not prompt again.
#[tauri::command]
pub fn rk_shell_finish_quit(webview: Webview<Wry>, app: AppHandle<Wry>) -> Result<(), ShellError> {
    guard_command(&webview, "rk_shell_finish_quit")?;
    crate::lifecycle::finish_quit(&app);
    Ok(())
}

/// What the host supports, for the renderer to probe once. Read-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCapabilities {
    /// `rightkit-shell://quit-requested` plus `rk_shell_finish_quit`: the host opted into the drain.
    pub quit_drain: bool,
    /// `rk_shell_notify` honours `bypassDoNotDisturb`.
    pub notify_bypass_dnd: bool,
}

/// The capabilities for a host whose quit drain is `quit_drain`.
pub fn capabilities_for(quit_drain: bool) -> ShellCapabilities {
    ShellCapabilities {
        quit_drain,
        notify_bypass_dnd: true,
    }
}

#[tauri::command]
pub fn rk_shell_capabilities(
    webview: Webview<Wry>,
    state: State<'_, ShellState>,
) -> Result<ShellCapabilities, ShellError> {
    guard_command(&webview, "rk_shell_capabilities")?;
    Ok(capabilities_for(state.quit.enabled()))
}

/// Mirror the app theme into native chrome (window appearance; tray template icons follow it).
#[tauri::command]
pub fn rk_shell_set_theme(
    webview: Webview<Wry>,
    theme: String,
    window: Window<Wry>,
) -> Result<(), String> {
    guard_command(&webview, "rk_shell_set_theme").map_err(|e| e.to_string())?;
    let t = match theme.as_str() {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        "system" => None,
        other => return Err(format!("unknown theme {other}")),
    };
    window.set_theme(t).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------------------------
// Notifications, presence / DnD, idle, path broker, recovery. These reject with the typed
// `ShellError` envelope (`{code, message}`), unlike the older string-rejecting commands above.
// ---------------------------------------------------------------------------------------------

use crate::error::ShellError;
use crate::notify::{NotificationRequest, NotifyOutcome, NotifyStatus};
use crate::presence::{AutoPrefs, Environment, PresenceState, Rect, WindowObservation};

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, ShellError> + Send + 'static,
) -> Result<T, ShellError> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| ShellError::Other(e.to_string()))?
}

/// Post a native notification. Resolves `{delivered:false, suppressed:"dnd"}` while Do-Not-Disturb
/// (manual or an automatic meeting) is in effect. Runs off the UI thread: the first call may wait on
/// the OS permission prompt.
#[tauri::command]
pub async fn rk_shell_notify(
    webview: Webview<Wry>,
    request: NotificationRequest,
    app: AppHandle<Wry>,
) -> Result<NotifyOutcome, ShellError> {
    guard_command(&webview, "rk_shell_notify")?;
    let handle = app.clone();
    let outcome = blocking(move || {
        let state = handle.state::<ShellState>();
        crate::notify::post(
            &request,
            &state.notifications,
            state.presence.effective_dnd(),
        )
    })
    .await?;
    // A frontmost app's banner is suppressed by the OS; ask for the gentler attention cue instead.
    if outcome.delivered {
        let main = app.state::<ShellState>().main_label.clone();
        if let Some(w) = shell_window(&app, &main) {
            if w.is_focused().unwrap_or(false) {
                let _ = w.request_user_attention(Some(tauri::UserAttentionType::Informational));
            }
        }
    }
    Ok(outcome)
}

/// Authorization plus what the OS reports as delivered to this app (the QA read-back).
#[tauri::command]
pub async fn rk_shell_notify_status(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
) -> Result<NotifyStatus, ShellError> {
    guard_command(&webview, "rk_shell_notify_status")?;
    blocking(move || {
        Ok(crate::notify::status(
            &app.state::<ShellState>().notifications,
        ))
    })
    .await
}

/// Remove delivered notifications by id; `None` or an empty list removes all of this app's.
#[tauri::command]
pub async fn rk_shell_notify_clear(
    webview: Webview<Wry>,
    ids: Option<Vec<String>>,
) -> Result<(), ShellError> {
    guard_command(&webview, "rk_shell_notify_clear")?;
    blocking(move || crate::notify::clear_delivered(&ids.unwrap_or_default())).await
}

#[tauri::command]
pub fn rk_shell_badge(
    webview: Webview<Wry>,
    count: i64,
    app: AppHandle<Wry>,
    state: State<'_, ShellState>,
) -> Result<u32, ShellError> {
    guard_command(&webview, "rk_shell_badge")?;
    let n = state.notifications.set_badge(count);
    if let Some(w) = shell_window(&app, &state.main_label) {
        crate::count_badge::show(&w, n)
            .map_err(|e| ShellError::Other(format!("set badge count: {e}")))?;
    }
    Ok(n)
}

#[tauri::command]
pub fn rk_shell_set_dnd(
    webview: Webview<Wry>,
    enabled: bool,
    app: AppHandle<Wry>,
    state: State<'_, ShellState>,
) -> Result<PresenceState, ShellError> {
    guard_command(&webview, "rk_shell_set_dnd")?;
    state.presence.set_manual_dnd(enabled);
    let s = state.presence.snapshot();
    let _ = tauri::Emitter::emit(&app, crate::EVENT_PRESENCE, s);
    Ok(s)
}

#[tauri::command]
pub fn rk_shell_presence(
    webview: Webview<Wry>,
    state: State<'_, ShellState>,
) -> Result<PresenceState, ShellError> {
    guard_command(&webview, "rk_shell_presence")?;
    Ok(state.presence.snapshot())
}

/// Opt in or out of the automatic controls. Turning one off clears its stale automatic state.
#[tauri::command]
pub fn rk_shell_presence_prefs(
    webview: Webview<Wry>,
    prefs: AutoPrefs,
    state: State<'_, ShellState>,
) -> Result<PresenceState, ShellError> {
    guard_command(&webview, "rk_shell_presence_prefs")?;
    state.presence.set_prefs(prefs);
    if !prefs.auto_hide_fullscreen || !prefs.auto_dnd_meetings {
        let cur = state.presence.snapshot();
        state.presence.set_auto(crate::presence::AutoState {
            hidden_for_fullscreen: cur.auto_hidden && prefs.auto_hide_fullscreen,
            dnd_for_meeting: cur.auto_dnd && prefs.auto_dnd_meetings,
        });
    }
    Ok(state.presence.snapshot())
}

/// Sample the real OS now: `{environment, windows}` (count of visible windows seen).
#[tauri::command]
pub async fn rk_shell_presence_probe(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
) -> Result<Value, ShellError> {
    guard_command(&webview, "rk_shell_presence_probe")?;
    blocking(move || {
        let name = app.state::<ShellState>().app_name.clone();
        let (env, windows) = crate::presence::detect_live(&name).map_err(ShellError::Unsupported)?;
        Ok(json!({"environment": env, "windows": windows, "supported": crate::presence::controls_supported()}))
    })
    .await
}

/// Run the detection policy over an injected observation. With `apply`, the result is reconciled
/// with the current preferences and becomes the automatic state (what the poller would do), so a
/// meeting can be simulated without a real conferencing app.
#[tauri::command]
pub fn rk_shell_presence_evaluate(
    webview: Webview<Wry>,
    monitor: Rect,
    windows: Vec<WindowObservation>,
    apply: Option<bool>,
    state: State<'_, ShellState>,
) -> Result<Value, ShellError> {
    guard_command(&webview, "rk_shell_presence_evaluate")?;
    let env: Environment = crate::presence::detect(monitor, &windows, &state.app_name);
    if apply.unwrap_or(false) {
        state
            .presence
            .apply_observation(crate::presence::reconcile(state.presence.prefs(), env));
    }
    Ok(json!({"environment": env, "state": state.presence.snapshot()}))
}

#[tauri::command]
pub fn rk_shell_idle_status(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
) -> Result<crate::idle::IdleStatus, ShellError> {
    guard_command(&webview, "rk_shell_idle_status")?;
    Ok(crate::idle::status(&app))
}

/// App-driven hide/show of the main window for the idle machine.
#[tauri::command]
pub fn rk_shell_idle_note(
    webview: Webview<Wry>,
    hidden: bool,
    suspend_after_ms: Option<u64>,
    app: AppHandle<Wry>,
) -> Result<(), ShellError> {
    guard_command(&webview, "rk_shell_idle_note")?;
    if hidden {
        crate::idle::note_hidden_after(
            &app,
            false,
            suspend_after_ms.map(std::time::Duration::from_millis),
        );
    } else {
        crate::idle::note_visible(&app);
    }
    Ok(())
}

/// Canonicalise `path` and require a broker grant (`write: true` checks a save target).
#[tauri::command]
pub fn rk_shell_path_require(
    webview: Webview<Wry>,
    path: String,
    write: Option<bool>,
    state: State<'_, ShellState>,
) -> Result<String, ShellError> {
    guard_command(&webview, "rk_shell_path_require")?;
    require(&state, Module::Broker)?;
    if write.unwrap_or(false) {
        state.broker.require_write_target(&path)
    } else {
        state.broker.require_file(&path)
    }
}

/// Reveal a granted file in the OS file manager (Finder, Explorer). The path must already be granted
/// by the path broker: an ungranted path is refused with `broker_denied` before anything runs.
#[tauri::command]
pub fn rk_shell_reveal(
    webview: Webview<Wry>,
    path: String,
    state: State<'_, ShellState>,
) -> Result<(), ShellError> {
    guard_command(&webview, "rk_shell_reveal")?;
    require(&state, Module::Broker)?;
    let granted = state.broker.require_file(&path)?;
    let normalized = crate::broker::normalize_existing_file(&granted)?;
    let scope = rightkit_child_process::reveal::PathScope::new([&normalized])
        .map_err(|e| ShellError::Io(format!("reveal scope: {e}")))?;
    rightkit_child_process::reveal::reveal(&normalized, &scope)
        .map_err(|e| ShellError::Io(format!("reveal: {e}")))
}

#[tauri::command]
pub fn rk_shell_path_revoke(
    webview: Webview<Wry>,
    path: String,
    state: State<'_, ShellState>,
) -> Result<(), ShellError> {
    guard_command(&webview, "rk_shell_path_revoke")?;
    require(&state, Module::Broker)?;
    state.broker.revoke_path(&path)
}

/// Trade a one-shot recent-file id (minted in Rust) for a grant.
#[tauri::command]
pub fn rk_shell_path_grant_recent(
    webview: Webview<Wry>,
    id: String,
    state: State<'_, ShellState>,
) -> Result<String, ShellError> {
    guard_command(&webview, "rk_shell_path_grant_recent")?;
    require(&state, Module::Broker)?;
    state.broker.grant_known(&id)
}

/// Re-grant a save-as target the app just wrote.
#[tauri::command]
pub fn rk_shell_path_regrant_saved(
    webview: Webview<Wry>,
    path: String,
    state: State<'_, ShellState>,
) -> Result<String, ShellError> {
    guard_command(&webview, "rk_shell_path_regrant_saved")?;
    require(&state, Module::Broker)?;
    state.broker.regrant_saved_target(&path)
}

/// Mint the stream URL for a granted file. `scheme` picks one of the registered stream schemes
/// (default: the first). Rejects `broker_denied` for anything not granted.
#[cfg(feature = "viewer")]
#[tauri::command]
pub fn rk_shell_stream_grant(
    webview: Webview<Wry>,
    path: String,
    scheme: Option<String>,
    state: State<'_, ShellState>,
) -> Result<Value, ShellError> {
    guard_command(&webview, "rk_shell_stream_grant")?;
    require(&state, Module::Broker)?;
    require(&state, Module::Stream)?;
    let scheme = match scheme {
        Some(requested) => {
            let requested = requested.to_ascii_lowercase();
            if state.stream_schemes.contains(&requested) {
                requested
            } else {
                return Err(ShellError::Invalid(format!(
                    "stream scheme {requested} is not registered"
                )));
            }
        }
        None => state
            .stream_scheme
            .clone()
            .ok_or_else(|| ShellError::Unsupported("no stream protocol configured".into()))?,
    };
    let id = state.broker.grant_stream(&path)?;
    let url = if cfg!(windows) {
        format!("http://{scheme}.localhost/{id}")
    } else {
        format!("{scheme}://localhost/{id}")
    };
    Ok(json!({"id": id, "url": url}))
}

/// Grant the site root of a document the person already opened, and return the base URL the
/// document's `<base href>` uses: `{token, root, baseUrl}`.
#[cfg(feature = "viewer")]
#[tauri::command]
pub fn rk_shell_site_grant(
    webview: Webview<Wry>,
    document: String,
    state: State<'_, ShellState>,
) -> Result<Value, ShellError> {
    guard_command(&webview, "rk_shell_site_grant")?;
    require(&state, Module::Broker)?;
    require(&state, Module::Stream)?;
    let scheme = state
        .site_scheme
        .clone()
        .ok_or_else(|| ShellError::Unsupported("no site protocol configured".into()))?;
    let grant = crate::site::grant_document_site(&state.broker, &document, &state.site_policy)?;
    Ok(json!({
        "token": grant.token,
        "root": crate::broker::path_to_string(&grant.root),
        "baseUrl": crate::site::site_base_url(&scheme, &grant.token),
    }))
}

/// Revoke a site-root token when its tab closes. Its URLs stop serving at once and never revive.
#[cfg(feature = "viewer")]
#[tauri::command]
pub fn rk_shell_site_revoke(
    webview: Webview<Wry>,
    token: String,
    state: State<'_, ShellState>,
) -> Result<(), ShellError> {
    guard_command(&webview, "rk_shell_site_revoke")?;
    require(&state, Module::Broker)?;
    state.broker.revoke_site_root(&token)
}

fn recovery_of(state: &ShellState) -> Result<&crate::recovery::RecoveryStore, ShellError> {
    require(state, Module::Recovery)?;
    require(state, Module::Broker)?;
    state
        .recovery
        .as_ref()
        .ok_or_else(|| ShellError::Unsupported("setup recovery is not configured".into()))
}

#[tauri::command]
pub fn rk_shell_recovery_save(
    webview: Webview<Wry>,
    snapshot: String,
    state: State<'_, ShellState>,
) -> Result<(), ShellError> {
    guard_command(&webview, "rk_shell_recovery_save")?;
    recovery_of(&state)?.save(&snapshot, &state.broker)
}

#[tauri::command]
pub fn rk_shell_recovery_load(
    webview: Webview<Wry>,
    state: State<'_, ShellState>,
) -> Result<Option<String>, ShellError> {
    guard_command(&webview, "rk_shell_recovery_load")?;
    recovery_of(&state)?.load(&state.broker)
}

#[tauri::command]
pub fn rk_shell_recovery_clear(
    webview: Webview<Wry>,
    state: State<'_, ShellState>,
) -> Result<(), ShellError> {
    guard_command(&webview, "rk_shell_recovery_clear")?;
    recovery_of(&state)?.clear()
}

#[cfg(test)]
mod secret_guard_tests {
    /// An app reaches these two only through the shell's handler, so each asks the caller policy before anything else.
    #[test]
    fn both_secret_clipboard_commands_ask_the_caller_policy_first() {
        let source = include_str!("commands.rs");
        for name in ["clipboard_copy_secret", "clipboard_clear_secret"] {
            let body = source
                .split_once(&format!("pub fn {name}("))
                .and_then(|(_, rest)| rest.split_once('{'))
                .map(|(_, body)| body.trim_start());
            let guard = format!("guard_command(&webview, \"{name}\")");
            assert!(body.is_some_and(|body| body.starts_with(&guard)), "{name}");
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_picker_starts_in_no_network_folder_that_holds_nothing_opened() {
        let broker = crate::broker::PathBroker::default();
        let kept = |dir: &str| {
            let options = super::PickOptions {
                directory: Some(dir.into()),
                ..Default::default()
            };
            options.without_unopened_directory(&broker).directory
        };
        assert_eq!(kept(r"\\server\share"), None);
        assert_eq!(kept("//server/share"), None);
        assert_eq!(kept("file://server/share"), None);
        let local = std::env::temp_dir().to_string_lossy().into_owned();
        assert_eq!(kept(&local), Some(local));
    }

    #[test]
    fn the_exempt_commands_own_url_policy_binds_every_caller() {
        use crate::commands::{external_url_shape_allowed, MAX_EXTERNAL_URL_BYTES};
        assert!(external_url_shape_allowed("https://example.com/a?b=c"));
        assert!(external_url_shape_allowed("mailto:a@example.com"));
        assert!(!external_url_shape_allowed("https://example.com/\nHost: x"));
        assert!(!external_url_shape_allowed("https://example.com/\u{0}"));
        let long = format!("https://example.com/{}", "a".repeat(MAX_EXTERNAL_URL_BYTES));
        assert!(!external_url_shape_allowed(&long));
        // The scheme allowlist (`opener::open_checked`) is the other half.
        for refused in [
            "file:///C:/x",
            "javascript:alert(1)",
            "data:text/html,x",
            "ms-settings:",
        ] {
            assert!(!crate::nav::external_scheme_allowed(refused), "{refused}");
        }
    }
}
