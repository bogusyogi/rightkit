//! Cooperative cancellation for requests that have no persisted job row, plus a process-local
//! activity registry: the same registrations can carry a label, a progress fraction and a message,
//! and can be listed, so a UI shows what is running and cancels it by id.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::{JobError, JobResult, JOB_EXISTS};

struct Entry {
    /// Unique per registration, so a stale guard never removes a later registration of its id.
    token: u64,
    flag: Arc<AtomicBool>,
    label: Option<String>,
    message: Option<String>,
    progress: Option<f64>,
    counts: Option<Counts>,
    kind: Option<String>,
    cancellable: bool,
    started: Instant,
}

/// The unit a [`Counts`] pair is worded in (`3 of 25`, `12 of 340 MB`, `40 %`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CountUnit {
    /// Plain items.
    Count,
    /// Bytes; a listing may show them scaled.
    Bytes,
    /// Percent of the total; `done` is read against 100 when `total` is 0.
    Percent,
}

/// Work done out of a total, in one unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Counts {
    /// Units completed so far.
    pub done: u64,
    /// Units in the whole task.
    pub total: u64,
    /// The unit `done` and `total` are counted in.
    pub unit: CountUnit,
}

#[derive(Default)]
struct State {
    next_token: u64,
    map: HashMap<String, Entry>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    revision: AtomicU64,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn bump(&self) {
        self.revision.fetch_add(1, Ordering::SeqCst);
    }
}

/// How to register an activity ([`InlineCancelRegistry::register_with`]). Every field is optional;
/// the default behaves like [`InlineCancelRegistry::register`].
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct ActivityOptions {
    /// Human-readable name shown in a listing.
    pub label: Option<String>,
    /// Initial status message.
    pub message: Option<String>,
    /// Initial progress fraction, `0.0..=1.0` (clamped; NaN is ignored).
    pub progress: Option<f64>,
    /// Use this flag as the cancellation flag instead of a fresh one, so work that already holds
    /// one (a UI cancel token) is cancelled through the registry. It is used as it stands: a flag
    /// that is already set reads as cancelled from the first listing.
    pub flag: Option<Arc<AtomicBool>>,
    /// Done and total counts in a unit, shown next to the label.
    pub counts: Option<Counts>,
    /// What kind of work this is (for example `import`, `export`), for grouping in a listing.
    pub kind: Option<String>,
    /// Whether a cancel control is offered for this activity. Defaults to true; it is a
    /// listing attribute and does not gate [`InlineCancelRegistry::cancel`].
    pub cancellable: Option<bool>,
}

impl ActivityOptions {
    /// Options with nothing set.
    pub fn new() -> Self {
        Self::default()
    }
    /// Sets the listing label.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }
    /// Sets the initial status message.
    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }
    /// Sets the initial progress fraction.
    pub fn progress(mut self, fraction: f64) -> Self {
        self.progress = Some(fraction);
        self
    }
    /// Registers `flag` as the cancellation flag.
    pub fn cancel_flag(mut self, flag: Arc<AtomicBool>) -> Self {
        self.flag = Some(flag);
        self
    }
    /// Sets the done and total counts and their unit.
    pub fn counts(mut self, done: u64, total: u64, unit: CountUnit) -> Self {
        self.counts = Some(Counts { done, total, unit });
        self
    }
    /// Sets the kind of work.
    pub fn kind(mut self, kind: impl Into<String>) -> Self {
        self.kind = Some(kind.into());
        self
    }
    /// Sets whether a cancel control is offered.
    pub fn cancellable(mut self, yes: bool) -> Self {
        self.cancellable = Some(yes);
        self
    }
}

/// One registered activity as of a listing ([`InlineCancelRegistry::list`] / `get`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ActivitySnapshot {
    /// The registered job id.
    pub id: String,
    /// Registration order within the registry (first registered is lowest); unique per
    /// registration, so a reused id gets a new value.
    pub seq: u64,
    pub label: Option<String>,
    pub message: Option<String>,
    /// Progress fraction `0.0..=1.0`, when the work reported one.
    pub progress: Option<f64>,
    /// True once cancellation was requested (the flag reads set).
    pub cancelled: bool,
    /// Time since registration.
    pub elapsed: Duration,
    /// Done and total counts with their unit, when the work reported them.
    pub counts: Option<Counts>,
    /// The kind of work, when one was given.
    pub kind: Option<String>,
    /// Whether a cancel control is offered (see [`ActivityOptions::cancellable`]).
    pub cancellable: bool,
}

