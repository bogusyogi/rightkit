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
}

/// Whether `mount` is a mounted disk image (asks `diskutil`).
#[cfg(unix)]
pub fn is_disk_image(mount: &str) -> bool {
    use rightkit_child_process::RunOptions;
    let options = RunOptions::new(std::time::Duration::from_secs(5))
        .stdout_cap(usize::MAX)
        .stderr_cap(0);
    rightkit_child_process::run("/usr/sbin/diskutil", ["info", "-plist", mount], &options)
        .ok()
        .filter(|done| !done.timed_out)
        .map(|done| {
            let text = String::from_utf8_lossy(&done.stdout.bytes).replace(['\t', '\n'], "");
            text.contains("<key>BusProtocol</key><string>Disk Image</string>")
        })
        .unwrap_or(false)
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

/// The rows of the drive listing: the startup disk first, then the others.
#[cfg(unix)]
pub fn rows(disks: Vec<MountedDisk>) -> Vec<Value> {
    let mut out: Vec<serde_json::Value> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for disk in disks {
        let mount = disk.mount_point.clone();
        let internal = mount == "/";
        if (!internal && !mount.starts_with("/Volumes/")) || mount.contains("com.apple.") {
            continue;
        }
        if seen.contains(&mount) {
            continue;
        }
        let (Some(total), Some(available)) = (disk.total_bytes, disk.available_bytes) else {
            continue;
        };
        if total == 0 {
            continue;
        }
        let disk_image = !internal && is_disk_image(&mount);
        let name = if internal {
            startup_name()
        } else {
            mount.rsplit('/').next().unwrap_or(&mount).to_string()
        };
        seen.push(mount.clone());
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
        out.push(entry);
    }
    out.sort_by_key(|v| v["internal"] != json!(true));
    out
}

/// The rows of the drive listing: the system drive first, network shares left out.
#[cfg(windows)]
pub fn rows(disks: Vec<MountedDisk>) -> Vec<Value> {
    let system_drive = std::env::var("SystemDrive")
        .unwrap_or_else(|_| "C:".into())
        .to_uppercase();
    let mut out: Vec<serde_json::Value> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for disk in disks {
        let mount = disk.mount_point.clone();
        if seen.contains(&mount) || crate::volumes::share_of(&mount).is_some() {
            continue;
        }
        let (Some(total), Some(available)) = (disk.total_bytes, disk.available_bytes) else {
            continue;
        };
        if total == 0 {
            continue;
        }
        let internal = mount.to_uppercase().starts_with(&system_drive);
        seen.push(mount.clone());
        let mut entry = json!({
            "name": mount.trim_end_matches(['\\', '/']),
            "mount_point": mount,
            "total_bytes": total,
            "available_bytes": available,
            "removable": disk.removable,
            "internal": internal,
            "disk_image": false,
        });
        if let Some(reclaimable) = disk.reclaimable_bytes {
            entry["reclaimable_bytes"] = json!(reclaimable);
        }
        out.push(entry);
    }
    out.sort_by_key(|v| v["internal"] != json!(true));
    out
}
