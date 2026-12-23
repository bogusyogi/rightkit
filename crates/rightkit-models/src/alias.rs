//! Legacy flat-directory alias links (see [`crate::store`] docs). Only ever
//! creates, replaces or removes a *link*; a real file or directory at the
//! alias path is reported and left alone.

use crate::store::{is_link, AliasStatus};
use std::fs;
use std::path::{Path, PathBuf};

/// Absolute form of `p` without resolving links (alias targets must not
/// depend on the reader's working directory).
pub(crate) fn absolute(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|c| c.join(p))
            .unwrap_or_else(|_| p.to_path_buf())
    }
}

/// Make `alias` a link to the directory `target`.
pub(crate) fn point(alias: &Path, target: &Path) -> Result<AliasStatus, String> {
    match fs::symlink_metadata(alias) {
        Ok(m) if !m.file_type().is_symlink() => return Ok(AliasStatus::SkippedRealPath),
        Ok(_) => {
            if fs::read_link(alias).is_ok_and(|t| t == target) {
                return Ok(AliasStatus::Unchanged);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("inspect {}: {e}", alias.display())),
    }
    if let Some(parent) = alias.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    replace_link(alias, target)?;
    Ok(AliasStatus::Linked)
}

/// Remove `alias` if it is a link; a real path is left alone.
pub(crate) fn remove(alias: &Path) -> Result<AliasStatus, String> {
    match fs::symlink_metadata(alias) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(AliasStatus::Removed),
        Err(e) => Err(format!("inspect {}: {e}", alias.display())),
        Ok(_) if !is_link(alias) => Ok(AliasStatus::SkippedRealPath),
        Ok(_) => {
            unlink(alias)?;
            Ok(AliasStatus::Removed)
        }
    }
}

fn unlink(alias: &Path) -> Result<(), String> {
    fs::remove_file(alias)
        .or_else(|_| fs::remove_dir(alias))
        .map_err(|e| format!("remove link {}: {e}", alias.display()))
}

/// Unix: build the new link beside the alias, then rename it over (atomic;
/// rename replaces the link itself, never its target).
#[cfg(unix)]
fn replace_link(alias: &Path, target: &Path) -> Result<(), String> {
    let name = alias
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = alias.with_file_name(format!(".{name}.alias-{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    std::os::unix::fs::symlink(target, &tmp)
        .map_err(|e| format!("link {} -> {}: {e}", tmp.display(), target.display()))?;
    fs::rename(&tmp, alias).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("replace {}: {e}", alias.display())
    })
}

/// Windows: a directory link cannot be renamed over atomically; remove, then
/// create a directory symlink, falling back to a junction (no privilege
/// needed).
#[cfg(windows)]
fn replace_link(alias: &Path, target: &Path) -> Result<(), String> {
    if fs::symlink_metadata(alias).is_ok() {
        unlink(alias)?;
    }
    if std::os::windows::fs::symlink_dir(target, alias).is_ok() {
        return Ok(());
    }
    junction(alias, target)
}

/// Make `link` a directory junction to `target` (Windows; needs no privilege). `link` must not
/// exist, and a failure leaves nothing there. Not through `cmd /C mklink`: cmd runs the user's
/// AutoRun command first and splits an unquoted path at `&`.
#[cfg(windows)]
pub(crate) fn junction(link: &Path, target: &Path) -> Result<(), String> {
    let failed =
        |e: std::io::Error| format!("junction {} -> {}: {e}", link.display(), target.display());
    let data = junction_data(target).map_err(failed)?;
    fs::create_dir(link).map_err(failed)?;
    set_reparse_point(link, &data).map_err(|e| {
        let _ = fs::remove_dir(link);
        failed(e)
    })
}

