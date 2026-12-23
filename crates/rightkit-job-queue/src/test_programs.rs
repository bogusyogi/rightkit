#![cfg(any(feature = "supervisor", feature = "service"))]
//! The programs under `tests/support`, which the unit tests start as real child processes.
//!
//! They are test targets without a harness, because `cargo test --tests` builds those and builds
//! no examples.

use std::path::PathBuf;

/// The newest build of the test target `name`. Cargo puts it beside this test program or, where
/// every target has a folder of its own, in `<package>/<hash>/out`.
pub(crate) fn path(name: &str) -> PathBuf {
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
    let prefix = format!("{name}-");
    folders
        .iter()
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| stem.starts_with(&prefix))
                && path.extension() == exe.extension()
        })
        .max_by_key(|path| path.metadata().and_then(|data| data.modified()).ok())
        .unwrap_or_else(|| panic!("no test target {name}: cargo test --tests builds it"))
}