fn clean_progress(p: Option<f64>) -> Option<f64> {
    p.filter(|v| !v.is_nan()).map(|v| v.clamp(0.0, 1.0))
}

/// Cloneable, process-local registry for inline requests. Clones share registrations.
///
/// Keep each returned [`InlineJobGuard`] alive until work finishes. Cancellation sets
/// its `Arc<AtomicBool>`; work must observe that flag cooperatively. Nothing is persisted.
///
/// It doubles as an activity registry: [`InlineCancelRegistry::register_with`] attaches a label,
/// progress and message, the guard updates them, [`InlineCancelRegistry::list`] reads them, and
/// [`InlineCancelRegistry::revision`] changes whenever anything listed does, so a UI can poll it
/// cheaply and re-list only on change.
#[derive(Clone, Default)]
pub struct InlineCancelRegistry {
    shared: Arc<Shared>,
}

/// Same registry under the name an app uses when it shows the entries (see
/// [`InlineCancelRegistry::list`]).
pub type ActivityRegistry = InlineCancelRegistry;

impl InlineCancelRegistry {
    /// Creates an independent registry. Share it (or clones) across request handlers.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers `job_id`, rejecting an active duplicate with [`JOB_EXISTS`].
    /// Empty IDs return `bad_input`. Dropping the guard releases the ID, including on unwind.
    pub fn register(&self, job_id: &str) -> JobResult<(InlineJobGuard, Arc<AtomicBool>)> {
        self.register_with(job_id, ActivityOptions::default())
    }

    /// As [`InlineCancelRegistry::register`], with a label, initial progress and message, and
    /// optionally a caller-supplied cancellation flag. The returned flag is the one registered.
    pub fn register_with(
        &self,
        job_id: &str,
        options: ActivityOptions,
    ) -> JobResult<(InlineJobGuard, Arc<AtomicBool>)> {
        if job_id.is_empty() {
            return Err(JobError::new(
                "bad_input",
                "inline job id must not be empty",
            ));
        }
        let mut state = self.shared.lock();
        if state.map.contains_key(job_id) {
            return Err(JobError::new(
                JOB_EXISTS,
                format!("job {job_id} is already running"),
            ));
        }
        let flag = options
            .flag
            .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
        state.next_token += 1;
        let token = state.next_token;
        state.map.insert(
            job_id.to_owned(),
            Entry {
                token,
                flag: Arc::clone(&flag),
                label: options.label,
                message: options.message,
                progress: clean_progress(options.progress),
                counts: options.counts,
                kind: options.kind,
                cancellable: options.cancellable.unwrap_or(true),
                started: Instant::now(),
            },
        );
        drop(state);
        self.shared.bump();
        Ok((
            InlineJobGuard {
                shared: Arc::clone(&self.shared),
                job_id: job_id.to_owned(),
                token,
            },
            flag,
        ))
    }

    /// Requests cancellation; false when no request with this ID is registered.
    /// Repeated cancellation returns true until its guard drops.
    pub fn cancel(&self, job_id: &str) -> bool {
        let state = self.shared.lock();
        if let Some(entry) = state.map.get(job_id) {
            entry.flag.store(true, Ordering::SeqCst);
            drop(state);
            self.shared.bump();
            true
        } else {
            false
        }
    }

    /// Cancels all current registrations; returns their count. Future requests start uncancelled.
    pub fn cancel_all(&self) -> usize {
        let state = self.shared.lock();
        for entry in state.map.values() {
            entry.flag.store(true, Ordering::SeqCst);
        }
        let n = state.map.len();
        drop(state);
        if n > 0 {
            self.shared.bump();
        }
        n
    }

    /// The registered activities in registration order (`seq`). A snapshot: it does not follow
    /// later changes.
    pub fn list(&self) -> Vec<ActivitySnapshot> {
        let state = self.shared.lock();
        let mut all: Vec<ActivitySnapshot> = state
            .map
            .iter()
            .map(|(id, entry)| snapshot(id, entry))
            .collect();
        drop(state);
        all.sort_by_key(|a| a.seq);
        all
    }

    /// One registered activity, or `None` when `job_id` is not registered.
    pub fn get(&self, job_id: &str) -> Option<ActivitySnapshot> {
        let state = self.shared.lock();
        state.map.get(job_id).map(|entry| snapshot(job_id, entry))
    }

    /// Number of registered activities.
    pub fn len(&self) -> usize {
        self.shared.lock().map.len()
    }

