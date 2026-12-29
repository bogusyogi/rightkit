fn main() {
    // Debug builds can use a separately supplied engine without a staged bundle.
    if tauri_build::is_dev() || std::env::var("PROFILE").as_deref() == Ok("debug") {
        let config = r#"{"bundle":{"externalBin":null}}"#;
        std::env::set_var("TAURI_CONFIG", config);
        println!("cargo:rustc-env=TAURI_CONFIG={config}");
    }
    tauri_build::build()
}
