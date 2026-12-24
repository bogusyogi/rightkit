//! Background SMART watch for every drive smartctl lists, identified by model and serial number, merged with the
//! readings the resident engine saved in the same folder. `drive_health_windows` is the per-mount view; this is the per-drive one.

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
    /// or for the system volume the only drive there is. `None` when it is out of reach,
    /// states no temperature or shares its name with another drive.
    pub fn volume_celsius(&self, name: &str, system: bool) -> Option<i64> {
        let Report::Drives(drives) = self else {
            return None;
        };
        let drive = match drives.as_slice() {
            [only] if system => Some(only),
            _ => {
                let mut named = drives.iter().filter(|d| d.name.eq_ignore_ascii_case(name));
                // Two drives of one model: which of them holds the volume is not known.
                named.next().filter(|_| named.next().is_none())
            }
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

/// What tells one drive from another. Model names are compared as [`smartctl::model_key`] gives them.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    /// Only the model is known: the drive gave no serial, or the engine or an older file named it.
    Model(String),
    Serial(String, String),
    /// One of several drives of a model without a serial, by its device name. That name can belong
    /// to another drive after a restart, so this one is not saved.
    Device(String, String),
}

type Known = BTreeMap<Key, Drive>;

static REPORT: Mutex<Report> = Mutex::new(Report::Pending);

pub fn current() -> Report {
    REPORT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// The names of the reachable drives whose last reading warns.
pub fn warnings() -> Vec<String> {
    match current() {
        Report::Drives(drives) => drives
            .into_iter()
            .filter(|d| d.reachable && d.last.as_ref().is_some_and(Reading::is_warning))
            .map(|d| d.name)
            .collect(),
        Report::Pending | Report::Missing => Vec::new(),
    }
}

/// One line of a list of drives.
#[derive(Debug, PartialEq)]
pub enum Line<'a> {
    /// A reachable drive's last reading.
    Health(&'a str, &'a Reading),
    /// The drive cannot be asked now.
    Unavailable(&'a str),
    /// What an unreachable drive said last, which may be out of date.
    Stale(&'a Reading),
}

/// One part of what a line says about a reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The drive passed, or is a warning.
    Verdict {
        warning: bool,
    },
    /// Whole degrees Celsius.
    Celsius(i64),
    WearPercent(u32),
    /// Bytes written in all.
    Written(u64),
}

impl Line<'_> {
    /// The parts of a line about a reading, in order: what the drive did not report is left out,
    /// and a stale reading leaves out the written total. None for [`Line::Unavailable`].
    pub fn parts(&self) -> Vec<Part> {
        let (reading, current) = match *self {
            Line::Health(_, reading) => (reading, true),
            Line::Stale(reading) => (reading, false),
            Line::Unavailable(_) => return Vec::new(),
        };
        [
            reading.has_verdict().then(|| Part::Verdict {
                warning: reading.is_warning(),
            }),
            reading
                .temperature_c
                .map(|degrees| Part::Celsius(degrees.round() as i64)),
            reading.wear_percent.map(Part::WearPercent),
            reading.written_bytes.filter(|_| current).map(Part::Written),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// What a list of `drives` shows: a reachable drive with a reading gives its health, an
/// unreachable one says so and then what it said last.
pub fn lines(drives: &[Drive]) -> Vec<Line<'_>> {
    let mut lines = Vec::new();
    for drive in drives {
        let last = drive.last.as_ref();
        if drive.reachable {
            lines.extend(last.map(|last| Line::Health(&drive.name, last)));
        } else {
            lines.push(Line::Unavailable(&drive.name));
            lines.extend(last.map(Line::Stale));
        }
    }
    lines
}

/// `name` in at most `max` characters, a longer one cut and ended with an ellipsis.
pub fn short_name(name: &str, max: usize) -> String {
    if name.chars().count() <= max {
        name.to_string()
    } else {
        let head: String = name.chars().take(max.saturating_sub(1)).collect();
        format!("{}\u{2026}", head.trim_end())
    }
}

fn publish(report: Report) {
    *REPORT.lock().unwrap_or_else(PoisonError::into_inner) = report;
}

pub(crate) fn now_secs() -> u64 {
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

fn sample(tool: &Path, known: &mut Known) {
    let at = now_secs();
    for drive in known.values_mut() {
        drive.reachable = false;
    }
    let Some(devices) = smartctl::scan(tool) else {
        return;
    };
    let reads = devices
        .into_iter()
        .map(|device| {
            let (read, serial) = smartctl::read_device_and_serial(tool, &device, at);
            Pass {
                device: device.name,
                read,
                serial,
            }
        })
        .collect();
    take_pass(known, reads);
}

/// One device read in a pass.
struct Pass {
    device: String,
    read: smartctl::DeviceRead,
    serial: Option<String>,
}

/// Puts the readings of one pass into `known`, whose drives are all marked unreachable.
fn take_pass(known: &mut Known, reads: Vec<Pass>) {
    let mut listed = BTreeMap::<String, usize>::new();
    let mut silent = BTreeMap::<String, usize>::new();
    for pass in &reads {
        let model = smartctl::model_key(&pass.read.name);
        *silent.entry(model.clone()).or_default() += usize::from(pass.read.reading.is_none());
        *listed.entry(model).or_default() += 1;
    }
    let all_gave_serials = reads.iter().all(|pass| pass.serial.is_some());
    let mut seen = Vec::new();
    let mut new_of_model = Vec::new();
    for Pass {
        device,
        read,
        serial,
    } in reads
    {
        let model = smartctl::model_key(&read.name);
        let alone = listed.get(&model) == Some(&1);
        let key = match serial {
            Some(serial) => Key::Serial(model.clone(), serial),
            None if alone => {
                only_of_model(known, &model).unwrap_or_else(|| Key::Model(model.clone()))
            }
            None => Key::Device(model.clone(), device),
        };
        // A row that knew only the model becomes this drive's. With a twin, whose reading it holds is
        // unknown: it goes once every drive of the model has a new one.
        let answered = silent.get(&model) == Some(&0);
        if matches!(key, Key::Serial(..)) && !known.contains_key(&key) {
            new_of_model.push(model.clone());
        }
        let plain = Key::Model(model);
        let earlier = (key != plain && (alone || answered))
            .then(|| known.remove(&plain))
            .flatten()
            .filter(|_| alone)
            .and_then(|drive| drive.last);
        seen.push(key.clone());
        let entry = known.entry(key).or_insert(Drive {
            name: read.name,
            last: None,
            reachable: false,
        });
        if entry.last.is_none() {
            entry.last = earlier;
        }
        // Two devices can give one serial (a drive listed twice, a USB case's own number): the
        // warning is the one to show.
        let warned = entry.reachable && entry.last.as_ref().is_some_and(Reading::is_warning);
        if let Some(reading) = read.reading.filter(|_| !warned) {
            entry.last = Some(reading);
            entry.reachable = true;
        }
    }
    // A drive that is gone in the pass that brings a new one of its model was replaced: its row would
    // stay for good, and keep the engine's readings from the new one. A failing drive can stop telling
    // its serial and even its model, so that is no replacement while any drive listed gave no serial.
    known.retain(|key, drive| {
        seen.contains(key)
            || match key {
                Key::Model(_) => true,
                Key::Serial(model, _) => !(all_gave_serials && new_of_model.contains(model)),
                Key::Device(..) => drive.last.as_ref().is_some_and(Reading::is_warning),
            }
    });
}

/// The key of the drive of `model` when `known` holds exactly one.
fn only_of_model(known: &Known, model: &str) -> Option<Key> {
    let mut found = known
        .iter()
        .filter(|(_, drive)| smartctl::model_key(&drive.name) == model)
        .map(|(key, _)| key);
    let first = found.next()?.clone();
    found.next().is_none().then_some(first)
}

fn merge_engine(policy: &Policy, known: &mut Known, quiet: &mut Option<Quiet>) {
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
        if known
            .values()
            .any(|drive| smartctl::model_key(&drive.name) == wanted)
        {
            // The history has no serial: with two drives of the model, whose reading it is is unknown.
            let Some(drive) = only_of_model(known, &wanted).and_then(|key| known.get_mut(&key))
            else {
                continue;
            };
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
            Key::Model(wanted),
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    serial: Option<String>,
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

fn load(policy: &Policy) -> Known {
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
            let model = smartctl::model_key(&disk.name);
            let key = match disk.serial {
                Some(serial) => Key::Serial(model, serial),
                None => Key::Model(model),
            };
            let drive = Drive {
                name: disk.name,
                last: Some(last),
                reachable: false,
            };
            (key, drive)
        })
        .collect()
}

fn save(policy: &Policy, known: &Known) {
    let Some(path) = store_path(policy) else {
        return;
    };
    let disks = known
        .iter()
        .filter_map(|(key, drive)| {
            let last = drive.last.as_ref()?;
            let serial = match key {
                Key::Model(_) => None,
                Key::Serial(_, serial) => Some(serial.clone()),
                Key::Device(..) => return None,
            };
            Some(SavedDisk {
                name: drive.name.clone(),
                serial,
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
            &Known::from([
                (Key::Model("disk".into()), drive.clone()),
                (Key::Serial("disk".into(), "A1".into()), drive.clone()),
                (Key::Device("disk".into(), "/dev/sda".into()), drive.clone()),
            ]),
        );
        let loaded = load(&policy);
        std::fs::remove_dir_all(dir().unwrap()).unwrap();
        let loaded_drive = Drive {
            reachable: false,
            ..drive
        };
        assert_eq!(
            loaded,
            Known::from([
                (Key::Model("disk".into()), loaded_drive.clone()),
                (Key::Serial("disk".into(), "A1".into()), loaded_drive),
            ])
        );
    }

    fn reading(at: u64, passed: bool) -> Reading {
        Reading {
            at,
            passed: Some(passed),
            temperature_c: None,
            wear_percent: None,
            written_bytes: None,
            power_on_hours: None,
            critical_warning: None,
            media_errors: None,
            self_tests: Vec::new(),
        }
    }

    fn pass(device: &str, serial: Option<&str>, reading: Option<Reading>) -> Pass {
        Pass {
            device: device.into(),
            read: smartctl::DeviceRead {
                name: "SSD 1".into(),
                reading,
            },
            serial: serial.map(str::to_string),
        }
    }

    fn warnings(known: &Known) -> Vec<bool> {
        known
            .values()
            .map(|drive| drive.last.as_ref().is_some_and(Reading::is_warning))
            .collect()
    }

    #[test]
    fn a_healthy_drive_never_hides_a_failing_one_of_its_model() {
        for serials in [[Some("A"), Some("B")], [None, None]] {
            let mut known = Known::new();
            take_pass(
                &mut known,
                vec![
                    pass("/dev/sda", serials[0], Some(reading(1, false))),
                    pass("/dev/sdb", serials[1], Some(reading(1, true))),
                ],
            );
            assert_eq!(warnings(&known), [true, false], "{serials:?}");
        }
        // One serial for both: one row, and it warns.
        let mut known = Known::new();
        take_pass(
            &mut known,
            vec![
                pass("/dev/sda", Some("A"), Some(reading(1, false))),
                pass("/dev/sdb", Some("A"), Some(reading(1, true))),
            ],
        );
        assert_eq!(warnings(&known), [true]);
    }

    #[test]
    fn a_drive_known_by_model_only_keeps_one_row_when_its_serial_is_read() {
        let old = Drive {
            name: "SSD 1".into(),
            last: Some(reading(1, true)),
            reachable: false,
        };
        let mut known = Known::from([(Key::Model("ssd 1".into()), old.clone())]);
        take_pass(&mut known, vec![pass("/dev/sda", Some("A"), None)]);
        let row = Known::from([(Key::Serial("ssd 1".into(), "A".into()), old)]);
        assert_eq!(known, row);
        // A pass in which the drive gives no serial is still about that drive.
        take_pass(&mut known, vec![pass("/dev/sda", None, None)]);
        assert_eq!(known, row);
        // Replaced by another of its model: one row, the new drive's.
        take_pass(&mut known, vec![pass("/dev/sda", Some("B"), None)]);
        let keys: Vec<_> = known.keys().cloned().collect();
        assert_eq!(keys, [Key::Serial("ssd 1".into(), "B".into())]);
    }

    #[test]
    fn a_warning_stays_until_a_new_reading_replaces_it() {
        let warned = Drive {
            name: "SSD 1".into(),
            last: Some(reading(1, false)),
            reachable: false,
        };
        let mut known = Known::from([(Key::Model("ssd 1".into()), warned)]);
        let silent = || vec![pass("/dev/sda", None, None), pass("/dev/sdb", None, None)];
        take_pass(&mut known, silent());
        assert!(warnings(&known).contains(&true));

        let mut known = Known::new();
        take_pass(
            &mut known,
            vec![
                pass("/dev/sda", None, Some(reading(1, false))),
                pass("/dev/sdb", None, Some(reading(1, true))),
            ],
        );
        take_pass(&mut known, silent());
        assert_eq!(warnings(&known), [true, false]);

        // A failing drive that no longer says what it is, or is not listed for a while.
        let mute = || Pass {
            device: "/dev/sda".into(),
            read: smartctl::DeviceRead {
                name: "/dev/sda".into(),
                reading: None,
            },
            serial: None,
        };
        for serials in [[Some("A"), Some("B")], [None, None]] {
            let mut known = Known::new();
            let healthy = || pass("/dev/sdb", serials[1], Some(reading(2, true)));
            take_pass(
                &mut known,
                vec![
                    pass("/dev/sda", serials[0], Some(reading(1, false))),
                    healthy(),
                ],
            );
            take_pass(&mut known, vec![mute(), healthy()]);
            assert!(warnings(&known).contains(&true), "{serials:?}");
            take_pass(&mut known, vec![healthy()]);
            assert!(warnings(&known).contains(&true), "{serials:?}");
        }

        // One twin answers: the old warning may be the other's.
        let mut known = Known::from([(
            Key::Model("ssd 1".into()),
            Drive {
                name: "SSD 1".into(),
                last: Some(reading(1, false)),
                reachable: false,
            },
        )]);
        take_pass(
            &mut known,
            vec![
                pass("/dev/sda", Some("A"), None),
                pass("/dev/sdb", Some("B"), Some(reading(2, true))),
            ],
        );
        assert!(warnings(&known).contains(&true));
    }
}

#[cfg(test)]
mod line_tests {
    use super::*;

    #[test]
    fn an_unreachable_drive_says_so_before_its_old_reading() {
        let reading = Reading {
            at: 1,
            passed: Some(true),
            temperature_c: None,
            wear_percent: None,
            written_bytes: None,
            power_on_hours: None,
            critical_warning: None,
            media_errors: None,
            self_tests: Vec::new(),
        };
        let drive = |name: &str, last: Option<&Reading>, reachable| Drive {
            name: name.into(),
            last: last.cloned(),
            reachable,
        };
        let drives = [
            drive("a", Some(&reading), true),
            drive("b", None, true),
            drive("c", Some(&reading), false),
        ];
        assert_eq!(
            lines(&drives),
            [
                Line::Health("a", &reading),
                Line::Unavailable("c"),
                Line::Stale(&reading)
            ]
        );
    }

    #[test]
    fn a_line_leaves_out_what_was_not_reported_and_a_stale_one_the_written_total() {
        let silent = Reading {
            at: 1,
            passed: None,
            temperature_c: None,
            wear_percent: None,
            written_bytes: None,
            power_on_hours: None,
            critical_warning: None,
            media_errors: None,
            self_tests: Vec::new(),
        };
        assert_eq!(Line::Health("a", &silent).parts(), []);
        let full = Reading {
            passed: Some(true),
            temperature_c: Some(30.6),
            wear_percent: Some(4),
            written_bytes: Some(9),
            ..silent.clone()
        };
        let told = [
            Part::Verdict { warning: false },
            Part::Celsius(31),
            Part::WearPercent(4),
        ];
        assert_eq!(
            Line::Health("a", &full).parts(),
            [told[0], told[1], told[2], Part::Written(9)]
        );
        assert_eq!(Line::Stale(&full).parts(), told);
        assert_eq!(Line::Unavailable("a").parts(), []);
        let failing = Reading {
            media_errors: Some(1),
            ..silent
        };
        assert_eq!(
            Line::Stale(&failing).parts(),
            [Part::Verdict { warning: true }]
        );
    }
}
