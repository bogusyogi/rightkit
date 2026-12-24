pub mod areas;
pub mod cli;
pub mod knobs;
pub mod own_usage;
pub mod recorder;
pub mod report;
pub mod runs;
pub mod steps;

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use rightkit_daemon::metrics::LATENCY_BOUNDS_MS;
use rightkit_logs::JsonlStore;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub const SCHEMA: u32 = 1;
pub const MINUTE_MS: u64 = 60_000;
const MIB: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Minute,
    Quarter,
    Hour,
}

impl Tier {
    pub const ALL: [Tier; 3] = [Tier::Minute, Tier::Quarter, Tier::Hour];

    pub fn width_ms(self) -> u64 {
        match self {
            Tier::Minute => MINUTE_MS,
            Tier::Quarter => 15 * MINUTE_MS,
            Tier::Hour => 60 * MINUTE_MS,
        }
    }

    pub fn store(self, dir: &Path) -> JsonlStore {
        let (name, older) = match self {
            Tier::Minute => ("m1.jsonl", 2),
            Tier::Quarter => ("m15.jsonl", 3),
            Tier::Hour => ("h1.jsonl", 4),
        };
        open(dir.join(name), 4 * MIB, older)
    }
}

fn open(path: PathBuf, bytes: u64, older: u32) -> JsonlStore {
    JsonlStore::new(path, bytes)
        .with_generations(older)
        .with_owner_only(true)
        .with_cross_process_lock()
}

pub fn now_ms() -> u64 {
    u64::try_from(rightkit_time::unix_millis_now()).unwrap_or(0)
}

pub fn folder(state: &Path) -> PathBuf {
    state.join("measure")
}

pub fn cli_store(dir: &Path) -> JsonlStore {
    open(dir.join("cli.jsonl"), 2 * MIB, 2)
}

pub fn runs_store(dir: &Path) -> JsonlStore {
    open(dir.join("runs.jsonl"), MIB, 1)
}

pub fn append<T: Serialize>(store: &JsonlStore, record: &T) -> io::Result<()> {
    if let Some(parent) = store.path().parent() {
        std::fs::create_dir_all(parent)?;
    }
    let value = serde_json::to_value(record).map_err(io::Error::other)?;
    store.append_value(&value)
}

