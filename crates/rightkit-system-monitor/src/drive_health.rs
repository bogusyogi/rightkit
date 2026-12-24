//! Drive health from smartmontools (`smartctl -a -j`).
//!
//! Each physical disk is sampled at most every ten minutes. Every successful
//! reading is kept with its time for ninety days, so the hub can draw history.
//! A connection that hides SMART (for example USB NVMe on macOS) is recorded as
//! unreachable and keeps its last good reading and date. A change between two
//! successful readings (health turns to Warning, wear rises by five points or
//! more, media errors increase) is written to the alert log.
//!
//! The caller passes the state directory and the candidate smartctl paths, so
//! this module reads and writes nothing outside them.

use rightkit_child_process::RunOptions;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const HISTORY_FILE: &str = "drive-health-history.json";
pub const ALERTS_FILE: &str = "drive-health-alerts.json";
const FORMAT: u32 = 1;
pub const SAMPLE_INTERVAL_SECS: u64 = 600;
pub const RETENTION_SECS: u64 = 90 * 24 * 3600;
pub const WEAR_ALERT_POINTS: u32 = 5;
const MAX_ALERTS: usize = 100;
const TOOL_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SelfTest {
    pub kind: String,
    pub result: String,
    pub passed: Option<bool>,
    pub power_on_hours: Option<u64>,
}

/// One successful SMART reading. `at` is Unix seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub at: u64,
    pub passed: Option<bool>,
    pub temperature_c: Option<f64>,
    pub wear_percent: Option<u32>,
    pub written_bytes: Option<u64>,
    pub power_on_hours: Option<u64>,
    pub critical_warning: Option<u32>,
    pub media_errors: Option<u64>,
    #[serde(default)]
    pub self_tests: Vec<SelfTest>,
}

impl Reading {
    pub fn is_warning(&self) -> bool {
        self.passed == Some(false)
            || self.critical_warning.unwrap_or(0) != 0
            || self.media_errors.unwrap_or(0) > 0
    }

    /// Whether there is a pass or warning verdict to show: the drive reported its health test or
    /// shows a warning.
    pub fn has_verdict(&self) -> bool {
        self.passed.is_some() || self.is_warning()
    }
}

