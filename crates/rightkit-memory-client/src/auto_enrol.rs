//! Automatic repository enrolment: folders a host saw become git roots once a day, are worked in
//! batches, initialised and built through the resident, and retried with a doubling wait.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};
use std::thread;
use std::time::Duration;

use rightkit_child_process::RunOptions;
use serde_json::{json, Value};

use crate::enrolment::{self, Entry};
use crate::host_client::{resident_build, run_bounded, Build, OVER_SNAPSHOT_LIMIT};

/// What only the host knows.
pub trait AutoEnrolHost: Send + Sync + 'static {
    fn enabled(&self) -> bool;
    /// Where the enrolment mapping is kept.
    fn state_dir(&self) -> PathBuf;
    fn home(&self) -> PathBuf;
    /// The project registry file.
    fn registry(&self) -> Option<PathBuf>;
    /// The engine program; `None` when not installed.
    fn binary(&self) -> Option<PathBuf>;
    fn engine_state_dir(&self) -> Option<PathBuf>;
    fn info(&self, fields: Value);
    fn error(&self, fields: Value);
}

pub struct AutoEnrolLimits {
    pub lock_label: &'static str,
    pub thread_name: &'static str,
    pub max_roots_per_pass: usize,
    pub enrol_deadline: Duration,
    pub build_deadline: Duration,
    pub stdout_cap: usize,
    pub stderr_cap: usize,
    pub backoff_min_secs: u64,
    pub backoff_max_secs: u64,
    /// Why a root the person unenrolled is skipped.
    pub unenrolled_reason: &'static str,
}

#[derive(Default)]
struct State {
    resolved: HashMap<PathBuf, (u64, Option<PathBuf>)>,
    attempted: HashMap<PathBuf, u64>,
    retry_at: HashMap<PathBuf, u64>,
    skipped: HashSet<PathBuf>,
    pending: Vec<PathBuf>,
    running: bool,
}

/// One `static` per host.
pub struct AutoEnrol<H: AutoEnrolHost> {
    host: H,
    limits: AutoEnrolLimits,
    state: Mutex<Option<State>>,
    seeded: Once,
}

impl<H: AutoEnrolHost> AutoEnrol<H> {
    pub const fn new(host: H, limits: AutoEnrolLimits) -> AutoEnrol<H> {
        AutoEnrol {
            host,
            limits,
            state: Mutex::new(None),
            seeded: Once::new(),
        }
    }

