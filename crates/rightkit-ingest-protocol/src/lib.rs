//! Wire types for the line-delimited JSON protocol between the Tauri shell and
//! the engine sidecar of a desktop ingestion app.
//!
//! Wire types carry no logic. The app's TypeScript contract mirrors every serde name here.
//!
//! The crate also owns the one `app_data_root()` chain that the shell and the engine must agree on,
//! and [`host`], the names the app supplies.

mod conversions;
mod engine;
pub mod host;
pub mod license;
mod model_store;
mod paths;
mod persisted;
mod runtime_paths;
pub mod text;
mod types;

pub use engine::*;
pub use model_store::*;
pub use paths::{
    app_data_root, app_data_root_for, download_dir, isolate_user_folders, models_root_override,
    pin_app_data_root, release_app_data_root, suite_root_override, use_real_user_folders,
};
pub use persisted::{read_persisted_settings, settings_from_values};
pub use runtime_paths::{
    default_settings, deno_binary_name, exe_name, ffmpeg_binary_name, pdfium_library_name,
    tls_client_library_name, ytdlp_binary_name,
};
pub use types::*;

#[cfg(test)]
mod tests;