/// A drive's written total in decimal units: one decimal from a megabyte up, whole kilobytes below.
pub fn written_size_text(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e12 {
        format!("{:.1} TB", b / 1e12)
    } else if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else {
        format!("{:.0} KB", b / 1e3)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    Warning,
    Wear,
    MediaErrors,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Alert {
    pub id: String,
    pub at: u64,
    pub disk: String,
    pub kind: AlertKind,
    pub message: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DiskHistory {
    pub model: Option<String>,
    /// Successful readings, oldest first, inside the retention window.
    pub readings: Vec<Reading>,
    /// Whether the latest sample attempt got SMART data from this connection.
    pub reachable: bool,
    pub last_attempt: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct History {
    /// When the last sampling pass ran; gates the ten-minute interval.
    pub last_sample: Option<u64>,
    pub disks: BTreeMap<String, DiskHistory>,
}

fn load<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    crate::snapshot::load_or_default(path, FORMAT)
}

fn save<T: Serialize>(path: &Path, data: &T) -> std::io::Result<()> {
    crate::snapshot::save(path, FORMAT, data)
}

/// Alert entries that a change between two successful readings produces.
pub fn changes(previous: Option<&Reading>, next: &Reading, disk: &str) -> Vec<Alert> {
    let mut alerts = Vec::new();
    let mut push = |kind: AlertKind, message: String| {
        alerts.push(Alert {
            id: format!("{disk}-{}-{kind:?}", next.at),
            at: next.at,
            disk: disk.to_string(),
            kind,
            message,
        });
    };
    if next.is_warning() && !previous.is_some_and(Reading::is_warning) {
        let reason = if next.passed == Some(false) {
            "SMART self-assessment failed".to_string()
        } else if next.critical_warning.unwrap_or(0) != 0 {
            format!("critical warning {}", next.critical_warning.unwrap_or(0))
        } else {
            format!("{} media errors", next.media_errors.unwrap_or(0))
        };
        push(AlertKind::Warning, format!("Health is Warning: {reason}."));
    }
    if let Some(previous) = previous {
        if let (Some(before), Some(after)) = (previous.wear_percent, next.wear_percent)
            && after >= before + WEAR_ALERT_POINTS
        {
            push(
                AlertKind::Wear,
                format!("Wear rose from {before}% to {after}%."),
            );
        }
        if let Some(after) = next.media_errors {
            let before = previous.media_errors.unwrap_or(0);
            if after > before {
                push(
                    AlertKind::MediaErrors,
                    format!("Media errors rose from {before} to {after}."),
                );
            }
        }
    }
    alerts
}

/// What one smartctl run found for a disk.
#[derive(Debug)]
pub enum Outcome {
    Read {
        reading: Reading,
        model: Option<String>,
    },
    /// smartctl ran but the connection gave no SMART status.
    Unavailable { model: Option<String> },
}

/// The mounts whose drives are worth reading, sorted and once each. On Windows every mount the
/// host does not `skip` (a network share); elsewhere `/` and the volumes under `/Volumes` that
/// are neither Apple's own nor skipped (a disk image).
pub fn drive_mounts(
    mounts: impl IntoIterator<Item = String>,
    skip: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut kept: Vec<String> = mounts
        .into_iter()
        .filter(|m| {
            if cfg!(windows) {
                !skip(m)
            } else {
                m == "/" || (m.starts_with("/Volumes/") && !m.contains("com.apple.") && !skip(m))
            }
        })
        .collect();
    kept.sort();
    kept.dedup();
    kept
}

/// The first candidate that exists and is executable.
pub fn find_tool(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|path| path.is_file()).cloned()
}

/// Where smartctl is looked up for a host running from `exe`, in order: a `Helpers` folder among
/// the executable's ancestors (a macOS app bundle's `Contents/Helpers`), then on Windows the
/// executable's own folder, its `Helpers` subfolder and the smartmontools install folder, or on
/// other hosts Homebrew (`/opt/homebrew/bin`, `/usr/local/bin`). Feed the result to [`find_tool`],
/// [`refresh`] and [`report`]; a host that ships smartctl elsewhere builds its own list.
pub fn tool_candidates(exe: Option<&Path>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(helpers) = exe.and_then(|exe| {
        exe.ancestors()
            .find(|a| a.file_name().and_then(|n| n.to_str()) == Some("Helpers"))
    }) {
        candidates.push(helpers.join("smartctl"));
    }
    #[cfg(windows)]
    {
        if let Some(dir) = exe.and_then(Path::parent) {
            candidates.push(dir.join("smartctl.exe"));
            candidates.push(dir.join("Helpers").join("smartctl.exe"));
        }
        candidates.push(PathBuf::from(
            r"C:\Program Files\smartmontools\bin\smartctl.exe",
        ));
    }
    #[cfg(not(windows))]
    {
        candidates.push(PathBuf::from("/opt/homebrew/bin/smartctl"));
        candidates.push(PathBuf::from("/usr/local/bin/smartctl"));
    }
    candidates
}

/// A mount worth sampling: the startup disk or a drive under `/Volumes` that is not an Apple
/// system volume (`com.apple.`); every lettered drive on Windows.
pub fn is_drive_mount(mount: &str) -> bool {
    #[cfg(windows)]
    {
        let _ = mount;
        true
    }
    #[cfg(not(windows))]
    {
        mount == "/" || (mount.starts_with("/Volumes/") && !mount.contains("com.apple."))
    }
}

/// The pinned drive database a host ships for smartctl (`-B`): `drivedb.h` beside the tool, or in
/// the `Contents/Resources` of the macOS bundle whose `Contents/Helpers` holds it.
pub(crate) fn drivedb_for(tool: &Path) -> Option<String> {
    let dir = tool.parent()?;
    let mut found = dir.join("drivedb.h");
    if !found.is_file() && dir.file_name()? == "Helpers" {
        found = dir.parent()?.join("Resources").join("drivedb.h");
    }
    found
        .is_file()
        .then(|| found.to_string_lossy().into_owned())
}

fn run_tool(tool: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let options = RunOptions::new(TOOL_TIMEOUT)
        .stdout_cap(usize::MAX)
        .stderr_cap(0);
    // smartctl's exit status is a bit mask of findings; the output decides.
    rightkit_child_process::run(tool, args, &options)
        .ok()
        .filter(|done| !done.timed_out)
        .map(|done| done.stdout.bytes)
}

fn number(value: Option<&serde_json::Value>) -> Option<f64> {
    value.and_then(serde_json::Value::as_f64)
}

fn integer(value: Option<&serde_json::Value>) -> Option<u64> {
    value.and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f.max(0.0) as u64)))
}

