//! On Windows, Tauri's window stack imports `TaskDialogIndirect`, which only Common Controls v6 has. An
//! application gets that manifest from `tauri-build`; a Cargo test binary has none and dies before `main`
//! with `STATUS_ENTRYPOINT_NOT_FOUND`. This embeds it in this package's own binaries, never in a host app.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let windows_msvc = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|v| v == "windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|v| v == "msvc");
    if windows_msvc {
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
        );
    }
}
