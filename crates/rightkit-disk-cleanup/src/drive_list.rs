//! The drive list with per-mount time limits, network and not-responding rows, and ejecting a
//! mounted disk image. The host passes the drive names and error sentences.

#[cfg(unix)]
use std::time::Duration;

use serde::Serialize;

use crate::cli::volumes::{MountedDisk, each_drive, sizes};
#[cfg(unix)]
use crate::cli::volumes::{is_disk_image_within, mount_name};
#[cfg(windows)]
use crate::eject_windows;
use crate::volumes::{answer_in_time_for, answer_in_time_remote, capacity, share_of};

/// The host's values for [`drives`]: on Windows the drive names, each shown before the drive letter;
/// elsewhere the time limit of the disk image test.
pub struct DriveOptions {
    #[cfg(windows)]
    pub system: &'static str,
    #[cfg(windows)]
    pub local: &'static str,
    #[cfg(windows)]
    pub network: &'static str,
    #[cfg(unix)]
    pub image_limit: Duration,
}

/// Why a disk image was not ejected; `failed` leads the system's own message.
pub struct EjectWords {
    pub gone: &'static str,
    pub outside_volumes: &'static str,
    pub not_an_image: &'static str,
    pub timed_out: &'static str,
    pub busy: &'static str,
    pub failed: &'static str,
}

#[derive(Serialize)]
pub struct Volume {
    name: String,
    mount_point: String,
    total_bytes: Option<u64>,
    available_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reclaimable_bytes: Option<u64>,
    removable: bool,
    internal: bool,
    disk_image: bool,
    kind: &'static str,
    detail: Option<String>,
    state: &'static str,
}

fn network_volume(mount: String, name: String, share: Option<Option<String>>) -> Volume {
    let probe = mount.clone();
    let answer = match share {
        Some(_) => answer_in_time_remote(&mount, move || capacity(&probe)),
        None => None,
    };
    let state = if answer.is_some() {
        "ok"
    } else {
        "not responding"
    };
    let (total_bytes, available_bytes) = answer.flatten().unzip();
    Volume {
        name,
        mount_point: mount,
        total_bytes,
        available_bytes,
        reclaimable_bytes: None,
        removable: false,
        internal: false,
        disk_image: false,
        kind: "network",
        detail: share.flatten(),
        state,
    }
}

/// Every drive to show, the startup disk first. A network volume or a disk that does not answer
/// in time is listed as not responding.
pub fn drives(disks: Vec<MountedDisk>, options: &DriveOptions) -> Vec<Volume> {
    each_drive(disks, |disk, internal| {
        let mount = disk.mount_point.clone();
        #[cfg(windows)]
        let named = |word: &str| format!("{word} ({})", mount.trim_end_matches(['\\', '/']));
        let probe = mount.clone();
        let share = if internal {
            Some(None)
        } else {
            answer_in_time_for(&mount, move || share_of(&probe))
        };
        if share != Some(None) {
            #[cfg(unix)]
            let name = mount_name(&mount, false);
            #[cfg(windows)]
            let name = named(options.network);
            return Some(network_volume(mount, name, share));
        }
        let Some((total, available)) = sizes(&disk) else {
            let unread = disk.total_bytes.is_none() || disk.available_bytes.is_none();
            if !(unread && disk.not_responding) {
                return None;
            }
            #[cfg(unix)]
            let name = mount_name(&mount, internal);
            #[cfg(windows)]
            let name = named(options.local);
            return Some(Volume {
                name,
                mount_point: mount,
                total_bytes: None,
                available_bytes: None,
                reclaimable_bytes: None,
                removable: false,
                internal,
                disk_image: false,
                kind: "local",
                detail: None,
                state: "not responding",
            });
        };
        #[cfg(unix)]
        let (name, disk_image, removable) = (
            mount_name(&mount, internal),
            !internal && is_disk_image_within(&mount, options.image_limit),
            disk.removable,
        );
        #[cfg(windows)]
        let (name, (disk_image, removable)) = if internal {
            (named(options.system), (false, false))
        } else {
            let kind = match eject_windows::classify(&mount) {
                eject_windows::DriveKind::DiskImage => (true, false),
                eject_windows::DriveKind::Removable => (false, true),
                eject_windows::DriveKind::Fixed => (false, disk.removable),
            };
            (named(options.local), kind)
        };
        Some(Volume {
            name,
            mount_point: mount,
            total_bytes: Some(total),
            available_bytes: Some(available),
            reclaimable_bytes: disk.reclaimable_bytes,
            removable,
            internal,
            disk_image,
            kind: "local",
            detail: None,
            state: "ok",
        })
    })
}

#[cfg(unix)]
pub fn eject_disk_image(
    mount: &str,
    words: &EjectWords,
    image_limit: Duration,
) -> Result<(), String> {
    let path = std::fs::canonicalize(mount).map_err(|_| words.gone.to_string())?;
    if path.parent() != Some(std::path::Path::new("/Volumes")) {
        return Err(words.outside_volumes.into());
    }
    let path = path.to_string_lossy().into_owned();
    if !is_disk_image_within(&path, image_limit) {
        return Err(words.not_an_image.into());
    }
    let out = rightkit_child_process::run(
        "/usr/bin/hdiutil",
        ["detach", &path],
        &rightkit_child_process::RunOptions::new(std::time::Duration::from_secs(120)),
    )
    .map_err(|e| e.to_string())?;
    if out.timed_out {
        return Err(words.timed_out.into());
    }
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stderr.bytes).to_lowercase();
    if text.contains("busy") {
        Err(words.busy.into())
    } else {
        Err(format!(
            "{}: {}",
            words.failed,
            String::from_utf8_lossy(&out.stderr.bytes).trim()
        ))
    }
}