/// Parse `smartctl -a -j` output. None when there is no SMART status.
pub fn parse(json: &serde_json::Value, at: u64) -> Option<(Reading, Option<String>)> {
    let passed = json.pointer("/smart_status/passed")?.as_bool()?;
    let model = json
        .get("model_name")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let mut reading = Reading {
        at,
        passed: Some(passed),
        temperature_c: number(json.pointer("/temperature/current")),
        wear_percent: None,
        written_bytes: None,
        power_on_hours: integer(json.pointer("/power_on_time/hours")),
        critical_warning: None,
        media_errors: None,
        self_tests: Vec::new(),
    };
    if let Some(nvme) = json.get("nvme_smart_health_information_log") {
        reading.wear_percent = integer(nvme.get("percentage_used")).map(|v| v as u32);
        reading.written_bytes =
            integer(nvme.get("data_units_written")).map(|units| units * 512_000);
        reading.critical_warning = integer(nvme.get("critical_warning")).map(|v| v as u32);
        reading.media_errors = integer(nvme.get("media_errors"));
        if reading.temperature_c.is_none() {
            reading.temperature_c = number(nvme.get("temperature"));
        }
        if let Some(table) = json
            .pointer("/nvme_self_test_log/table")
            .and_then(|v| v.as_array())
        {
            reading.self_tests = table
                .iter()
                .take(5)
                .map(|entry| SelfTest {
                    kind: entry
                        .pointer("/self_test_code/string")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Test")
                        .to_string(),
                    result: entry
                        .pointer("/self_test_result/string")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown")
                        .to_string(),
                    passed: entry
                        .pointer("/self_test_result/value")
                        .and_then(|v| v.as_u64())
                        .map(|value| value == 0),
                    power_on_hours: integer(entry.get("power_on_hours")),
                })
                .collect();
        }
    } else if let Some(table) = json
        .pointer("/ata_smart_attributes/table")
        .and_then(|v| v.as_array())
    {
        let mut media = 0u64;
        let mut seen_media = false;
        for attribute in table {
            let name = attribute.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let normalized = integer(attribute.get("value")).map(|v| v as u32);
            let raw = integer(attribute.pointer("/raw/value"));
            match name {
                "Wear_Leveling_Count"
                | "Media_Wearout_Indicator"
                | "SSD_Life_Left"
                | "Percent_Lifetime_Remain" => {
                    if let Some(normalized) = normalized.filter(|v| *v <= 100) {
                        reading.wear_percent = Some(100 - normalized);
                    }
                }
                "Total_LBAs_Written" => reading.written_bytes = raw.map(|v| v * 512),
                "Reallocated_Sector_Ct" | "Reported_Uncorrect" => {
                    if let Some(raw) = raw.filter(|v| *v > 0) {
                        media += raw;
                        seen_media = true;
                    }
                }
                _ => {}
            }
        }
        if seen_media {
            reading.media_errors = Some(media);
        }
        if let Some(table) = json
            .pointer("/ata_smart_self_test_log/standard/table")
            .and_then(|v| v.as_array())
        {
            reading.self_tests = table
                .iter()
                .take(5)
                .map(|entry| SelfTest {
                    kind: entry
                        .pointer("/type/string")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Test")
                        .to_string(),
                    result: entry
                        .pointer("/status/string")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown")
                        .to_string(),
                    passed: entry.pointer("/status/passed").and_then(|v| v.as_bool()),
                    power_on_hours: integer(entry.get("lifetime_hours")),
                })
                .collect();
        }
    }
    Some((reading, model))
}

/// Run smartctl on one whole disk (`disk0`, not `disk0s2`).
pub fn sample_disk(tool: &Path, disk: &str, at: u64) -> Outcome {
    let device = format!("/dev/{disk}");
    let database = drivedb_for(tool);
    let mut args = Vec::new();
    if let Some(database) = database.as_deref() {
        args.extend(["-B", database]);
    }
    args.extend(["-a", "-j", device.as_str()]);
    let Some(output) = run_tool(tool, &args) else {
        return Outcome::Unavailable { model: None };
    };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&output) else {
        return Outcome::Unavailable { model: None };
    };
    match parse(&json, at) {
        Some((reading, model)) => Outcome::Read { reading, model },
        None => Outcome::Unavailable {
            model: json
                .get("model_name")
                .and_then(|v| v.as_str())
                .map(str::to_string),
        },
    }
}