    /// True when nothing is registered.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A counter that rises on every register, release, cancel and label/progress/message
    /// change. Equal values at two reads mean the listing did not change between them, except
    /// that a flag set directly through a held `Arc<AtomicBool>` (not through
    /// [`InlineCancelRegistry::cancel`]) and the `elapsed` field are not tracked.
    pub fn revision(&self) -> u64 {
        self.shared.revision.load(Ordering::SeqCst)
    }
}

fn snapshot(id: &str, entry: &Entry) -> ActivitySnapshot {
    ActivitySnapshot {
        id: id.to_owned(),
        seq: entry.token,
        label: entry.label.clone(),
        message: entry.message.clone(),
        progress: entry.progress,
        cancelled: entry.flag.load(Ordering::SeqCst),
        elapsed: entry.started.elapsed(),
        counts: entry.counts,
        kind: entry.kind.clone(),
        cancellable: entry.cancellable,
    }
}

/// Registration lifetime. Drop removes its entry without resetting cancellation flags
/// already held by work. This guard is intentionally not cloneable.
#[must_use = "keep this guard alive until inline work finishes"]
pub struct InlineJobGuard {
    shared: Arc<Shared>,
    job_id: String,
    token: u64,
}

impl InlineJobGuard {
    /// Registered ID.
    pub fn job_id(&self) -> &str {
        &self.job_id
    }

    /// Sets or clears the listing label.
    pub fn set_label(&self, label: Option<&str>) {
        self.update(|e| e.label = label.map(str::to_owned));
    }

    /// Sets or clears the status message.
    pub fn set_message(&self, message: Option<&str>) {
        self.update(|e| e.message = message.map(str::to_owned));
    }

    /// Sets or clears the progress fraction (clamped to `0.0..=1.0`; NaN clears it).
    pub fn set_progress(&self, fraction: Option<f64>) {
        self.update(|e| e.progress = clean_progress(fraction));
    }

    /// Sets the done and total counts in a unit; `None` clears them.
    pub fn set_counts(&self, counts: Option<Counts>) {
        self.update(|e| e.counts = counts);
    }

    /// Switches the cancel control for this activity on or off (listing attribute only; see
    /// [`ActivityOptions::cancellable`]).
    pub fn set_cancellable(&self, yes: bool) {
        self.update(|e| e.cancellable = yes);
    }

    /// Sets progress and message together, as one change.
    pub fn report(&self, fraction: Option<f64>, message: Option<&str>) {
        self.update(|e| {
            e.progress = clean_progress(fraction);
            e.message = message.map(str::to_owned);
        });
    }

    fn update(&self, change: impl FnOnce(&mut Entry)) {
        let mut state = self.shared.lock();
        if let Some(entry) = state
            .map
            .get_mut(&self.job_id)
            .filter(|e| e.token == self.token)
        {
            change(entry);
            drop(state);
            self.shared.bump();
        }
    }
}

impl Drop for InlineJobGuard {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        if state
            .map
            .get(&self.job_id)
            .is_some_and(|e| e.token == self.token)
        {
            state.map.remove(&self.job_id);
            drop(state);
            self.shared.bump();
        }
    }
}