    fn with_state<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        f(guard.get_or_insert_with(State::default))
    }

    fn edit_entry(&self, root: &Path, step: &str, edit: impl FnOnce(&mut Entry)) {
        if let Err(error) =
            enrolment::edit_entry(&self.host.state_dir(), self.limits.lock_label, root, edit)
        {
            self.host
                .error(json!({"root": root.to_string_lossy(), "step": step, "error": error}));
        }
    }

    fn seed_attempts(&self) {
        let Ok(mapping) = enrolment::read_mapping(&self.host.state_dir(), self.limits.lock_label)
        else {
            return;
        };
        self.with_state(|state| {
            for (key, entry) in mapping.roots {
                let key = PathBuf::from(key);
                if let Some(day) = entry.attempted_day {
                    state.attempted.insert(key.clone(), day);
                }
                if entry.skipped_size.is_some() || entry.unenrolled_day.is_some() {
                    state.skipped.insert(key.clone());
                }
                if let Some(at) = entry.next_try {
                    state.retry_at.insert(key, at);
                }
            }
        });
    }

    pub fn note_folders<'a>(&'static self, folders: impl IntoIterator<Item = &'a str>) {
        if !self.host.enabled() {
            return;
        }
        let folders: Vec<PathBuf> = folders
            .into_iter()
            .filter(|folder| !folder.trim().is_empty())
            .map(PathBuf::from)
            .collect();
        if folders.is_empty() {
            return;
        }
        self.seeded.call_once(|| self.seed_attempts());
        let day = enrolment::today();
        let unresolved: Vec<PathBuf> = self.with_state(|state| {
            folders
                .into_iter()
                .filter(|folder| !matches!(state.resolved.get(folder), Some((d, _)) if *d == day))
                .collect()
        });
        let home = self.host.home();
        let found: Vec<(PathBuf, Option<PathBuf>)> = unresolved
            .into_iter()
            .map(|folder| {
                let root = enrolment::git_root(&folder, &home);
                (folder, root)
            })
            .collect();
        let start = self.with_state(|state| {
            for (folder, root) in found {
                state.resolved.insert(folder, (day, root));
            }
            let due: Vec<PathBuf> = {
                let attempted = &state.attempted;
                let retry_at = &state.retry_at;
                let skipped = &state.skipped;
                let now = enrolment::now_secs();
                state
                    .resolved
                    .values()
                    .filter_map(|(_, root)| root.clone())
                    .filter(|root| attempted.get(root) != Some(&day))
                    .filter(|root| !skipped.contains(root))
                    .filter(|root| retry_at.get(root).is_none_or(|at| now >= *at))
                    .collect()
            };
            for root in due {
                if !state.pending.contains(&root) {
                    state.pending.push(root);
                }
            }
            if state.pending.is_empty() || state.running {
                false
            } else {
                state.running = true;
                true
            }
        });
        if start && !self.spawn_worker() {
            self.with_state(|state| state.running = false);
        }
    }

    fn spawn_worker(&'static self) -> bool {
        thread::Builder::new()
            .name(self.limits.thread_name.into())
            .spawn(move || self.worker())
            .is_ok()
    }

    fn stop_worker(&self, unworked: &[PathBuf]) {
        self.with_state(|state| {
            state.pending.clear();
            for root in unworked {
                state.attempted.remove(root);
            }
            state.running = false;
        });
    }

    fn worker(&self) {
        loop {
            if !self.host.enabled() {
                self.stop_worker(&[]);
                return;
            }
            let batch: Vec<PathBuf> = self.with_state(|state| {
                if state.pending.is_empty() {
                    state.running = false;
                    return Vec::new();
                }
                let take = state.pending.len().min(self.limits.max_roots_per_pass);
                let batch: Vec<PathBuf> = state.pending.drain(..take).collect();
                let day = enrolment::today();
                for root in &batch {
                    state.attempted.insert(root.clone(), day);
                }
                batch
            });
            if batch.is_empty() {
                return;
            }
            for (index, root) in batch.iter().enumerate() {
                if !self.host.enabled() {
                    self.stop_worker(&batch[index..]);
                    return;
                }
                self.enrol_and_build(root);
            }
        }
    }

    fn schedule_retry(&self, root: &Path) {
        let prior =
            enrolment::update_mapping(&self.host.state_dir(), self.limits.lock_label, |mapping| {
                let prior = mapping
                    .roots
                    .get(root.to_string_lossy().as_ref())
                    .and_then(|entry| entry.backoff_secs);
                (prior, false)
            })
            .ok()
            .flatten();
        let wait = prior
            .map(|secs| secs.saturating_mul(2))
            .unwrap_or(self.limits.backoff_min_secs)
            .clamp(self.limits.backoff_min_secs, self.limits.backoff_max_secs);
        let at = enrolment::now_secs() + wait;
        self.with_state(|state| {
            state.attempted.remove(root);
            state.retry_at.insert(root.to_path_buf(), at);
        });
        self.edit_entry(root, "retry", |entry| {
            entry.attempted_day = None;
            entry.next_try = Some(at);
            entry.backoff_secs = Some(wait);
        });
    }

    fn enrol_and_build(&self, root: &Path) {
        let root_text = root.to_string_lossy().into_owned();
        let Some(binary) = self.host.binary() else {
            self.host.info(
                json!({"root": root_text, "step": "skipped", "reason": "Membrane is not installed"}),
            );
            return;
        };
        if enrolment::linked_worktree(root) {
            self.host.info(
                json!({"root": root_text, "step": "skipped", "reason": "linked git worktree"}),
            );
            return;
        }
        let nested = match enrolment::nested_repos(root) {
            enrolment::NestedRepos::Absent => None,
            enrolment::NestedRepos::Found => Some("contains other git repositories"),
            enrolment::NestedRepos::Unknown => {
                Some("too many folders to tell whether it contains other git repositories")
            }
        };
        if let Some(reason) = nested {
            self.host
                .info(json!({"root": root_text, "step": "skipped", "reason": reason}));
            return;
        }
        let entry = match enrolment::ensure_entry(
            &self.host.state_dir(),
            self.limits.lock_label,
            self.host.registry().as_deref(),
            root,
            enrolment::today(),
        ) {
            Ok(entry) => entry,
            Err(error) => {
                self.host
                    .error(json!({"root": root_text, "step": "entry", "error": error}));
                return;
            }
        };
        if entry.unenrolled_day.is_some() {
            self.with_state(|state| {
                state.skipped.insert(root.to_path_buf());
            });
            self.host.info(
                json!({"root": root_text, "step": "skipped", "reason": self.limits.unenrolled_reason}),
            );
            return;
        }
        if !entry.bound {
            if let Err(error) = self.init(&binary, &enrolment::init_args(&root_text, &entry)) {
                self.host
                    .error(json!({"root": root_text, "step": "init", "error": error}));
                return;
            }
            self.edit_entry(root, "bound", |entry| entry.bound = true);
        } else if entry.next_try.is_none() {
            self.host.info(
                json!({"root": root_text, "step": "build", "skipped": "bound_root_owned_by_resident"}),
            );
            return;
        }
        match resident_build(
            &binary,
            self.host.engine_state_dir(),
            root,
            self.limits.build_deadline,
        ) {
            Build::Built => {
                self.with_state(|state| {
                    state.retry_at.remove(root);
                });
                self.edit_entry(root, "built", |entry| {
                    entry.next_try = None;
                    entry.backoff_secs = None;
                });
                self.host.info(
                    json!({"root": root_text, "step": "build", "ok": true, "adopted": entry.bound}),
                );
            }
            Build::OverLimit(reason) => {
                self.with_state(|state| {
                    state.skipped.insert(root.to_path_buf());
                    state.retry_at.remove(root);
                });
                self.edit_entry(root, "skipped_size", |entry| {
                    entry.skipped_size = Some(reason.clone());
                    entry.next_try = None;
                    entry.backoff_secs = None;
                });
                self.host.info(
                    json!({"root": root_text, "step": "build", "skipped": OVER_SNAPSHOT_LIMIT, "detail": reason}),
                );
            }
            Build::RetryLater(reason) => {
                self.schedule_retry(root);
                self.host
                    .info(json!({"root": root_text, "step": "build", "retry_later": reason}));
            }
            Build::Failed(error) => self
                .host
                .error(json!({"root": root_text, "step": "build", "error": error})),
        }
    }

    fn init(&self, binary: &Path, args: &[String]) -> Result<(), String> {
        let options = RunOptions::new(self.limits.enrol_deadline)
            .stdout_cap(self.limits.stdout_cap)
            .stderr_cap(self.limits.stderr_cap);
        let done = run_bounded(binary, args, &[], &options)?;
        if !done.status.success() {
            return Err(format!("Membrane exited with {}", done.status));
        }
        Ok(())
    }
}
