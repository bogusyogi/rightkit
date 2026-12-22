//! App lock: the start-up verification the shell runs before the engine starts, and the four lock
//! commands. The product name in the OS prompts comes from the mail host.

use rightkit_app_lock::flow::{self, LockTransport, Methods};
use rightkit_app_lock::{
    native_available, startup_runtime, verify_user, AppLockStatus, LockPreference,
};
use rightkit_mail_engine::engine::{
    forward, Engine, EngineError, EngineTransport, LOCK_GENERATION, LOCK_STATUS, SET_LOCK,
    SET_LOCK_ENABLED,
};
use rightkit_mail_engine::host::host;
use rightkit_mail_engine::lock::{is_enabled, lock_preference};
use rightkit_mail_engine::run_blocking;

use crate::MailTauriConfig;

/// The outcome of the start-up verification.
pub struct StartupLock {
    /// Start the engine locked (`rightkit_mail_engine::ipc::start`).
    pub locked: bool,
    /// What [`MailTauriConfig::startup_lock`] answers while the engine cannot be asked.
    pub status: AppLockStatus,
}

/// Ask the OS to verify the user when the stored preference calls for it. `Ok(true)` lets the
/// caller open mail. A disabled lock needs no verification; an unreadable preference is an error,
/// never a pass, and shows no prompt.
pub fn verify_stored_lock() -> Result<bool, String> {
    verify(&lock_preference())
}

fn verify(preference: &LockPreference) -> Result<bool, String> {
    let product = host().identity.product_name;
    match preference {
        LockPreference::Disabled => Ok(true),
        LockPreference::Enabled => verify_user(&format!("Unlock {product}")),
        LockPreference::Unreadable(error) => Err(format!(
            "The app-lock setting could not be read, so {product} stays locked: {error}"
        )),
    }
}

/// The verification of [`verify_stored_lock`] as the start of the app needs it. Call after
/// `host::install` and before the engine starts.
pub fn verify_at_startup() -> StartupLock {
    let preference = lock_preference();
    let enabled = !matches!(preference, LockPreference::Disabled);
    let verified = verify(&preference);
    let locked = enabled && !matches!(verified, Ok(true));
    StartupLock {
        locked,
        status: startup_runtime(enabled, verified).status(),
    }
}

/// The product name is the one in the verification prompts ("Unlock ...", "Enable ... app lock").
pub(crate) fn methods() -> Methods<'static> {
    Methods {
        product: host().identity.product_name,
        set_lock: SET_LOCK,
        lock_generation: LOCK_GENERATION,
        set_lock_enabled: SET_LOCK_ENABLED,
    }
}

/// The engine transport as the flow's `LockTransport`: the same call, the error as the message a
/// command returns to the frontend.
pub(crate) struct EngineLock<'a>(pub(crate) &'a dyn EngineTransport);

impl LockTransport for EngineLock<'_> {
    fn call(&self, method: &str, params: serde_json::Value) -> Result<serde_json::Value, String> {
        self.0
            .call(method, params)
            .map_err(EngineError::into_message)
    }
}

/// Verify with the main window as the Windows Hello owner so the prompt is parented to (and shown
/// above) the app. Falls back to the ownerless prompt when no window handle exists. Other
/// platforms ignore the handle.
fn verify_user_for_window(
    app: &tauri::AppHandle,
    main_label: &str,
    reason: &str,
) -> Result<bool, String> {
    #[cfg(target_os = "windows")]
    let hwnd = tauri::Manager::get_webview_window(app, main_label)
        .and_then(|w| w.hwnd().ok())
        .map(|h| h.0 as isize);
    #[cfg(not(target_os = "windows"))]
    let hwnd = {
        let _ = (app, main_label);
        None
    };
    rightkit_app_lock::verify_user_for_window(hwnd, reason)
}

/// The status poll. It is an engine call (`ui.lock_status`): in process mode the lock runtime
/// lives in the engine process. When the engine cannot be asked (it is restarting), the answer is
/// the last status it gave, which is also what a replacement engine starts from.
#[tauri::command]
pub async fn app_lock_status(
    config: tauri::State<'_, MailTauriConfig>,
    engine: tauri::State<'_, Engine>,
) -> Result<AppLockStatus, String> {
    let asked = forward(&engine, LOCK_STATUS, serde_json::json!({}))
        .await
        .and_then(|v| serde_json::from_value::<AppLockStatus>(v).map_err(|e| e.to_string()));
    Ok(match asked {
        Ok(status) => status,
        // Without asking the engine: the last answer the shell heard, else the start-up one.
        Err(_) => {
            rightkit_mail_engine::ipc::last_known_lock_status().unwrap_or_else(config.startup_lock)
        }
    })
}

/// Verification, the credential store and the DB mutexes all block, so the
/// three transition commands run on the blocking pool. The OS prompt runs here
/// in the shell; the open, lock and flag changes are engine calls
/// (`rightkit_app_lock::flow`, the engine's `engine_api::lock`).
fn shell_hooks<'a>(app_handle: &'a tauri::AppHandle, main_label: &'static str) -> flow::Shell<'a> {
    flow::Shell {
        is_enabled: Box::new(is_enabled),
        available: Box::new(native_available),
        verify: Box::new(move |reason| verify_user_for_window(app_handle, main_label, reason)),
    }
}

#[tauri::command]
pub async fn set_app_lock_enabled(
    app_handle: tauri::AppHandle,
    config: tauri::State<'_, MailTauriConfig>,
    engine: tauri::State<'_, Engine>,
    enabled: bool,
) -> Result<AppLockStatus, String> {
    let transport = engine.transport();
    let main_label = config.main_label;
    run_blocking("set_app_lock_enabled", move || {
        flow::set_enabled(
            &EngineLock(&*transport),
            &methods(),
            &shell_hooks(&app_handle, main_label),
            enabled,
        )
    })
    .await?
}

#[tauri::command]
pub async fn unlock_app(
    app_handle: tauri::AppHandle,
    config: tauri::State<'_, MailTauriConfig>,
    engine: tauri::State<'_, Engine>,
) -> Result<AppLockStatus, String> {
    let transport = engine.transport();
    let main_label = config.main_label;
    run_blocking("unlock_app", move || {
        flow::unlock(
            &EngineLock(&*transport),
            &methods(),
            &shell_hooks(&app_handle, main_label),
        )
    })
    .await?
}

#[tauri::command]
pub async fn lock_app(engine: tauri::State<'_, Engine>) -> Result<AppLockStatus, String> {
    let transport = engine.transport();
    run_blocking("lock_app", move || {
        flow::lock(&EngineLock(&*transport), &methods())
    })
    .await?
}
