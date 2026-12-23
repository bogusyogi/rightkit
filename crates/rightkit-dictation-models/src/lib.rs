//! Desktop model download, verification, archive installation, activation, and cleanup.

pub mod ane_cache_prune;
pub mod archive_install;
mod confined_remove;
pub mod install_flow;
pub mod local_model_status;
pub mod model_download_grant;
pub mod model_fetch;
pub mod model_flow;
pub mod model_paths;
pub mod model_update_prompt;
pub mod resumable_download;
pub mod retired_model_cleanup;
pub mod shared;
pub mod ultra_model;
pub mod whisper_model;

pub use rightkit_dictation_telemetry::{app_paths, system_identity, telemetry};
