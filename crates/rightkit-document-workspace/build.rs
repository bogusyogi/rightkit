//! On Windows, Tauri's window stack imports `TaskDialogIndirect`, which only Common Controls v6 has. An
//! application gets that manifest from `tauri-build`; a Cargo test binary has none and dies before `main`
//! with `STATUS_ENTRYPOINT_NOT_FOUND`. This embeds it in this package's own binaries, never in a host app, and only with `tauri-host`.
//! With `tauri-host` it also publishes the command names to a dependent's build script.

#[path = "src/command_list.rs"]
mod command_list;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/command_list.rs");
    if std::env::var_os("CARGO_FEATURE_TAURI_HOST").is_some() {
        println!(
            "cargo:commands={}:{}",
            command_list::GROUP,
            command_list::COMMANDS.join(",")
        );
    }
    let windows_msvc = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|v| v == "windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|v| v == "msvc");
    if windows_msvc && std::env::var_os("CARGO_FEATURE_TAURI_HOST").is_some() {
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
        );
    }
}