pub fn read<T: DeserializeOwned>(store: &JsonlStore) -> io::Result<Vec<T>> {
    let mut paths = store.generation_paths();
    paths.reverse();
    paths.push(store.path().to_path_buf());
    let mut records = Vec::new();
    for path in paths {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        records.extend(
            text.lines()
                .filter_map(|line| serde_json::from_str::<T>(line).ok()),
        );
    }
    Ok(records)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CliRun {
    pub ts: u64,
    pub cmd: String,
    pub exit: u8,
    pub ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rss_mb: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Window {
    pub v: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    pub ts: u64,
    pub w: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub p: BTreeMap<String, Process>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub o: BTreeMap<String, Operation>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub q: BTreeMap<String, Gauge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own: Option<Own>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Process {
    pub g: String,
    pub w: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fp: Option<[u64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rss: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rd: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wr: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wk: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thr: Option<[u64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<[u64; 2]>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Operation {
    pub n: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub e: BTreeMap<String, u64>,
    pub b: Vec<u64>,
    pub s: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Gauge {
    pub l: u64,
    pub m: u64,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Own {
    pub us: u64,
    pub bytes: u64,
}

fn sum(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (a, b) => a.or(b),
    }
}

fn last_max(earlier: Option<[u64; 2]>, later: Option<[u64; 2]>) -> Option<[u64; 2]> {
    match (earlier, later) {
        (Some(a), Some(b)) => Some([b[0], a[1].max(b[1])]),
        (a, b) => b.or(a),
    }
}

impl Window {
    pub fn merge(&mut self, later: &Window) {
        self.w += later.w;
        if later.build.is_some() {
            self.build = later.build.clone();
        }
        for (name, next) in &later.p {
            match self.p.get_mut(name) {
                Some(held) => held.merge(next),
                None => {
                    self.p.insert(name.clone(), next.clone());
                }
            }
        }
        for (name, next) in &later.o {
            self.o.entry(name.clone()).or_default().merge(next);
        }
        for (name, next) in &later.q {
            let held = self.q.entry(name.clone()).or_default();
            held.l = next.l;
            held.m = held.m.max(next.m);
        }
        if let Some(next) = later.own {
            let held = self.own.get_or_insert_with(Own::default);
            held.us += next.us;
            held.bytes += next.bytes;
        }
    }
}

impl Process {
    fn merge(&mut self, later: &Process) {
        self.g = later.g.clone();
        self.w += later.w;
        self.cpu = sum(self.cpu, later.cpu);
        self.fp = last_max(self.fp, later.fp);
        self.rss = later.rss.or(self.rss);
        self.rd = sum(self.rd, later.rd);
        self.wr = sum(self.wr, later.wr);
        self.wk = sum(self.wk, later.wk);
        self.thr = last_max(self.thr, later.thr);
        self.h = last_max(self.h, later.h);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Latency {
    Within(u64),
    Over(u64),
}

impl Latency {
    pub fn ms(self) -> u64 {
        match self {
            Latency::Within(ms) | Latency::Over(ms) => ms,
        }
    }

    pub fn text(self) -> String {
        match self {
            Latency::Within(ms) => format!("<={ms} ms"),
            Latency::Over(ms) => format!(">{ms} ms"),
        }
    }
}

impl Operation {
    pub fn merge(&mut self, later: &Operation) {
        self.n += later.n;
        self.s += later.s;
        self.x = self.x.max(later.x);
        for (code, count) in &later.e {
            *self.e.entry(code.clone()).or_default() += count;
        }
        if self.b.len() < later.b.len() {
            self.b.resize(later.b.len(), 0);
        }
        for (held, next) in self.b.iter_mut().zip(&later.b) {
            *held += next;
        }
    }

    pub fn errors(&self) -> u64 {
        self.e.values().sum()
    }

    pub fn percentile(&self, percent: u64) -> Option<Latency> {
        let total: u64 = self.b.iter().sum();
        if total == 0 {
            return None;
        }
        let rank = (total * percent).div_ceil(100).max(1);
        let mut seen = 0;
        for (index, count) in self.b.iter().enumerate() {
            seen += count;
            if seen >= rank {
                return Some(match LATENCY_BOUNDS_MS.get(index) {
                    Some(bound) => Latency::Within(*bound),
                    None => Latency::Over(LATENCY_BOUNDS_MS[LATENCY_BOUNDS_MS.len() - 1]),
                });
            }
        }
        None
    }
}

/// The commit of the running build, from its build stamp.
pub fn build() -> Option<String> {
    rightkit_app_cli::stamp::commit()
}

/// [`note_run`] for a command the program `known` answers to, once it has a state folder. `state`
/// is asked only for a known command.
pub fn note_command(
    state: impl FnOnce() -> Option<PathBuf>,
    command: &str,
    known: impl FnOnce(&str) -> bool,
    exit: u8,
    took: std::time::Duration,
) -> io::Result<()> {
    if !known(command) {
        return Ok(());
    }
    match state().filter(|state| state.is_dir()) {
        Some(state) => note_run(&state, command, exit, took),
        None => Ok(()),
    }
}

/// Records one run of `command` in the measure folder of `state`, with this process's CPU time
/// and resident memory where they can be read.
pub fn note_run(
    state: &Path,
    command: &str,
    exit: u8,
    took: std::time::Duration,
) -> io::Result<()> {
    let usage = rightkit_child_process::process_usage().ok();
    let run = CliRun {
        ts: now_ms(),
        cmd: command.to_string(),
        exit,
        ms: u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
        cpu_ms: usage.map(|usage| (usage.cpu_seconds * 1000.0) as u64),
        rss_mb: usage.map(|usage| usage.resident_bytes / MIB),
    };
    append(&cli_store(&folder(state)), &run)
}

#[cfg(test)]
mod note_command_tests {
    use super::*;

    #[test]
    fn an_unknown_command_asks_for_no_state_folder() {
        let asked = std::cell::Cell::new(false);
        let state = || {
            asked.set(true);
            None
        };
        note_command(state, "typo", |_| false, 2, std::time::Duration::ZERO).unwrap();
        assert!(!asked.get());
    }
}
