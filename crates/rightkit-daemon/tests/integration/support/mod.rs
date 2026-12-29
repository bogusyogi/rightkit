//! The programs the tests start, one test target each (`tests/programs/`), so `--tests` builds them.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// The program `name`, looked up once: a build that ends meanwhile cannot change it during a test.
pub fn program(name: &str) -> PathBuf {
    static FOUND: Mutex<BTreeMap<String, PathBuf>> = Mutex::new(BTreeMap::new());
    let mut found = FOUND
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    found
        .entry(name.to_string())
        .or_insert_with(|| newest(name))
        .clone()
}

/// The newest build of the test target `name`. Cargo puts it beside this test program (`deps/`) or,
/// where every target has a folder of its own, in `<package>/<hash>/out/`.
fn newest(name: &str) -> PathBuf {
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
        .unwrap_or_else(|| panic!("cargo test --tests builds the {name} target"))
}
