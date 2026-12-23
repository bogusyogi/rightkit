//! Memory soak of running processes the caller names (rightkit#894): an idle phase, then an
//! active phase in which the caller's closure changes the inputs, a footprint budget per process
//! and a growth check per phase.
//!
//! Every figure is a sample of the live process
//! ([`rightkit_child_process::process_usage_of_identity`]); nothing is estimated or filled in. A
//! process that exits or a sample that cannot be read ends the soak with an error or a failure.
//! `footprint_bytes` is `ri_phys_footprint` on macOS and private bytes on Windows.
//!
//! [`run`] writes `memory-soak.json` into the report directory; [`SoakReport::record`] hashes it
//! into an evidence [`Bundle`]. For allocation stacks on macOS, launch the target with
//! [`MALLOC_STACK_LOGGING`] set: a failed soak then runs `heap -s` and `malloc_history` on it.

use crate::evidence::{Bundle, CheckStatus};
use crate::util::{err, Error, Result};
use rightkit_child_process::{process_usage_of_identity, AdoptedIdentity};
use serde::Serialize;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The shortest idle phase and the shortest active phase a passing soak may have.
pub const MIN_PHASE: Duration = Duration::from_secs(300);
/// The fewest samples a phase needs before growth can be judged.
pub const MIN_SAMPLES: usize = 6;
/// Environment variable to set when launching a target whose allocations should be attributable.
pub const MALLOC_STACK_LOGGING: (&str, &str) = ("MallocStackLogging", "1");

