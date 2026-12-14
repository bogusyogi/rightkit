// The storage scenarios (src/door.rs) host a real Tauri window on Linux, which needs the context tauri-build
// writes. Windows and macOS builds host no window, so there is nothing to generate for them.
fn main() {
    #[cfg(target_os = "linux")]
    tauri_build::build();
}