#[cfg(target_os = "macos")]
fn plist_string(text: &str, key: &str) -> Option<String> {
    let marker = format!("<key>{key}</key>");
    let rest = text[text.find(&marker)? + marker.len()..].trim_start();
    let value = rest.strip_prefix("<string>")?;
    Some(value[..value.find("</string>")?].to_string())
}

/// "disk0s2" -> "disk0".
#[cfg(target_os = "macos")]
fn whole_disk(identifier: &str) -> Option<String> {
    let digits: String = identifier
        .strip_prefix("disk")?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    (!digits.is_empty()).then(|| format!("disk{digits}"))
}

/// The physical whole disk under a mount point. An APFS volume reports its
/// physical store (disk0s2), which is what SMART can address.
#[cfg(target_os = "macos")]
pub fn disk_of_mount(mount: &str) -> Option<String> {
    let options = RunOptions::new(TOOL_TIMEOUT)
        .stdout_cap(usize::MAX)
        .stderr_cap(0);
    let done =
        rightkit_child_process::run("/usr/sbin/diskutil", ["info", "-plist", mount], &options)
            .ok()
            .filter(|done| !done.timed_out)?;
    if !done.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&done.stdout.bytes);
    let identifier = plist_string(&text, "APFSPhysicalStore")
        .or_else(|| plist_string(&text, "ParentWholeDisk"))
        .or_else(|| plist_string(&text, "DeviceIdentifier"))?;
    whole_disk(&identifier)
}

/// The physical drive under a drive-letter mount (`C:\`), in smartmontools'
/// `pdN` form (`\\.\PhysicalDriveN`). The volume is opened with no access rights
/// (no administrator needed) and asked `IOCTL_STORAGE_GET_DEVICE_NUMBER`; a
/// volume that is not a plain basic-disk partition (network, optical, spanned
/// dynamic volume) answers `None` and is never sampled.
#[cfg(target_os = "windows")]
pub fn disk_of_mount(mount: &str) -> Option<String> {
    use std::ffi::c_void;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::{IOCTL_STORAGE_GET_DEVICE_NUMBER, STORAGE_DEVICE_NUMBER};
    use windows::core::PCWSTR;

    let mut chars = mount.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    if chars.next() != Some(':') {
        return None;
    }
    let name: Vec<u16> = format!(r"\\.\{}:", letter.to_ascii_uppercase())
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: NUL-terminated name; access 0 asks only for the handle, closed below.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }
    .ok()?;
    let mut number = STORAGE_DEVICE_NUMBER::default();
    let mut returned = 0u32;
    // SAFETY: `number` is a writable STORAGE_DEVICE_NUMBER of the size passed.
    let result = unsafe {
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            None,
            0,
            Some((&mut number as *mut STORAGE_DEVICE_NUMBER).cast::<c_void>()),
            std::mem::size_of::<STORAGE_DEVICE_NUMBER>() as u32,
            Some(std::ptr::addr_of_mut!(returned)),
            None,
        )
    };
    // SAFETY: the handle came from CreateFileW above and is closed once.
    unsafe {
        let _ = CloseHandle(handle);
    }
    result.ok()?;
    Some(format!("pd{}", number.DeviceNumber))
}

/// Other platforms show no drives.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn disk_of_mount(_mount: &str) -> Option<String> {
    None
}

/// Mount point and its whole disk, for each mount. Disks shared by several
/// volumes appear once per volume.
fn resolve(mounts: &[String]) -> Vec<(String, Option<String>)> {
    mounts
        .iter()
        .map(|mount| (mount.clone(), disk_of_mount(mount)))
        .collect()
}

