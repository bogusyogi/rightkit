use std::fs;
use std::path::PathBuf;

fn main() {
    let marker = std::env::var_os("BP_MARKER_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("build_marker.produced"));
    if let Some(parent) = marker.parent() {
        if fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    if fs::write(&marker, b"build script ran").is_err() {
        return;
    }
}
