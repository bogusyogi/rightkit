//! The server process the tests start.

use std::path::PathBuf;

/// The newest build of the test target `example_server_program`. Cargo puts it beside this test program (`deps/`) or, where
/// every target has a folder of its own, in `<package>/<hash>/out/`.
pub fn example_bin() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let own = exe.parent().unwrap();
    let mut folders = vec![own.to_path_buf()];
    if own.ends_with("out") {
        let package = own.parent().unwrap().parent().unwrap();
        folders.extend(
            std::fs::read_dir(package)
                .unwrap()
                .filter_map(Result::ok)
                .map(|entry| entry.path().join("out")),
        );
    }
    folders
        .iter()
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_stem()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("example_server_program-"))
                && path.extension() == exe.extension()
        })
        .max_by_key(|path| path.metadata().and_then(|data| data.modified()).ok())
        .expect("cargo test --tests builds the example_server_program target")
}
