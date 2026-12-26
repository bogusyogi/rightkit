//! The mounted drives a `volumes` command lists, from the disks the app's monitor read.

use serde_json::{Value, json};
#[cfg(target_os = "macos")]
use std::path::Path;

/// One mounted disk as the app's system monitor read it.
pub struct MountedDisk {
    pub mount_point: String,
    pub total_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
    pub reclaimable_bytes: Option<u64>,
    pub removable: bool,
    /// The monitor's drive listing did not answer in time.
    pub not_responding: bool,
}

#[cfg(any(unix, windows))]
impl From<rightkit_system_monitor::DiskStatus> for MountedDisk {
    fn from(disk: rightkit_system_monitor::DiskStatus) -> Self {
        Self {
            not_responding: matches!(
                disk.capability,
                rightkit_system_monitor::Capability::NotResponding
            ),
            mount_point: disk.mount_point,
            total_bytes: disk.total_bytes,
            available_bytes: disk.available_bytes,
            reclaimable_bytes: disk.reclaimable_bytes,
            removable: disk.removable,
        }
    }
}

/// Whether `mount` is a mounted disk image (asks `diskutil`).
#[cfg(unix)]
pub fn is_disk_image(mount: &str) -> bool {
    is_disk_image_within(mount, std::time::Duration::from_secs(5))
}

/// [`is_disk_image`] with the caller's time limit for `diskutil`.
#[cfg(unix)]
pub fn is_disk_image_within(mount: &str, limit: std::time::Duration) -> bool {
    use rightkit_child_process::RunOptions;
    let options = RunOptions::new(limit).stdout_cap(usize::MAX).stderr_cap(0);
    rightkit_child_process::run("/usr/sbin/diskutil", ["info", "-plist", mount], &options)
        .ok()
        .filter(|done| !done.timed_out)
        .map(|done| {
            let text = String::from_utf8_lossy(&done.stdout.bytes).replace(['\t', '\n'], "");
            text.contains("<key>BusProtocol</key><string>Disk Image</string>")
        })
        .unwrap_or(false)
}

/// Whether `mount` has no drive of its own to read: a network share on Windows, a disk image
/// elsewhere.
pub fn has_no_drive(mount: &str) -> bool {
    #[cfg(windows)]
    {
        crate::volumes::share_of(mount).is_some()
    }
    #[cfg(unix)]
    {
        is_disk_image(mount)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = mount;
        false
    }
}

