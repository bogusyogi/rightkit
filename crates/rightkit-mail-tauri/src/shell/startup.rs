//! What an entry point of the app may add to a start, and what it may ask about the app's own
//! data. The released app passes [`NoExtension`], which adds nothing and holds nothing.
//!
//! The data questions read the mail host, so `host::install` comes first.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use rightkit_tauri_shell::instance::{arbitrate, Arbitration};
use rightkit_tauri_shell::single_instance::SingleInstanceGuard;

use rightkit_mail_engine::data_move::{self, Start};
use rightkit_mail_engine::host::host;

use super::{move_window, ShellConfig};

/// Whether the app may change anything outside its own files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutsideEffects {
    Allowed,
    Held,
}

/// How the window is shown, when the entry point decides it.
#[derive(Debug, Clone, Copy)]
pub struct Presentation {
    /// Never brought to the front, and no native box that would wait for a person.
    pub hidden: bool,
}

pub trait StartupExtension {
    /// Add to the app's builder.
    fn attach(&self, builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry>;

    fn presentation(&self) -> Option<Presentation> {
        None
    }

    fn outside_effects(&self) -> OutsideEffects {
        OutsideEffects::Allowed
    }

    /// When given, a second launch gets this as a notification: its arguments are not delivered
    /// and the window is not brought up.
    fn second_launch_notice(&self) -> Option<&'static str> {
        None
    }
}

/// The released app.
pub struct NoExtension;

impl StartupExtension for NoExtension {
    fn attach(&self, builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
        builder
    }
}

static PRESENTATION: OnceLock<Presentation> = OnceLock::new();
static SECOND_LAUNCH_NOTICE: OnceLock<&'static str> = OnceLock::new();

/// Take the extension's choices. First thing in `run`: the hold has to be in force before
/// anything opens a store or starts the core.
pub(super) fn choose(prefix: &str, extension: &dyn StartupExtension) {
    if extension.outside_effects() == OutsideEffects::Held {
        rightkit_mail_engine::outside::hold();
    }
    if let Some(presentation) = extension.presentation() {
        if PRESENTATION.set(presentation).is_err() {
            eprintln!("[{prefix}] the window presentation was already chosen; the first stays");
        }
        rightkit_tauri_shell::lifecycle::set_owner_reveal(reveal);
    }
    if let Some(notice) = extension.second_launch_notice() {
        if SECOND_LAUNCH_NOTICE.set(notice).is_err() {
            eprintln!("[{prefix}] the second-launch notice was already chosen; the first stays");
        }
    }
}

pub(super) fn hidden() -> bool {
    PRESENTATION.get().is_some_and(|p| p.hidden)
}

/// The shell's window policy: hidden, and in the background.
fn reveal() -> (bool, bool) {
    (hidden(), hidden())
}

pub(super) fn second_launch_notice() -> Option<&'static str> {
    SECOND_LAUNCH_NOTICE.get().copied()
}

/// `Ok` only when the data folder can be used as it is: no move or first upgrade is pending.
pub fn ready() -> Result<(), String> {
    match data_move::check()? {
        Start::Use | Start::OldLeft(_) => Ok(()),
        Start::Move(_) | Start::Prepare => Err(format!(
            "your mail has not been moved and prepared yet; open {} once first",
            host().identity.product_name
        )),
    }
}

/// Keeps the previous version of the app from running while it lives.
pub struct PreviousAppHold {
    _guard: SingleInstanceGuard,
}

pub fn hold_previous_app(config: &ShellConfig) -> Result<PreviousAppHold, String> {
    move_window::claim(config).map(|_guard| PreviousAppHold { _guard })
}

/// Both instance names: neither this app nor the previous version can start while it lives.
pub struct InstanceHold {
    _current: Box<dyn std::any::Any>,
    _previous: PreviousAppHold,
}

pub fn hold_single_instance(config: &ShellConfig) -> Result<InstanceHold, String> {
    let current: Box<dyn std::any::Any> = match arbitrate(
        config.instance_id,
        host().identity.app_version,
        Arc::new(|_| {}),
    ) {
        Arbitration::Primary(hosted) => Box::new(hosted),
        Arbitration::Secondary => {
            return Err(format!("{} is running", host().identity.product_name))
        }
        Arbitration::Unavailable(reason) => {
            return Err(format!("single-instance arbitration unavailable: {reason}"))
        }
        Arbitration::InvalidAppId(reason) => return Err(format!("invalid app id: {reason}")),
    };
    Ok(InstanceHold {
        _current: current,
        _previous: hold_previous_app(config)?,
    })
}

/// The database key as it is stored. Never creates one.
pub fn data_key() -> Result<String, String> {
    let key = rightkit_mail_engine::credentials::read_named_result(host().credentials.db_key)?
        .ok_or("there is no database key")?;
    if rightkit_mail_engine::credentials::db_key_change_pending()? {
        return Err("a database key change is unfinished".to_string());
    }
    Ok(key)
}

/// The database's file name inside the data folder.
pub fn database_file() -> &'static str {
    host().files.database
}

/// The time of the newest queued message, label change or local draft change in `root`, a copy of a data folder, or
/// 0 when it holds none; `None` when it cannot be read. Read without the core, so nothing in the copy is sent or synced.
pub fn newest_work(root: &Path) -> Option<i64> {
    let database = root.join(database_file());
    if !database.is_file() {
        return None;
    }
    let conn = rightkit_mail_store::db::open_keyed(&database, &data_key().ok()?).ok()?;
    rightkit_mail_store::db::newest_user_work_ms(&conn).ok()
}

/// The folder that holds the database.
pub fn data_folder() -> PathBuf {
    rightkit_mail_store::db::data_dir()
}

/// Where the private test entry point records a session and the way back from it.
pub fn recovery_folder(config: &ShellConfig) -> PathBuf {
    data_folder().with_file_name(config.recovery_folder_name)
}

/// Whether such a session ended without putting the data back: its record is still there. No
/// answer counts as yes, so nothing is sent from data that may be the session's copy.
pub(super) fn session_unrestored(config: &ShellConfig) -> bool {
    // `rightkit-qa-host` writes this file before it moves any data and removes it last.
    !matches!(
        recovery_folder(config).join("manifest.json").try_exists(),
        Ok(false)
    )
}

/// Every folder the app writes: the data folder, the previous version's while its mailbox is
/// still to be moved or prepared, and on macOS the web view's and the URL loader's folders.
pub fn data_roots() -> Vec<PathBuf> {
    let data = data_folder();
    let mut roots = vec![data.clone()];
    // An unreadable record counts as not moved: one folder more is the safe answer.
    let moved = matches!(data_move::carried_over_at(), Ok(Some(_)))
        && data.join(data_move::PREPARED).exists();
    if !moved {
        roots.extend(data_move::previous_folder());
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = rightkit_fs::app_dirs::user_dirs::home() {
        let library = home.join("Library");
        for kind in ["WebKit", "Caches", "HTTPStorages"] {
            roots.push(library.join(kind).join(host().identity.bundle_id));
        }
    }
    roots
}