/// One process under the soak and its footprint budget.
#[derive(Debug, Clone)]
pub struct SoakTarget {
    pub name: String,
    pub pid: u32,
    pub budget_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct Soak {
    pub idle: Duration,
    pub active: Duration,
    /// Time between samples.
    pub interval: Duration,
    /// Footprint slope above which a phase that keeps rising fails.
    pub max_slope_bytes_per_min: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Idle,
    Active,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Sample {
    pub phase: Phase,
    pub elapsed_ms: u64,
    pub footprint_bytes: u64,
    pub resident_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SoakFailure {
    /// The phase was configured shorter than [`MIN_PHASE`].
    PhaseTooShort {
        phase: Phase,
    },
    /// Fewer than [`MIN_SAMPLES`] samples.
    TooFewSamples {
        phase: Phase,
        samples: usize,
    },
    OverBudget {
        peak_bytes: u64,
        budget_bytes: u64,
    },
    /// The medians of the three thirds of the phase rise and the slope is over the limit.
    Growth {
        phase: Phase,
        slope_bytes_per_min: i64,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessSoak {
    pub name: String,
    pub pid: u32,
    pub budget_bytes: u64,
    pub peak_footprint_bytes: u64,
    pub failures: Vec<SoakFailure>,
    /// Allocation listings written for a failed process.
    pub attribution: Vec<PathBuf>,
    /// Why a failed process has no listing, or only some.
    pub attribution_unavailable: Vec<String>,
    pub samples: Vec<Sample>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SoakReport {
    pub idle_ms: u64,
    pub active_ms: u64,
    pub interval_ms: u64,
    pub max_slope_bytes_per_min: u64,
    pub processes: Vec<ProcessSoak>,
    #[serde(skip)]
    pub path: PathBuf,
}

impl SoakReport {
    pub fn passed(&self) -> bool {
        self.processes.iter().all(|p| p.failures.is_empty())
    }

    /// Hashes the report and any attribution into `bundle` and adds the `memory-soak` check.
    pub fn record(&self, bundle: &mut Bundle) -> Result<()> {
        let mut names = vec!["memory-soak".to_string()];
        bundle.add_artifact("memory-soak", &self.path)?;
        for path in self.processes.iter().flat_map(|p| &p.attribution) {
            let file = path.file_name().unwrap_or_default().to_string_lossy();
            let name = format!("memory-soak/{file}");
            bundle.add_artifact(&name, path)?;
            names.push(name);
        }
        let status = if self.passed() {
            CheckStatus::Passed
        } else {
            CheckStatus::Failed
        };
        let failures: Vec<_> = self
            .processes
            .iter()
            .map(|p| serde_json::json!({"name": p.name, "failures": p.failures}))
            .collect();
        bundle.add_check("memory-soak", status, serde_json::json!(failures), &names)
    }
}

/// Samples every target through the idle phase and then the active phase, calling `drive` with
/// the step number before each active sample, and writes the report into `dir`.
pub fn run(
    soak: &Soak,
    targets: &[SoakTarget],
    dir: &Path,
    mut drive: impl FnMut(u64) -> Result<()>,
) -> Result<SoakReport> {
    if targets.is_empty() {
        return err("memory soak needs at least one process");
    }
    if soak.interval.is_zero() {
        return err("memory soak needs a sample interval above zero");
    }
    let io = |what: &str, e: std::io::Error| Error(format!("memory soak: {what}: {e}"));
    let identities = targets
        .iter()
        .map(|t| {
            let pid = NonZeroU32::new(t.pid).ok_or_else(|| Error("pid 0".into()))?;
            AdoptedIdentity::capture(pid)
                .map_err(|e| io(&t.name, e))?
                .ok_or_else(|| Error(format!("memory soak: {}: no process {}", t.name, t.pid)))
        })
        .collect::<Result<Vec<_>>>()?;

    let mut samples: Vec<Vec<Sample>> = targets.iter().map(|_| Vec::new()).collect();
    let started = Instant::now();
    for (phase, length) in [(Phase::Idle, soak.idle), (Phase::Active, soak.active)] {
        let began = Instant::now();
        let mut step = 0;
        while began.elapsed() < length {
            if phase == Phase::Active {
                drive(step)?;
                step += 1;
            }
            for ((target, identity), taken) in targets.iter().zip(&identities).zip(&mut samples) {
                let usage = process_usage_of_identity(identity)
                    .map_err(|e| io(&target.name, e))?
                    .ok_or_else(|| {
                        Error(format!(
                            "memory soak: {} exited during the soak",
                            target.name
                        ))
                    })?
                    .usage;
                taken.push(Sample {
                    phase,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    footprint_bytes: usage.footprint_bytes,
                    resident_bytes: usage.resident_bytes,
                });
            }
            std::thread::sleep(soak.interval.min(length.saturating_sub(began.elapsed())));
        }
    }

    std::fs::create_dir_all(dir).map_err(|e| io("report directory", e))?;
    let processes = targets
        .iter()
        .zip(samples)
        .map(|(target, samples)| {
            let peak = samples.iter().map(|s| s.footprint_bytes).max().unwrap_or(0);
            let mut failures = Vec::new();
            if peak > target.budget_bytes {
                failures.push(SoakFailure::OverBudget {
                    peak_bytes: peak,
                    budget_bytes: target.budget_bytes,
                });
            }
            for (phase, length) in [(Phase::Idle, soak.idle), (Phase::Active, soak.active)] {
                judge(soak, phase, length, &samples, &mut failures);
            }
            let grew_or_over = failures.iter().any(|f| {
                matches!(
                    f,
                    SoakFailure::OverBudget { .. } | SoakFailure::Growth { .. }
                )
            });
            let (attribution, attribution_unavailable) = if grew_or_over {
                attribute(target.pid, dir)
            } else {
                Default::default()
            };
            ProcessSoak {
                name: target.name.clone(),
                pid: target.pid,
                budget_bytes: target.budget_bytes,
                peak_footprint_bytes: peak,
                failures,
                attribution,
                attribution_unavailable,
                samples,
            }
        })
        .collect();
    let report = SoakReport {
        idle_ms: soak.idle.as_millis() as u64,
        active_ms: soak.active.as_millis() as u64,
        interval_ms: soak.interval.as_millis() as u64,
        max_slope_bytes_per_min: soak.max_slope_bytes_per_min,
        processes,
        path: dir.join("memory-soak.json"),
    };
    let json = serde_json::to_vec_pretty(&report)
        .map_err(|e| Error(format!("memory soak: report: {e}")))?;
    std::fs::write(&report.path, json).map_err(|e| io("report", e))?;
    Ok(report)
}

fn judge(
    soak: &Soak,
    phase: Phase,
    length: Duration,
    samples: &[Sample],
    failures: &mut Vec<SoakFailure>,
) {
    if length < MIN_PHASE {
        failures.push(SoakFailure::PhaseTooShort { phase });
    }
    let in_phase: Vec<&Sample> = samples.iter().filter(|s| s.phase == phase).collect();
    if in_phase.len() < MIN_SAMPLES {
        failures.push(SoakFailure::TooFewSamples {
            phase,
            samples: in_phase.len(),
        });
        return;
    }
    let third = in_phase.len() / 3;
    let median = |part: &[&Sample]| {
        let mut bytes: Vec<u64> = part.iter().map(|s| s.footprint_bytes).collect();
        bytes.sort_unstable();
        bytes[bytes.len() / 2]
    };
    let first = median(&in_phase[..third]);
    let middle = median(&in_phase[third..in_phase.len() - third]);
    let last = median(&in_phase[in_phase.len() - third..]);

    // Least-squares slope of footprint over time.
    let n = in_phase.len() as f64;
    let minutes = |s: &Sample| s.elapsed_ms as f64 / 60_000.0;
    let mean_t = in_phase.iter().map(|s| minutes(s)).sum::<f64>() / n;
    let mean_b = in_phase
        .iter()
        .map(|s| s.footprint_bytes as f64)
        .sum::<f64>()
        / n;
    let (mut top, mut bottom) = (0.0, 0.0);
    for s in &in_phase {
        let dt = minutes(s) - mean_t;
        top += dt * (s.footprint_bytes as f64 - mean_b);
        bottom += dt * dt;
    }
    let slope = if bottom > 0.0 { top / bottom } else { 0.0 };
    if first < middle && middle < last && slope > soak.max_slope_bytes_per_min as f64 {
        failures.push(SoakFailure::Growth {
            phase,
            slope_bytes_per_min: slope as i64,
        });
    }
}

#[cfg(target_os = "macos")]
fn attribute(pid: u32, dir: &Path) -> (Vec<PathBuf>, Vec<String>) {
    // Both tools suspend their target, which would stop the thread waiting for their output.
    if pid == std::process::id() {
        return (
            Vec::new(),
            vec!["a process cannot list its own allocations".to_string()],
        );
    }
    let pid = pid.to_string();
    let (mut written, mut missing) = (Vec::new(), Vec::new());
    for (tool, args) in [
        ("heap", ["-s", pid.as_str()]),
        ("malloc_history", [pid.as_str(), "-allBySize"]),
    ] {
        let path = dir.join(format!("{tool}-{pid}.txt"));
        let outcome = rightkit_child_process::command_std(format!("/usr/bin/{tool}"))
            .args(args)
            .output()
            .map_err(|e| e.to_string())
            .and_then(|out| {
                if !out.status.success() {
                    return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
                }
                std::fs::write(&path, out.stdout).map_err(|e| e.to_string())
            });
        match outcome {
            Ok(()) => written.push(path),
            Err(why) => missing.push(format!("{tool}: {why}")),
        }
    }
    (written, missing)
}

#[cfg(not(target_os = "macos"))]
fn attribute(_pid: u32, _dir: &Path) -> (Vec<PathBuf>, Vec<String>) {
    (
        Vec::new(),
        vec!["allocation listings need macOS heap and malloc_history".to_string()],
    )
}