#[cfg(target_os = "macos")]
fn startup_name() -> String {
    std::fs::read_dir("/Volumes")
        .ok()
        .and_then(|entries| {
            entries.flatten().find_map(|e| {
                let target = std::fs::canonicalize(e.path()).ok()?;
                (target == Path::new("/")).then(|| e.file_name().to_string_lossy().into_owned())
            })
        })
        .unwrap_or_else(|| "Macintosh HD".into())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn startup_name() -> String {
    "System disk".into()
}

/// The name shown for `mount`, a volume under `/Volumes` or the startup disk.
#[cfg(unix)]
pub(crate) fn mount_name(mount: &str, internal: bool) -> String {
    if internal {
        startup_name()
    } else {
        mount.rsplit('/').next().unwrap_or(mount).to_string()
    }
}

/// The disk's total and available bytes; `None` when unread or empty.
pub(crate) fn sizes(disk: &MountedDisk) -> Option<(u64, u64)> {
    disk.total_bytes
        .zip(disk.available_bytes)
        .filter(|(total, _)| *total != 0)
}

/// One entry for each mount a person would recognise, the startup disk first. `entry` gets the
/// disk and whether it is the startup disk, and leaves a disk out with `None`.
pub(crate) fn each_drive<T>(
    disks: Vec<MountedDisk>,
    entry: impl Fn(MountedDisk, bool) -> Option<T>,
) -> Vec<T> {
    #[cfg(windows)]
    let system_drive = std::env::var("SystemDrive")
        .unwrap_or_else(|_| "C:".into())
        .to_uppercase();
    let mut out: Vec<(bool, T)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for disk in disks {
        let mount = disk.mount_point.clone();
        #[cfg(unix)]
        let internal = mount == "/";
        #[cfg(windows)]
        let internal = mount.to_uppercase().starts_with(&system_drive);
        #[cfg(unix)]
        if (!internal && !mount.starts_with("/Volumes/")) || mount.contains("com.apple.") {
            continue;
        }
        if seen.contains(&mount) {
            continue;
        }
        if let Some(row) = entry(disk, internal) {
            seen.push(mount);
            out.push((internal, row));
        }
    }
    out.sort_by_key(|(internal, _)| !internal);
    out.into_iter().map(|(_, row)| row).collect()
}

/// The rows of the drive listing: the startup disk first, then the others. Windows network shares
/// are left out.
pub fn rows(disks: Vec<MountedDisk>) -> Vec<Value> {
    each_drive(disks, |disk, internal| {
        let mount = &disk.mount_point;
        #[cfg(windows)]
        if crate::volumes::share_of(mount).is_some() {
            return None;
        }
        let (total, available) = sizes(&disk)?;
        #[cfg(unix)]
        let (name, disk_image) = (
            mount_name(mount, internal),
            !internal && is_disk_image(mount),
        );
        #[cfg(windows)]
        let (name, disk_image) = (mount.trim_end_matches(['\\', '/']), false);
        let mut entry = json!({
            "name": name,
            "mount_point": mount,
            "total_bytes": total,
            "available_bytes": available,
            "removable": disk.removable,
            "internal": internal,
            "disk_image": disk_image,
        });
        if let Some(reclaimable) = disk.reclaimable_bytes {
            entry["reclaimable_bytes"] = json!(reclaimable);
        }
        Some(entry)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_startup_disk_has_a_drive_of_its_own() {
        let startup = if cfg!(windows) { "C:\\" } else { "/" };
        assert!(!has_no_drive(startup));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_mounted_disk_image_has_no_drive() {
        let root = std::env::temp_dir().join(format!("rk-volumes-{}", std::process::id()));
        std::fs::create_dir_all(root.join("mount")).unwrap();
        let image = root.join("image.dmg").to_string_lossy().into_owned();
        let mount = root.join("mount").to_string_lossy().into_owned();
        let hdiutil = |args: &[&str]| {
            let options =
                rightkit_child_process::RunOptions::new(std::time::Duration::from_secs(60));
            let done = rightkit_child_process::run("/usr/bin/hdiutil", args, &options).unwrap();
            assert!(!done.timed_out && done.status.success(), "hdiutil {args:?}");
        };
        hdiutil(&[
            "create", "-size", "1m", "-fs", "HFS+", "-volname", "rk", &image,
        ]);
        hdiutil(&["attach", "-nobrowse", "-mountpoint", &mount, &image]);
        // Longer than `has_no_drive` waits: what is under test is the answer, and a CI Mac's first
        // `diskutil` can be slow. A wrong answer prints what `diskutil` said.
        let found = is_disk_image_within(&mount, std::time::Duration::from_secs(60));
        let told = (!found).then(|| {
            let options =
                rightkit_child_process::RunOptions::new(std::time::Duration::from_secs(60));
            let args = ["info", "-plist", mount.as_str()];
            rightkit_child_process::run("/usr/sbin/diskutil", args, &options)
                .map(|done| String::from_utf8_lossy(&done.stdout.bytes).into_owned())
        });
        hdiutil(&["detach", "-force", &mount]);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(
            found,
            "diskutil did not call {mount} a disk image: {told:?}"
        );
    }
}

#[cfg(all(test, any(unix, windows)))]
mod monitor_disk_tests {
    use super::MountedDisk;
    use rightkit_system_monitor::{Capability, DiskStatus};

    #[test]
    fn only_a_silent_listing_is_not_responding() {
        let disk = |capability| DiskStatus {
            mount_point: "/m".into(),
            total_bytes: Some(2),
            available_bytes: Some(1),
            reclaimable_bytes: None,
            removable: true,
            capability,
        };
        let silent = MountedDisk::from(disk(Capability::NotResponding));
        assert!(silent.not_responding && silent.removable);
        assert_eq!(
            (silent.total_bytes, silent.available_bytes),
            (Some(2), Some(1))
        );
        assert!(!MountedDisk::from(disk(Capability::Available)).not_responding);
    }
}
