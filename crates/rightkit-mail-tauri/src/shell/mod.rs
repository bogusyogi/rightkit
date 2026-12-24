//! The desktop shell of the mail app: start-up order and refusals, the data-move window, data
//! roots and instance holds, mailto and second launch, the updater, logs, legal receipt and
//! preference services, and the window icon and WebView2 profile.
//!
//! The app supplies one [`ShellConfig`]: its names, copy, page, window labels, hosts and callbacks.

mod desktop;
mod legal;
mod move_window;
mod plugin;
mod run;
mod services;
pub(crate) mod settings;
pub mod startup;
mod window;

use rightkit_mail_engine::host::MailHostConfig;

pub use legal::LegalConfig;
pub use plugin::MenuConfig;
/// The hosts an update check may go to; an app's `plugins.updater.endpoints` must name one.
pub use rightkit_license::suite_api::update_check_hosts;

/// The hosts the shared mail and workspace screens load images from (contact photos, Drive thumbnails). An app's
/// content security policy lists them under `img-src`.
pub const IMAGE_HOSTS: [&str; 5] = [
    "lh3.googleusercontent.com",
    "lh4.googleusercontent.com",
    "lh5.googleusercontent.com",
    "lh6.googleusercontent.com",
    "drive.google.com",
];
pub use run::run;
pub use services::UpdateConfig;
pub use settings::SettingsConfig;

/// Everything the app tells this shell. It is the app's only copy of it.
pub struct ShellConfig {
    /// The single-instance service id: lowercase letters, digits and hyphens.
    pub instance_id: &'static str,
    /// Reserved argv prefix of the restart helper (`rightkit_tauri_shell::relaunch`).
    pub relaunch_flag: &'static str,
    /// The app window.
    pub main_label: &'static str,
    /// The folder beside the data folder where the private test entry point records a session.
    pub recovery_folder_name: &'static str,
    /// The mail host, installed before anything reads it.
    pub host: fn() -> MailHostConfig,
    /// The app's embedded config and front end (`tauri::generate_context!`). Called once.
    pub context: fn() -> tauri::Context<tauri::Wry>,
    /// The product name the shell shows.
    pub app_name: &'static str,
    pub tray: fn() -> rightkit_tauri_shell::TraySpec,
    pub menu: MenuConfig,
    /// Toast AppUserModelID. Must match the installer/Start-menu shortcut.
    pub toast_app_id: &'static str,
    /// The event carrying a `mailto:` URL to the renderer.
    pub mailto_event: &'static str,
    /// The tray menu id of "Compose"; a click reveals the window.
    pub tray_compose_id: &'static str,
    /// macOS traffic-light inset. Unused elsewhere.
    pub traffic_light_inset: (f64, f64),
    /// The notification shown when an agent asks for approval. Fixed text, never mail content.
    pub approval_title: &'static str,
    pub approval_body: &'static str,
    /// The `build` value written into renderer log lines.
    pub log_build: &'static str,
    pub data_move: DataMoveWindow,
    pub copy: ShellCopy,
    pub settings: SettingsConfig,
    pub legal: LegalConfig,
    pub updates: UpdateConfig,
}

/// The progress window of a data move.
pub struct DataMoveWindow {
    /// The page's scheme and the window's label. No capability may name it, so it has no app
    /// commands.
    pub label: &'static str,
    pub inner_size: (f64, f64),
    /// The whole page for a status line. The line must be in an element with the id `status`.
    pub page: fn(&str) -> String,
}

/// The text the person reads in the start-up boxes and the data-move window.
pub struct ShellCopy {
    /// Title of the box when the app cannot start.
    pub could_not_start: &'static str,
    /// What the user does next; the reason itself comes before it.
    pub startup_help: &'static str,
    /// An interrupted test session still holds the data.
    pub session_unrestored: &'static str,
    /// After the reason the data folder was refused.
    pub nothing_deleted: &'static str,
    /// Before the reason the mail engine did not start.
    pub engine_not_started: &'static str,
    /// The previous version is running.
    pub quit_old: &'static str,
    /// The data-move status, from the size of the database.
    pub moving: fn(&str) -> String,
    /// The data-move status while the database is prepared.
    pub preparing: &'static str,
    pub move_failed_title: &'static str,
    /// After the reason the move failed.
    pub move_failed_footer: &'static str,
    pub old_left_title: &'static str,
}
