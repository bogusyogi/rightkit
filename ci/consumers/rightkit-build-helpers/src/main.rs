use rightkit_build_helpers::{env, tauri, windows};

fn main() {
    let folder = std::env::temp_dir().join(format!(
        "rightkit-build-helpers-consumer-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let manifest = folder.join("app.manifest");
    std::fs::write(&manifest, "<assembly/>").unwrap();
    assert_eq!(windows::read_manifest(&manifest).unwrap(), "<assembly/>");
    std::fs::remove_dir_all(&folder).unwrap();

    let before = env::tauri_config();
    tauri::relax_foreign_target_bundle();
    assert_eq!(env::tauri_config(), before);
    println!("rightkit-build-helpers consumer: ok");
}
