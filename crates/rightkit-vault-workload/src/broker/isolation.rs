//! The broker's files must be out of reach of every program it serves (finding S22). The machine key opens every share, so
//! a program that can read the key file and the state directory needs no broker at all. The broker therefore runs as its
//! own operating system user and will not start when the modes say another user could read, swap or replace its files.
//! Access control lists show up in the group bits, so a file opened up by one is refused too.
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use super::state::StateDir;

const STICKY: u32 = 0o1000;

fn inspect(path: &Path) -> Result<Metadata, String> {
    std::fs::symlink_metadata(path)
        .map_err(|e| format!("{} could not be inspected: {e}", path.display()))
}

fn refuse(path: &Path, why: &str) -> Result<(), String> {
    Err(format!("{} {why}", path.display()))
}

/// Every directory above the existing `path` belongs to root or to the broker and nobody else can rename what is in it.
pub(crate) fn check_parents(path: &Path, euid: u32) -> Result<(), String> {
    check_links(path, euid)?;
    let real = std::fs::canonicalize(path)
        .map_err(|e| format!("{} could not be resolved: {e}", path.display()))?;
    for dir in real.ancestors().skip(1) {
        check_dir(dir, euid)?;
    }
    Ok(())
}

/// The same for an entry that need not exist yet: its directory and all above it.
#[cfg(target_os = "linux")] // Its callers, the program sockets and the key protection, are there only.
pub(crate) fn check_parents_of_entry(entry: &Path, euid: u32) -> Result<(), String> {
    let dir = entry
        .parent()
        .ok_or_else(|| format!("{} has no directory", entry.display()))?;
    let real = std::fs::canonicalize(dir)
        .map_err(|e| format!("{} could not be resolved: {e}", dir.display()))?;
    check_dir(&real, euid)?;
    check_parents(&real, euid)
}

/// A link on the way there can be pointed elsewhere by whoever may write the directory that holds it: each link and
/// its directory are held to the same rule as the directories themselves.
fn check_links(path: &Path, euid: u32) -> Result<(), String> {
    for part in path.ancestors() {
        let Ok(meta) = std::fs::symlink_metadata(part) else {
            continue;
        };
        if !meta.file_type().is_symlink() {
            continue;
        }
        if meta.uid() != 0 && meta.uid() != euid {
            return refuse(part, "is a link another user made and could change");
        }
        if let Some(holder) = part.parent() {
            let real = std::fs::canonicalize(holder)
                .map_err(|e| format!("{} could not be resolved: {e}", holder.display()))?;
            check_dir(&real, euid)?;
            for above in real.ancestors().skip(1) {
                check_dir(above, euid)?;
            }
        }
    }
    Ok(())
}

fn check_dir(dir: &Path, euid: u32) -> Result<(), String> {
    let meta = inspect(dir)?;
    if meta.uid() != 0 && meta.uid() != euid {
        return refuse(
            dir,
            "belongs to another user, who could replace the broker's files",
        );
    }
    // In a sticky directory (such as /tmp) a user can only rename what is theirs.
    if meta.mode() & 0o022 != 0 && meta.mode() & STICKY == 0 {
        return refuse(
            dir,
            "can be written by other users, who could replace the broker's files",
        );
    }
    Ok(())
}

/// A file or directory of the broker's own: its owner, and no one else in any way. Absent files are fine.
fn check_own(path: &Path, euid: u32) -> Result<(), String> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{} could not be inspected: {e}", path.display())),
    };
    if meta.file_type().is_symlink() {
        return refuse(path, "is a symbolic link");
    }
    if meta.uid() != euid {
        return refuse(path, "does not belong to the user the broker runs as");
    }
    if meta.mode() & 0o077 != 0 {
        return refuse(
            path,
            "can be read or changed by other users: make it mode 0600 (0700 for a directory)",
        );
    }
    Ok(())
}

/// The key file may be the broker's own, or one root put there for it: a systemd credential (which systemd opens to the
/// unit's user with an access list, seen as group bits of the root group) or a root-owned file.
fn check_key_file(path: &Path, euid: u32) -> Result<(), String> {
    let meta = inspect(path)?;
    if !meta.file_type().is_file() {
        return refuse(path, "is not a regular file");
    }
    if meta.uid() == euid {
        check_own(path, euid)?;
    } else if meta.uid() != 0 {
        return refuse(path, "belongs to another user");
    } else if meta.mode() & 0o007 != 0 || (meta.mode() & 0o070 != 0 && meta.gid() != 0) {
        return refuse(path, "can be read by other users");
    }
    check_parents(path, euid)
}

/// Refuses a state directory or key file that a user other than `euid` (and root) could read or replace.
pub(crate) fn check(dir: &StateDir, key_file: &Path, euid: u32) -> Result<(), String> {
    check_own(dir.root(), euid)?;
    check_parents(dir.root(), euid)?;
    let secret = [
        dir.vault_dir(),
        dir.vault_file(),
        dir.wrapped_key_file(),
        dir.package_file(),
        dir.issuer_file(),
        dir.revocations_file(),
        dir.seen_tokens_file(),
        dir.tokens_file(),
        dir.suite_dir(),
    ];
    for path in secret {
        check_own(&path, euid)?;
    }
    check_key_file(key_file, euid)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use super::*;
    use crate::text::random_id;

    type Outcome = Result<(), Box<dyn std::error::Error>>;

    fn mode(path: &Path, bits: u32) -> std::io::Result<()> {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits))
    }

    #[test]
    fn a_state_another_user_could_read_or_replace_is_refused() -> Outcome {
        let base: PathBuf = std::env::temp_dir().join(random_id("rk-isolation-", 8)?);
        let root = base.join("state");
        std::fs::create_dir_all(&root)?;
        mode(&base, 0o755)?;
        mode(&root, 0o700)?;
        let dir = StateDir::new(root.to_str().ok_or("path")?)?;
        let key = dir.default_key_file();
        std::fs::write(&key, b"synthetic")?;
        mode(&key, 0o600)?;
        let euid = rustix::process::geteuid().as_raw();
        assert_eq!(check(&dir, &key, euid), Ok(()));

        for (path, open, closed) in [
            (&root, 0o750, 0o700),
            (&root, 0o701, 0o700),
            (&key, 0o640, 0o600),
            (&key, 0o604, 0o600),
            (&base, 0o777, 0o755),
        ] {
            mode(path, open)?;
            assert!(
                check(&dir, &key, euid).is_err(),
                "{open:o} {}",
                path.display()
            );
            mode(path, closed)?;
        }
        // A broker that is not the owner of its state does not start.
        assert!(check(&dir, &key, euid.wrapping_add(1)).is_err());
        std::fs::remove_dir_all(&base)?;
        Ok(())
    }

    #[test]
    fn a_link_in_a_directory_others_can_write_is_refused() -> Outcome {
        let euid = rustix::process::geteuid().as_raw();
        let base = std::env::temp_dir().join(random_id("rk-link-", 8)?);
        let safe = base.join("safe");
        let open = base.join("open");
        std::fs::create_dir_all(safe.join("state"))?;
        std::fs::create_dir_all(&open)?;
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700))?;
        std::os::unix::fs::symlink(&safe, open.join("link"))?;
        let through = open.join("link").join("state");
        check_parents(&through, euid)?;
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777))?;
        assert!(check_parents(&through, euid).is_err());
        std::fs::remove_dir_all(&base)?;
        Ok(())
    }
}
