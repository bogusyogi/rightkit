use super::*;

#[test]
fn a_program_beside_this_executable_is_found_there() {
    let exe = std::env::current_exe().expect("test executable");
    let file = exe.file_name().and_then(|n| n.to_str()).expect("name");
    let program = file
        .strip_suffix(std::env::consts::EXE_SUFFIX)
        .expect("suffix");
    let package = tauri::PackageInfo {
        name: "synthetic".to_string(),
        version: "0.0.0".parse().expect("version"),
        authors: "",
        description: "",
        crate_name: "synthetic",
    };
    assert_eq!(bundled_program_path(program, &package).expect("path"), exe);
    assert!(bundled_program_path("../engine", &package).is_err());
}