/// What a dry run of a cancel method answers: the target it would cancel, with nothing cancelled.
///
/// `keys` are the params that can name the target, most preferred first: the first one holding a
/// string is read, else the last. A target that is missing or empty is `bad_input`.
pub fn cancel_dry_run(
    method: &str,
    params: &serde_json::Value,
    keys: &[&str],
) -> JobResult<serde_json::Value> {
    let key = keys
        .iter()
        .find(|key| params[**key].is_string())
        .or_else(|| keys.last())
        .copied()
        .unwrap_or("job");
    let target = params[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| JobError::bad_input(format!("missing param: {key}")))?;
    Ok(serde_json::json!({"dry_run": true, "would": {"command": method, "target": target}}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dry_run_cancel_names_the_first_key_given_and_never_an_empty_target() {
        let keys = ["job", "assemble_id"];
        let by_id = serde_json::json!({"assemble_id": "a1"});
        let reply = cancel_dry_run("x.cancel", &by_id, &keys).unwrap();
        assert_eq!(reply["would"]["target"], "a1");
        let both = serde_json::json!({"job": "", "assemble_id": "a1"});
        let error = cancel_dry_run("x.cancel", &both, &keys).unwrap_err();
        assert_eq!(error.message, "missing param: job");
    }

    #[test]
    fn duplicate_empty_unknown_and_reuse() {
        let registry = InlineCancelRegistry::new();
        assert!(registry.register("").is_err());
        assert!(!registry.cancel("missing"));
        let (guard, flag) = registry.register("render-1").unwrap();
        assert_eq!(guard.job_id(), "render-1");
        assert_eq!(
            registry.register("render-1").err().unwrap().code,
            JOB_EXISTS
        );
        assert!(!flag.load(Ordering::SeqCst));
        assert!(registry.cancel("render-1"));
        assert!(registry.cancel("render-1"));
        assert!(flag.load(Ordering::SeqCst));
        drop(guard);
        assert!(!registry.cancel("render-1"));
        let (_guard, fresh) = registry.register("render-1").unwrap();
        assert!(!fresh.load(Ordering::SeqCst));
        assert!(flag.load(Ordering::SeqCst));
    }

    #[test]
    fn clones_share_but_independent_registries_do_not() {
        let registry = InlineCancelRegistry::new();
        let (_guard, flag) = registry.register("transcribe-1").unwrap();
        assert!(!InlineCancelRegistry::new().cancel("transcribe-1"));
        assert!(registry.clone().cancel("transcribe-1"));
        assert!(flag.load(Ordering::SeqCst));
    }

    #[test]
    fn cancel_all_does_not_cancel_future_work() {
        let registry = InlineCancelRegistry::new();
        let (_a, a) = registry.register("a").unwrap();
        let (_b, b) = registry.register("b").unwrap();
        assert_eq!(registry.cancel_all(), 2);
        assert!(a.load(Ordering::SeqCst) && b.load(Ordering::SeqCst));
        let (_c, c) = registry.register("c").unwrap();
        assert!(!c.load(Ordering::SeqCst));
    }

    #[test]
    fn unwind_releases_registration() {
        let registry = InlineCancelRegistry::new();
        let _ = std::panic::catch_unwind(|| {
            let (_guard, _) = registry.register("assemble-1").unwrap();
            panic!("request failed");
        });
        assert!(!registry.cancel("assemble-1"));
        assert!(registry.register("assemble-1").is_ok());
    }
}

#[cfg(test)]
mod inline_cancel_tests {
    // Public API: cancelling inline work needs neither a store nor protocol features.
    use crate::InlineCancelRegistry;
    use std::sync::{Arc, Barrier};

    #[test]
    fn concurrent_registration_has_one_owner() {
        let registry = InlineCancelRegistry::new();
        let start = Arc::new(Barrier::new(8));
        let finish = Arc::new(Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let registry = registry.clone();
                let start = Arc::clone(&start);
                let finish = Arc::clone(&finish);
                std::thread::spawn(move || {
                    start.wait();
                    let registration = registry.register("assemble-1");
                    finish.wait(); // keep winning guard until all registrations attempted
                    registration.is_ok()
                })
            })
            .collect();
        let winners = threads
            .into_iter()
            .map(|t| usize::from(t.join().unwrap()))
            .sum::<usize>();
        assert_eq!(winners, 1);
        assert!(!registry.cancel("assemble-1"));
    }
}

#[cfg(test)]
mod inline_activity_tests {
    // Public API: the activity registry (label, progress, listing) needs neither a store nor
    // protocol features.
    use crate::{ActivityOptions, ActivityRegistry, InlineCancelRegistry};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn list_is_in_registration_order_with_label_and_progress() {
        let registry = ActivityRegistry::new();
        assert!(registry.is_empty());
        let (a, _) = registry
            .register_with("zeta", ActivityOptions::new().label("Export video"))
            .unwrap();
        let (b, _) = registry
            .register_with(
                "alpha",
                ActivityOptions::new()
                    .label("Index")
                    .message("starting")
                    .progress(0.25),
            )
            .unwrap();
        let (_c, _) = registry.register("plain").unwrap();
        let listed = registry.list();
        let ids: Vec<&str> = listed.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            ["zeta", "alpha", "plain"],
            "registration order, not id order"
        );
        assert!(listed[0].seq < listed[1].seq && listed[1].seq < listed[2].seq);
        assert_eq!(listed[0].label.as_deref(), Some("Export video"));
        assert_eq!(listed[0].progress, None);
        assert_eq!(listed[1].message.as_deref(), Some("starting"));
        assert_eq!(listed[1].progress, Some(0.25));
        assert_eq!(listed[2].label, None);
        assert!(listed.iter().all(|s| !s.cancelled));
        assert_eq!(registry.len(), 3);

        a.set_progress(Some(0.5));
        a.set_label(Some("Export video (2 of 3)"));
        b.report(Some(0.75), Some("halfway"));
        let a_now = registry.get("zeta").unwrap();
        assert_eq!(a_now.progress, Some(0.5));
        assert_eq!(a_now.label.as_deref(), Some("Export video (2 of 3)"));
        let b_now = registry.get("alpha").unwrap();
        assert_eq!(
            (b_now.progress, b_now.message.as_deref()),
            (Some(0.75), Some("halfway"))
        );
        b.set_message(None);
        assert_eq!(registry.get("alpha").unwrap().message, None);
        assert!(registry.get("missing").is_none());
    }

    #[test]
    fn progress_is_clamped_and_nan_clears_it() {
        let registry = InlineCancelRegistry::new();
        let (guard, _) = registry
            .register_with("p", ActivityOptions::new().progress(7.0))
            .unwrap();
        assert_eq!(registry.get("p").unwrap().progress, Some(1.0));
        guard.set_progress(Some(-3.0));
        assert_eq!(registry.get("p").unwrap().progress, Some(0.0));
        guard.set_progress(Some(0.5));
        guard.set_progress(Some(f64::NAN));
        assert_eq!(registry.get("p").unwrap().progress, None);
    }

    #[test]
    fn release_removes_from_list_and_a_reused_id_is_a_new_registration() {
        let registry = InlineCancelRegistry::new();
        let (first, _) = registry.register("job").unwrap();
        let first_seq = registry.get("job").unwrap().seq;
        drop(first);
        assert!(registry.list().is_empty());
        let (second, _) = registry
            .register_with("job", ActivityOptions::new().label("second"))
            .unwrap();
        let second_seq = registry.get("job").unwrap().seq;
        assert!(second_seq > first_seq, "a reused id is a new registration");
        drop(second);
        assert!(registry.get("job").is_none());
    }

    #[test]
    fn cancel_shows_in_the_snapshot_and_a_supplied_flag_is_the_one_registered() {
        let registry = InlineCancelRegistry::new();
        let mine = Arc::new(AtomicBool::new(false));
        let (_guard, flag) = registry
            .register_with(
                "mine",
                ActivityOptions::new().cancel_flag(Arc::clone(&mine)),
            )
            .unwrap();
        assert!(Arc::ptr_eq(&flag, &mine));
        let (_other, other_flag) = registry.register("other").unwrap();
        assert!(registry.cancel("mine"));
        assert!(mine.load(Ordering::SeqCst), "cancel set the caller's flag");
        assert!(!other_flag.load(Ordering::SeqCst));
        let by_id: std::collections::HashMap<_, _> = registry
            .list()
            .into_iter()
            .map(|s| (s.id.clone(), s))
            .collect();
        assert!(by_id["mine"].cancelled);
        assert!(!by_id["other"].cancelled);
        // A flag already set reads as cancelled at once.
        let preset = Arc::new(AtomicBool::new(true));
        let (_p, _) = registry
            .register_with("preset", ActivityOptions::new().cancel_flag(preset))
            .unwrap();
        assert!(registry.get("preset").unwrap().cancelled);
    }

    #[test]
    fn revision_moves_on_every_listed_change_and_is_shared_by_clones() {
        let registry = InlineCancelRegistry::new();
        let clone = registry.clone();
        let r0 = registry.revision();
        let (guard, _) = registry.register("r").unwrap();
        let r1 = clone.revision();
        assert!(r1 > r0, "register");
        guard.set_progress(Some(0.1));
        let r2 = registry.revision();
        assert!(r2 > r1, "progress");
        assert!(registry.cancel("r"));
        let r3 = registry.revision();
        assert!(r3 > r2, "cancel");
        assert_eq!(registry.revision(), r3, "reading changes nothing");
        assert!(!registry.cancel("missing"));
        assert_eq!(registry.revision(), r3, "a miss changes nothing");
        drop(guard);
        assert!(registry.revision() > r3, "release");
    }

    #[test]
    fn concurrent_updates_and_listing_are_consistent() {
        let registry = InlineCancelRegistry::new();
        let mut workers = Vec::new();
        for n in 0..8 {
            let registry = registry.clone();
            workers.push(std::thread::spawn(move || {
                let id = format!("job-{n}");
                let (guard, _) = registry
                    .register_with(&id, ActivityOptions::new().label(format!("Job {n}")))
                    .unwrap();
                for step in 0..=20 {
                    guard.set_progress(Some(f64::from(step) / 20.0));
                    for s in registry.list() {
                        if let Some(p) = s.progress {
                            assert!((0.0..=1.0).contains(&p));
                        }
                    }
                }
                assert_eq!(registry.get(&id).unwrap().progress, Some(1.0));
            }));
        }
        for w in workers {
            w.join().unwrap();
        }
        assert!(registry.is_empty());
    }
}
