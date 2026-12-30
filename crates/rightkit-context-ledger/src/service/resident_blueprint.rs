use super::*;

pub fn shared_runtime_root() -> Option<PathBuf> {
    let kind = crate::paths::SHARED_RUNTIME_DIR.filter(|kind| !kind.is_empty())?;
    let state = crate::paths::state_root();
    let vendor = state.parent()?.parent()?;
    Some(vendor.join("shared").join("tools").join(kind))
}

#[cfg(unix)]
pub fn not_writable_by_others(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o022 == 0)
}

#[cfg(not(unix))]
pub fn not_writable_by_others(_path: &Path) -> bool {
    true
}

pub fn shared_runtime_version_dir(exe: &Path) -> Option<PathBuf> {
    let root = std::fs::canonicalize(shared_runtime_root()?).ok()?;
    let real = std::fs::canonicalize(exe).ok()?;
    let version_dir = real.parent()?;
    let named = version_dir.file_name().is_some_and(|name| !name.is_empty());
    if named
        && version_dir.parent() == Some(root.as_path())
        && not_writable_by_others(version_dir)
        && not_writable_by_others(&real)
    {
        Some(version_dir.to_path_buf())
    } else {
        None
    }
}

/// The host app's layout (C1): the binary sits in `Helpers/` (`Contents/Helpers` on the Mac), beside
/// the engine binary in a Linux install, or in a shared runtime copy, and state lives in the shared
/// state root (`paths::state_root`). A binary anywhere else is a development build and resolves only
/// when `RIGHTKIT_CONTEXT_STATE_ROOT` names the state it may touch.
pub fn runtime_from_installed_exe(exe: &Path) -> Result<Runtime, String> {
    let helpers = exe
        .parent()
        .ok_or_else(|| "executable has no parent".to_string())?;
    let in_helpers = helpers.file_name().is_some_and(|name| name == "Helpers");
    let in_linux_install = cfg!(target_os = "linux")
        && crate::paths::ENGINE_BINARY
            .filter(|name| !name.is_empty())
            .is_some_and(|name| helpers.join(name).is_file());
    let shared = if in_helpers || in_linux_install {
        None
    } else {
        shared_runtime_version_dir(exe)
    };
    let pinned = crate::qa_env::state_root().is_some_and(|value| !value.is_empty());
    if !in_helpers && !in_linux_install && shared.is_none() && !pinned {
        return Err(if cfg!(target_os = "linux") {
            {
 static TEXT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| ["executable is not in a ", crate::paths::HOST_NAME, " install: not under Helpers, no engine binary beside it and not a shared runtime copy"].concat());
 TEXT.as_str()
 }
            .into()
        } else {
            {
                static TEXT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
                    [
                        "executable is not under ",
                        crate::paths::HOST_NAME,
                        " Helpers and is not a shared runtime copy",
                    ]
                    .concat()
                });
                TEXT.as_str()
            }
            .into()
        });
    }
    let helpers = shared.as_deref().unwrap_or(helpers);
    let state = crate::paths::state_root();
    Ok(Runtime {
        db: crate::cli::cortex_db_path(),
        workspace_root: state,
        stable_current: Some(helpers.to_path_buf()),
        version_root: Some(helpers.to_path_buf()),
    })
}
