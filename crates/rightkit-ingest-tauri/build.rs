//! On Windows, Tauri's window stack imports `TaskDialogIndirect`, which only Common Controls v6 has. An
//! application gets the manifest that asks for it from `tauri-build`; this package's test programs have
//! none and end before `main` with `STATUS_ENTRYPOINT_NOT_FOUND` (0xC0000139). Link arguments from a
//! build script reach only this package's own programs, never a host app.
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
