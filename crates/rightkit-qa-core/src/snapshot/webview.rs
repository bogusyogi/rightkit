#[cfg(any(windows, target_os = "macos"))]
use crate::util::Error;
use crate::util::{err, Result};
use std::path::PathBuf;

pub(super) fn identifier_ok(identifier: &str) -> bool {
    let id = identifier.trim();
    !id.is_empty()
        && id.len() <= 128
        && id != "."
        && id != ".."
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

#[cfg(windows)]
pub(super) fn roots(identifier: &str) -> Result<Vec<(PathBuf, bool)>> {
    if !identifier_ok(identifier) {
        return err(format!(
            "app_identifier {identifier:?} is not one folder name"
        ));
    }
    let leaked: &'static str = Box::leak(identifier.trim().to_string().into_boxed_str());
    let id = rightkit_fs::app_dirs::AppId::new(leaked, None);
    let options = rightkit_fs::app_dirs::Options::current().dev(false);
    let dirs = rightkit_fs::app_dirs::AppDirs::resolve_with_options(id, &options).map_err(|e| {
        Error(format!(
            "cannot resolve the local data folder of {identifier}: {e}"
        ))
    })?;
    Ok(vec![(dirs.local.join("EBWebView"), false)])
}

#[cfg(target_os = "macos")]
pub(super) fn roots(identifier: &str) -> Result<Vec<(PathBuf, bool)>> {
    if !identifier_ok(identifier) {
        return err(format!(
            "app_identifier {identifier:?} is not one folder name"
        ));
    }
    let id = identifier.trim();
    let home = rightkit_fs::account_home()
        .map_err(|e| Error(format!("cannot resolve the account home for {id}: {e}")))?;
    let library = home.join("Library");
    let cookies = format!("{id}.binarycookies");
    let mut roots = vec![
        (library.join("WebKit").join(id), false),
        (library.join("Caches").join(id).join("WebKit"), false),
        (library.join("HTTPStorages").join(id), false),
        (library.join("HTTPStorages").join(&cookies), true),
    ];
    let container = library.join("Containers").join(id);
    if container.is_dir() {
        let inner = container.join("Data").join("Library");
        roots.push((inner.join("WebKit"), false));
        roots.push((inner.join("Caches").join(id).join("WebKit"), false));
        roots.push((inner.join("HTTPStorages").join(id), false));
        roots.push((inner.join("HTTPStorages").join(&cookies), true));
        roots.push((inner.join("Cookies").join(&cookies), true));
    }
    Ok(roots)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(super) fn roots(identifier: &str) -> Result<Vec<(PathBuf, bool)>> {
    let _ = identifier_ok(identifier);
    err("webview storage is covered on Windows and macOS only")
}
