//! The shell: the window, and the commands the frontend may call.

use rightapp_protocol::APP_ID;

/// Which update channel this build follows. A build reads it from the variable rightkit.json names under "env",
/// so the gate passes it to the build and keys every result on its value.
const UPDATE_CHANNEL: Option<&str> = option_env!("RIGHTAPP_UPDATE_CHANNEL");

#[tauri::command]
fn about() -> String {
    format!("{APP_ID} ({})", UPDATE_CHANNEL.unwrap_or("stable"))
}

pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![about])
        .run(tauri::generate_context!())
        .expect("the application runs");
}