/// Sample every disk behind `mounts` when the interval has passed; otherwise
/// do nothing. Returns the alerts this pass produced (empty when not due).
pub fn refresh(
    dir: &Path,
    candidates: &[PathBuf],
    mounts: &[String],
    now: u64,
    force: bool,
) -> Vec<Alert> {
    let history_path = dir.join(HISTORY_FILE);
    let mut history: History = load(&history_path);
    if !force
        && let Some(last) = history.last_sample
        && now.saturating_sub(last) < SAMPLE_INTERVAL_SECS
    {
        return Vec::new();
    }
    let Some(tool) = find_tool(candidates) else {
        return Vec::new();
    };
    history.last_sample = Some(now);
    let mut alerts = Vec::new();
    let mut disks: Vec<String> = resolve(mounts)
        .into_iter()
        .filter_map(|(_, disk)| disk)
        .collect();
    disks.sort();
    disks.dedup();
    for disk in disks {
        let entry = history.disks.entry(disk.clone()).or_default();
        entry.last_attempt = Some(now);
        match sample_disk(&tool, &disk, now) {
            Outcome::Read { reading, model } => {
                let previous = entry.readings.last().cloned();
                alerts.extend(changes(previous.as_ref(), &reading, &disk));
                entry.readings.push(reading);
                entry
                    .readings
                    .retain(|r| now.saturating_sub(r.at) <= RETENTION_SECS);
                entry.reachable = true;
                if model.is_some() {
                    entry.model = model;
                }
            }
            Outcome::Unavailable { model } => {
                entry.reachable = false;
                if model.is_some() {
                    entry.model = model;
                }
            }
        }
    }
    // Persist before reporting alerts so a crash cannot repeat them.
    let _ = save(&history_path, &history);
    if !alerts.is_empty() {
        let log_path = dir.join(ALERTS_FILE);
        let mut log: AlertLog = load(&log_path);
        log.alerts.extend(alerts.iter().cloned());
        let excess = log.alerts.len().saturating_sub(MAX_ALERTS);
        log.alerts.drain(..excess);
        let _ = save(&log_path, &log);
    }
    alerts
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct AlertLog {
    alerts: Vec<Alert>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    Warning,
    /// The connection hides SMART; `latest` is the last good reading.
    Unavailable,
    /// Never sampled, or the disk could not be identified.
    Unknown,
}

#[derive(Clone, Debug, Serialize)]
pub struct DriveCard {
    pub mount: String,
    pub disk: Option<String>,
    pub model: Option<String>,
    pub status: Status,
    pub reachable: bool,
    /// The latest successful reading, with its date in `at`.
    pub latest: Option<Reading>,
    /// Successful readings inside the retention window, oldest first.
    pub history: Vec<Reading>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub tool_available: bool,
    pub sampled_at: Option<u64>,
    pub drives: Vec<DriveCard>,
    /// Newest first.
    pub alerts: Vec<Alert>,
}

/// The saved view for the given mounts. Never runs smartctl.
pub fn report(dir: &Path, candidates: &[PathBuf], mounts: &[String], now: u64) -> Report {
    let history: History = load(&dir.join(HISTORY_FILE));
    let log: AlertLog = load(&dir.join(ALERTS_FILE));
    let drives = resolve(mounts)
        .into_iter()
        .map(|(mount, disk)| {
            let entry = disk.as_ref().and_then(|d| history.disks.get(d));
            let readings: Vec<Reading> = entry
                .map(|e| {
                    e.readings
                        .iter()
                        .filter(|r| now.saturating_sub(r.at) <= RETENTION_SECS)
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            let latest = readings.last().cloned();
            let reachable = entry.is_some_and(|e| e.reachable);
            let status = match (&disk, &latest) {
                (None, _) => Status::Unknown,
                (Some(_), None) => {
                    if entry.is_some_and(|e| e.last_attempt.is_some()) {
                        Status::Unavailable
                    } else {
                        Status::Unknown
                    }
                }
                (Some(_), Some(_)) if !reachable => Status::Unavailable,
                (Some(_), Some(reading)) if reading.is_warning() => Status::Warning,
                (Some(_), Some(_)) => Status::Ok,
            };
            DriveCard {
                mount,
                disk: disk.clone(),
                model: entry.and_then(|e| e.model.clone()),
                status,
                reachable,
                latest,
                history: readings,
            }
        })
        .collect();
    let mut alerts = log.alerts;
    alerts.sort_by_key(|a| std::cmp::Reverse(a.at));
    alerts.truncate(20);
    Report {
        tool_available: find_tool(candidates).is_some(),
        sampled_at: history.last_sample,
        drives,
        alerts,
    }
}
