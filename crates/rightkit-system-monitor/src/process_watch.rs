//! A process watching itself against budgets: mean CPU, lowest memory and thread count, and bytes
//! written per hour over a window, turned into a health state, a health file and periodic metrics.
//! The host owns the budgets' source, every sentence shown, the health type and the file.

use std::time::Duration;

use rightkit_logs::Level;
use serde_json::{Value, json};

use crate::process_window::{self, Window};

const TICK: Duration = Duration::from_secs(60);
const METRICS_LOG_EVERY: u32 = 5;
const KEEP: usize = 61;
const MB: f64 = 1024.0 * 1024.0;

pub struct Budgets {
    pub cpu_percent: f64,
    /// How long a reading must stay over its budget; the window holds about an hour.
    pub minutes: u64,
    pub footprint_mb: f64,
    pub threads: f64,
    pub write_mb_per_hour: f64,
}

/// One budget broken for the whole span.
pub enum Breach {
    Cpu {
        mean: f64,
    },
    /// The latest footprint, in bytes, when it was readable.
    Memory {
        latest: Option<u64>,
    },
    Threads {
        latest: u32,
    },
    /// Bytes written per hour.
    Writes {
        per_hour: f64,
    },
}

/// What the application supplies to [`run`].
pub trait WatchHost {
    /// The host's health state.
    type Health;

    fn enabled(&self) -> bool;
    fn budgets(&self) -> Budgets;
    fn now_secs(&self) -> i64;
    fn healthy(&self, since: i64) -> Self::Health;
    /// Folds this pass's reasons into `health`; true when the state changed.
    fn settle(&self, health: &mut Self::Health, reasons: Vec<String>, now: i64) -> bool;
    /// The state (`healthy` or `unhealthy`), its reasons and since when.
    fn view<'a>(&self, health: &'a Self::Health) -> (&'a str, &'a [String], i64);
    /// The reason and the detail to show for one breach; [`describe`] unless the host words its own.
    fn describe(&self, breach: &Breach, budgets: &Budgets) -> (String, String) {
        describe(breach, budgets)
    }
    /// The state changed: tell whoever listens.
    fn changed(&self, health: &Self::Health, details: &[String]);
    fn write_file(&self, body: &[u8]) -> std::io::Result<()>;
    /// The watch is off: the health file must not outlive it.
    fn remove_file(&self);
    fn log(&self, level: Level, event: &str, fields: Value);
}

/// The plain sentences of one breach: the budget that was broken, and the reading.
pub fn describe(breach: &Breach, budgets: &Budgets) -> (String, String) {
    let minutes = budgets.minutes;
    match *breach {
        Breach::Cpu { mean } => (
            format!(
                "CPU above {}% for {minutes} min",
                shown(budgets.cpu_percent)
            ),
            format!("CPU {mean:.0}%"),
        ),
        Breach::Memory { latest } => (
            format!(
                "memory above {} MB for {minutes} min",
                shown(budgets.footprint_mb)
            ),
            format!("memory {}", latest.map_or("?".into(), size)),
        ),
        Breach::Threads { latest } => (
            format!(
                "more than {} threads for {minutes} min",
                shown(budgets.threads)
            ),
            format!("{latest} threads"),
        ),
        Breach::Writes { per_hour } => (
            format!(
                "disk writes above {} MB per hour for {minutes} min",
                shown(budgets.write_mb_per_hour)
            ),
            format!("writes {:.0} MB/h", per_hour / MB),
        ),
    }
}

fn shown(value: f64) -> String {
    if (value - value.round()).abs() < 0.05 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

fn size(bytes: u64) -> String {
    let mb = bytes as f64 / MB;
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    }
}

pub fn breaches(window: &Window, budgets: &Budgets) -> Vec<Breach> {
    let span = Duration::from_secs(budgets.minutes * 60);
    let mut found = Vec::new();
    if let Some(mean) = window.cpu_mean(span).filter(|m| *m > budgets.cpu_percent) {
        found.push(Breach::Cpu { mean });
    }
    let footprint_limit = (budgets.footprint_mb * MB) as u64;
    if window
        .footprint_min(span)
        .is_some_and(|least| least > footprint_limit)
    {
        found.push(Breach::Memory {
            latest: window.latest().and_then(|s| s.footprint),
        });
    }
    if window
        .threads_min(span)
        .is_some_and(|least| f64::from(least) > budgets.threads)
    {
        found.push(Breach::Threads {
            latest: window.latest().and_then(|s| s.threads).unwrap_or(0),
        });
    }
    if let Some(per_hour) = window
        .written_per_hour(span)
        .filter(|per_hour| *per_hour > budgets.write_mb_per_hour * MB)
    {
        found.push(Breach::Writes { per_hour });
    }
    found
}

pub fn metrics(window: &Window, budgets: &Budgets) -> Value {
    let span = Duration::from_secs(budgets.minutes * 60);
    let latest = window.latest();
    let interval = window.cpu_intervals(1).and_then(|v| v.first().copied());
    json!({
        "cpuPercentMean": window.cpu_mean(span),
        "cpuPercentLast": interval,
        "footprintMb": latest.and_then(|s| s.footprint).map(|b| (b as f64 / MB).round()),
        "threads": latest.and_then(|s| s.threads),
        "writeMbPerHour": window.written_per_hour(span).map(|b| (b / MB).round()),
        "windowMinutes": budgets.minutes,
    })
}