/// The `REPARSE_DATA_BUFFER` of a mount point: tag u32, data length u16, reserved u16, offset and
/// length (u16 each) of the substitute and the print name, then both names, NUL-terminated.
#[cfg(windows)]
fn junction_data(target: &Path) -> std::io::Result<Vec<u8>> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    let invalid = |why| std::io::Error::new(std::io::ErrorKind::InvalidInput, why);
    // Absolute, backslashes only, no `..`: the file system takes the name as it is written.
    let target = std::path::absolute(target)?;
    let mut parts = target.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(invalid("the target has no drive"));
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return Err(invalid("a junction needs a target on a local drive"));
    };
    let mut plain = PathBuf::from(format!("{}:\\", char::from(drive)));
    for part in parts {
        match part {
            Component::RootDir => {}
            Component::Normal(name) => plain.push(name),
            _ => return Err(invalid("the target has `.` or `..` in it")),
        }
    }
    let print: Vec<u16> = plain.as_os_str().encode_wide().collect();
    let substitute: Vec<u16> = "\\??\\"
        .encode_utf16()
        .chain(print.iter().copied())
        .collect();
    let too_long = |_| invalid("the target path is too long for a junction");
    let bytes = |units: usize| u16::try_from(units * 2).map_err(too_long);
    let substitute_len = bytes(substitute.len())?;
    let print_at = bytes(substitute.len() + 1)?;
    let print_len = bytes(print.len())?;
    let data_len = bytes(4 + substitute.len() + 1 + print.len() + 1)?;
    let mut data = IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes().to_vec();
    let names = substitute.iter().chain([&0]).chain(&print).chain([&0]);
    for unit in [data_len, 0, 0, substitute_len, print_at, print_len]
        .iter()
        .chain(names)
    {
        data.extend(unit.to_le_bytes());
    }
    Ok(data)
}

/// Turn the empty directory `dir` into the reparse point that `data` describes.
#[cfg(windows)]
fn set_reparse_point(dir: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::ffi::c_void;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn DeviceIoControl(
            device: *mut c_void,
            code: u32,
            input: *const c_void,
            input_len: u32,
            output: *mut c_void,
            output_len: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
    }
    // The flags open a directory, and the directory itself rather than what it may link to.
    let handle = fs::OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir)?;
    let len = u32::try_from(data.len()).map_err(std::io::Error::other)?;
    let mut returned = 0;
    // SAFETY: `handle` stays open across the call, `data` is readable for `len` bytes, no output
    // buffer is given, and the handle is synchronous, so a null OVERLAPPED is allowed.
    let ok = unsafe {
        DeviceIoControl(
            handle.as_raw_handle(),
            FSCTL_SET_REPARSE_POINT,
            data.as_ptr().cast(),
            len,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn replace_link(alias: &Path, _target: &Path) -> Result<(), String> {
    Err(format!("links unsupported here: {}", alias.display()))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_junction_takes_every_folder_name_as_it_is_written() {
        for name in [
            "R&D",
            "R&D models",
            "with space",
            "100%TEMP%^!",
            "modèles-模型",
        ] {
            let scratch = tempfile::tempdir().unwrap();
            let base = scratch.path().join(name);
            let (target, link) = (base.join("target"), base.join("link"));
            fs::create_dir_all(&target).unwrap();
            fs::write(target.join("weights.bin"), b"weights").unwrap();

            // The model roots may be spelled with `/`; cmd took that for a switch.
            let slashed = PathBuf::from(target.to_string_lossy().replace('\\', "/"));
            junction(&link, &slashed).unwrap();
            assert!(is_link(&link), "{name}");
            assert_eq!(fs::read(link.join("weights.bin")).unwrap(), b"weights");
            assert_eq!(
                point(&link, &target).unwrap(),
                AliasStatus::Unchanged,
                "{name}: the link reads back as its target"
            );

            assert_eq!(remove(&link).unwrap(), AliasStatus::Removed);
            assert!(fs::symlink_metadata(&link).is_err(), "{name}");
            assert_eq!(fs::read(target.join("weights.bin")).unwrap(), b"weights");
        }
    }

    #[test]
    fn a_refused_junction_leaves_what_was_there() {
        let scratch = tempfile::tempdir().unwrap();
        let (target, taken) = (scratch.path().join("target"), scratch.path().join("taken"));
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(&taken).unwrap();
        fs::write(taken.join("mine"), b"mine").unwrap();
        assert!(junction(&taken, &target).is_err());
        assert_eq!(fs::read(taken.join("mine")).unwrap(), b"mine");

        let link = scratch.path().join("link");
        assert!(junction(&link, Path::new(r"\\server\share\models")).is_err());
        assert!(fs::symlink_metadata(&link).is_err());
    }
}
