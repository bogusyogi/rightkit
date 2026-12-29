fn main() {
    // Development, and the unpublished dev entry, use a separately supplied engine without a staged bundle.
    if tauri_build::is_dev() || std::env::var_os("CARGO_FEATURE_SEPARATE_ENGINE").is_some() {
        let config = r#"{"bundle":{"externalBin":null}}"#;
        std::env::set_var("TAURI_CONFIG", config);
        println!("cargo:rustc-env=TAURI_CONFIG={config}");
    }
    tauri_build::build()
}
