//! `build_info` command: which build is running (version, channel, commit,
//! date). Reads compile-time constants only, so it works while locked.
use rightkit_mail_engine::build_info::BuildInfo;

#[tauri::command]
pub async fn build_info() -> BuildInfo {
    (rightkit_mail_engine::host::host().build)()
}