/// The watch loop. Never returns; the host gives it a thread of its own.
pub fn run<H: WatchHost>(host: &H) -> ! {
    let mut window = Window::new(KEEP);
    let mut health = host.healthy(host.now_secs());
    let mut ticks = 0u32;
    let mut write_failed = false;
    loop {
        if host.enabled() {
            if let Some(sample) = process_window::read() {
                window.push(sample);
                ticks = ticks.wrapping_add(1);
                tick(host, &window, &mut health, ticks, &mut write_failed);
            }
        } else {
            window = Window::new(KEEP);
            health = host.healthy(host.now_secs());
            host.remove_file();
        }
        rightkit_wait::named("watchdog run pause").settle(TICK);
    }
}

fn tick<H: WatchHost>(
    host: &H,
    window: &Window,
    health: &mut H::Health,
    ticks: u32,
    write_failed: &mut bool,
) {
    let budgets = host.budgets();
    let findings: Vec<(String, String)> = breaches(window, &budgets)
        .iter()
        .map(|breach| host.describe(breach, &budgets))
        .collect();
    let unix = host.now_secs();
    let (reasons, details): (Vec<String>, Vec<String>) = findings.into_iter().unzip();
    let readings = metrics(window, &budgets);
    if host.settle(health, reasons, unix) {
        let (state, reasons, _) = host.view(health);
        if state == "unhealthy" {
            host.log(
                Level::Warn,
                "watchdog.trip",
                json!({"reasons": reasons, "details": details, "metrics": readings}),
            );
        } else {
            host.log(Level::Info, "watchdog.clear", json!({"metrics": readings}));
        }
        host.changed(health, &details);
    }
    if ticks % METRICS_LOG_EVERY == 1 {
        host.log(Level::Info, "hub.metrics", readings.clone());
    }
    let (state, reasons, since) = host.view(health);
    let file = json!({
        "state": state,
        "reasons": reasons,
        "details": details,
        "since": since,
        "updated": unix,
        "pid": std::process::id(),
        "metrics": readings,
    });
    let written = serde_json::to_vec(&file)
        .map_err(std::io::Error::other)
        .and_then(|body| host.write_file(&body));
    match written {
        Err(error) if !*write_failed => {
            *write_failed = true;
            host.log(
                Level::Error,
                "watchdog.file_write_failed",
                json!({"error": error.to_string()}),
            );
        }
        Ok(()) => *write_failed = false,
        Err(_) => {}
    }
}

/// The names of the host's settings that hold the budgets.
pub struct BudgetKeys<'a> {
    pub cpu_percent: &'a str,
    pub minutes: &'a str,
    pub footprint_mb: &'a str,
    /// Read for the footprint budget when `footprint_mb` is not set.
    pub memory_cap_mb: &'a str,
    pub threads: &'a str,
    pub write_mb_per_hour: &'a str,
}

impl Budgets {
    /// The budgets the settings say, each with its default. `number` answers the named setting
    /// or the value passed with it.
    pub fn from_settings(keys: &BudgetKeys<'_>, number: impl Fn(&str, f64) -> f64) -> Self {
        Self {
            cpu_percent: number(keys.cpu_percent, 10.0),
            minutes: number(keys.minutes, 10.0).clamp(1.0, 60.0) as u64,
            footprint_mb: number(
                keys.footprint_mb,
                number(keys.memory_cap_mb, crate::memory_guard::DEFAULT_CAP_MB),
            ),
            threads: number(keys.threads, 200.0),
            write_mb_per_hour: number(keys.write_mb_per_hour, 500.0),
        }
    }
}

#[cfg(test)]
mod describe_tests {
    use super::*;

    #[test]
    fn each_breach_names_its_budget_and_its_reading() {
        let budgets = Budgets {
            cpu_percent: 12.5,
            minutes: 10,
            footprint_mb: 300.0,
            threads: 200.0,
            write_mb_per_hour: 500.0,
        };
        assert_eq!(
            describe(&Breach::Cpu { mean: 40.4 }, &budgets),
            ("CPU above 12.5% for 10 min".into(), "CPU 40%".into())
        );
        assert_eq!(
            describe(
                &Breach::Memory {
                    latest: Some(2 * 1024 * 1024 * 1024)
                },
                &budgets
            ),
            (
                "memory above 300 MB for 10 min".into(),
                "memory 2.0 GB".into()
            )
        );
        assert_eq!(
            describe(&Breach::Memory { latest: None }, &budgets).1,
            "memory ?"
        );
        assert_eq!(
            describe(&Breach::Threads { latest: 250 }, &budgets),
            (
                "more than 200 threads for 10 min".into(),
                "250 threads".into()
            )
        );
        assert_eq!(
            describe(
                &Breach::Writes {
                    per_hour: 600.0 * MB
                },
                &budgets
            ),
            (
                "disk writes above 500 MB per hour for 10 min".into(),
                "writes 600 MB/h".into()
            )
        );
    }
}
