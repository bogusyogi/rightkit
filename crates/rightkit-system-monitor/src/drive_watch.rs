//! Background SMART watch for every drive smartctl lists, identified by model name, merged with the readings the
//! resident engine saved in the same folder. `drive_health_windows` is the per-mount view; this is the per-drive one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::drive_health::{HISTORY_FILE, Reading};
use crate::smartctl;

const SAMPLE_SECONDS: u64 = 600;
const FILE_MAX: usize = 256 * 1024;
const PASSES_PER_HOUR: u32 = 6;
const MAX_DRIVES: usize = smartctl::MAX_DRIVES;

/// What the application supplies to the watch.
pub struct Policy {
    pub enabled: fn() -> bool,
    /// The smartctl to run, when one is installed.
    pub tool: fn() -> Option<PathBuf>,
    /// The folder holding the engine's history and this watch's saved readings.
    pub dir: fn() -> Option<PathBuf>,
    /// Told the size of each history file about to be read.
    pub history_read: fn(u64),
    pub hourly: fn(),
    pub log: fn(&str, &[(&str, &str)]),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    pub name: String,
    pub last: Option<Reading>,
    pub reachable: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Report {
    Pending,
    Missing,
    Drives(Vec<Drive>),
}

impl Report {
    /// The whole degrees Celsius of the drive a volume sits on: the drive reported as `name`,
    /// or for the system volume the only drive there is. `None` when it is out of reach or
    /// states no temperature.
    pub fn volume_celsius(&self, name: &str, system: bool) -> Option<i64> {
        let Report::Drives(drives) = self else {
            return None;
        };
        let drive = match drives.as_slice() {
            [only] if system => Some(only),
            _ => drives.iter().find(|d| d.name.eq_ignore_ascii_case(name)),
        }?;
        let celsius = drive
            .last
            .as_ref()
            .filter(|_| drive.reachable)
            .and_then(|reading| reading.temperature_c)
            .filter(|c| c.is_finite())?;
        Some(celsius.round() as i64)
    }
}

static REPORT: Mutex<Report> = Mutex::new(Report::Pending);

pub fn current() -> Report {
    REPORT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

fn publish(report: Report) {
    *REPORT.lock().unwrap_or_else(PoisonError::into_inner) = report;
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn start(policy: &'static Policy) {
    let spawned = std::thread::Builder::new()
        .name("drive-health".into())
        .spawn(move || worker(policy));
    if let Err(error) = spawned {
        (policy.log)(
            "drive_health_thread_failed",
            &[("reason", error.to_string().as_str())],
        );
    }
}

struct Quiet {
    unreached: Vec<String>,
    passes: u32,
}

fn worker(policy: &Policy) {
    let mut known = load(policy);
    let mut quiet: Option<Quiet> = None;
    let mut passes = 0u32;
    loop {
        if (policy.enabled)() {
            match (policy.tool)() {
                None => {
                    for drive in known.values_mut() {
                        drive.reachable = false;
                    }
                    merge_engine(policy, &mut known, &mut quiet);
                    if known.is_empty() {
                        publish(Report::Missing);
                    } else {
                        publish(Report::Drives(known.values().cloned().collect()));
                        save(policy, &known);
                    }
                }
                Some(tool) => {
                    sample(&tool, &mut known);
                    merge_engine(policy, &mut known, &mut quiet);
                    publish(Report::Drives(known.values().cloned().collect()));
                    save(policy, &known);
                }
            }
        }
        passes += 1;
        if passes == PASSES_PER_HOUR {
            passes = 0;
            (policy.hourly)();
        }
        rightkit_wait::named("drive health sample").settle(Duration::from_secs(SAMPLE_SECONDS));
    }
}

fn sample(tool: &Path, known: &mut BTreeMap<String, Drive>) {
    let at = now_secs();
    for drive in known.values_mut() {
        drive.reachable = false;
    }
    let Some(devices) = smartctl::scan(tool) else {
        return;
    };
    for device in devices {
        let read = smartctl::read_device(tool, &device, at);
        let name = read.name;
        let entry = known.entry(name.clone()).or_insert(Drive {
            name,
            last: None,
            reachable: false,
        });
        if let Some(reading) = read.reading {
            entry.last = Some(reading);
            entry.reachable = true;
        }
    }
}

fn merge_engine(policy: &Policy, known: &mut BTreeMap<String, Drive>, quiet: &mut Option<Quiet>) {
    let Some(dir) = (policy.dir)() else {
        return;
    };
    let unreached: Vec<String> = known
        .values()
        .filter(|drive| !drive.reachable)
        .map(|drive| drive.name.clone())
        .collect();
    if let Some(last) = quiet.as_mut()
        && last.unreached == unreached
        && last.passes < PASSES_PER_HOUR
    {
        last.passes += 1;
        return;
    }
    if let Ok(meta) = std::fs::metadata(dir.join(HISTORY_FILE))
        && meta.len() <= smartctl::HISTORY_MAX
    {
        (policy.history_read)(meta.len());
    }
    let mut current = false;
    let now = now_secs();
    for (name, reading) in smartctl::engine_readings(&dir) {
        let wanted = smartctl::model_key(&name);
        if let Some(drive) = known
            .values_mut()
            .find(|d| smartctl::model_key(&d.name) == wanted)
        {
            if let Some(reachable) = smartctl::engine_merge(
                drive.reachable,
                drive.last.as_ref().map(|last| last.at),
                reading.at,
                now,
            ) {
                current |= reachable;
                drive.reachable = reachable;
                drive.last = Some(reading);
            }
            continue;
        }
        let reachable = smartctl::engine_fresh(reading.at, now);
        current |= reachable;
        known.insert(
            name.clone(),
            Drive {
                name,
                reachable,
                last: Some(reading),
            },
        );
    }
    *quiet = (!current).then_some(Quiet {
        unreached,
        passes: 1,
    });
}

#[derive(Default, Deserialize, Serialize)]
struct Saved {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    disks: Vec<SavedDisk>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedDisk {
    name: String,
    at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    passed: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    temperature_c: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wear_percent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    media_errors: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    critical_warning: Option<u32>,
}

fn store_path(policy: &Policy) -> Option<PathBuf> {
    (policy.dir)().map(|dir| dir.join("drive-health.json"))
}

fn load(policy: &Policy) -> BTreeMap<String, Drive> {
    let saved: Saved = store_path(policy)
        .and_then(|path| std::fs::read(path).ok())
        .filter(|bytes| bytes.len() <= FILE_MAX)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    saved
        .disks
        .into_iter()
        .take(MAX_DRIVES)
        .map(|disk| {
            let last = Reading {
                at: disk.at,
                passed: disk.passed.map(|p| p != 0),
                temperature_c: disk.temperature_c,
                wear_percent: disk.wear_percent,
                written_bytes: disk.written_bytes,
                power_on_hours: None,
                critical_warning: disk.critical_warning,
                media_errors: disk.media_errors,
                self_tests: Vec::new(),
            };
            let drive = Drive {
                name: disk.name.clone(),
                last: Some(last),
                reachable: false,
            };
            (disk.name, drive)
        })
        .collect()
}

fn save(policy: &Policy, known: &BTreeMap<String, Drive>) {
    let Some(path) = store_path(policy) else {
        return;
    };
    let disks = known
        .values()
        .filter_map(|drive| {
            let last = drive.last.as_ref()?;
            Some(SavedDisk {
                name: drive.name.clone(),
                at: last.at,
                passed: last.passed.map(u8::from),
                temperature_c: last.temperature_c.filter(|t| t.is_finite()),
                wear_percent: last.wear_percent,
                written_bytes: last.written_bytes,
                media_errors: last.media_errors,
                critical_warning: last.critical_warning,
            })
        })
        .collect();
    let Ok(body) = serde_json::to_vec(&Saved { version: 1, disks }) else {
        return;
    };
    if let Some(dir) = path.parent()
        && let Err(error) = std::fs::create_dir_all(dir)
    {
        (policy.log)(
            "drive_health_dir_failed",
            &[("reason", error.to_string().as_str())],
        );
    }
    if let Err(error) = rightkit_fs::atomic_write(&path, &body) {
        (policy.log)(
            "drive_health_save_failed",
            &[("reason", error.to_string().as_str())],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> Option<PathBuf> {
        Some(std::env::temp_dir().join(format!("drive-watch-{}", std::process::id())))
    }

    #[test]
    fn saved_readings_load_back_as_unreachable() {
        let policy = Policy {
            enabled: || false,
            tool: || None,
            dir,
            history_read: |_| {},
            hourly: || {},
            log: |_, _| {},
        };
        let reading = Reading {
            at: 7,
            passed: Some(true),
            temperature_c: Some(30.0),
            wear_percent: Some(1),
            written_bytes: Some(2),
            power_on_hours: None,
            critical_warning: Some(0),
            media_errors: Some(0),
            self_tests: Vec::new(),
        };
        let drive = Drive {
            name: "disk".into(),
            last: Some(reading),
            reachable: true,
        };
        save(
            &policy,
            &BTreeMap::from([("disk".to_string(), drive.clone())]),
        );
        let loaded = load(&policy);
        std::fs::remove_dir_all(dir().unwrap()).unwrap();
        assert_eq!(
            loaded.get("disk"),
            Some(&Drive {
                reachable: false,
                ..drive
            })
        );
    }
}
