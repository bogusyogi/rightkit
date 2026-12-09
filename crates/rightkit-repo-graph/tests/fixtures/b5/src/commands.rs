#[tauri::command]
pub fn get_status() -> String {
    String::from("ok")
}
