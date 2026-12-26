//! Scenario wrapper for plain Rust tests (`#[test] fn x() { h.scenario(...).require_ran() }`).
//!
//! What the declarative TOML runner gives a scenario, for Rust tests:
//! * **tier gating**: `fast` always runs; `full`, `paid` (or any name) run when selected by a
//!   cargo feature ([`Harness::with_feature_tiers`]) or the settings key
//!   ([`Harness::with_tier_key`], default `RIGHTKIT_QA_TIER`, a comma list or `all`);
//! * **requires-skip**: `env:NAME` (answered by the [`Settings`] file, so it survives
//!   `rustright cargo`), `file:path`, `cmd:program`, `platform:darwin|windows`; plus a runtime
//!   [`Scenario::skip`] for prerequisites only discoverable inside the test;
//! * **skip accounting**: libtest reports a skipped test as `ok`, so every outcome is printed
//!   (`[qa] PASS|SKIP|FAIL name`) and appended to `<evidence root>/summary.jsonl`, and the
//!   returned [`Outcome`] is `#[must_use]`: end a test with [`Outcome::require_ran`] so a
//!   scenario that skipped fails the test instead of passing it;
//! * **per-scenario evidence**: `<evidence root>/<scenario-slug>/` holds the scenario's files and
//!   a hashed `evidence.json` [`Bundle`] (artifacts recorded with [`Scenario::keep`]);
//! * **orphan check**: every process started through [`Scenario::tracker`] must be gone when the
//!   scenario returns, or the scenario fails (survivors are killed first);
//! * optional **run lock** shared by every test binary ([`Harness::with_run_lock`]).
//!
//! ```no_run
//! use rightkit_qa::harness::Harness;
//! fn h() -> Harness {
//!     Harness::new("myapp", env!("CARGO_MANIFEST_DIR"))
//!         .unwrap()
//!         .with_feature_tiers(&[("full", cfg!(feature = "full")), ("paid", cfg!(feature = "paid"))])
//! }
//! #[test]
//! fn export_is_loud_enough() {
//!     h().scenario("export loudness", "full", &["cmd:ffmpeg"], |sc| {
//!         sc.note("measuring");
//!     })
//!     .require_ran();
//! }
//! ```
use crate::evidence::{Bundle, CheckStatus, RunStatus};
use crate::lock::{acquire, LockOptions};
use crate::process::Tracker;
use crate::scenario::{platform_mismatch, tier_selected, unmet_requirement_with};
use crate::settings::Settings;
use crate::util::{new_id, sha256_hex, Result};
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Settings key read for the tier override unless [`Harness::with_tier_key`] changes it.
pub const DEFAULT_TIER_KEY: &str = "RIGHTKIT_QA_TIER";
/// Settings key read for the evidence root (relative values resolve against the app root).
pub const EVIDENCE_KEY: &str = "RIGHTKIT_QA_EVIDENCE";

/// How a scenario ended without failing (a failure panics, so libtest marks the test failed).
///
/// libtest reports a test whose scenario skipped as `ok`, so a caller that drops a
/// [`Outcome::Skipped`] turns a scenario that never ran into a green test. The type is
/// `#[must_use]` for that reason: end the test with [`Outcome::require_ran`], or inspect the value.
///
/// Dropping the outcome of [`Harness::scenario`] is a compile error under
/// `#![deny(unused_must_use)]`:
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// use rightkit_qa::harness::Harness;
/// fn export_is_loud_enough(h: &Harness) {
///     h.scenario("export loudness", "full", &["cmd:ffmpeg"], |_| {});
/// }
/// ```
///
/// The same code compiles once the outcome is consumed, which is why the example above fails for
/// that reason alone:
///
/// ```no_run
/// #![deny(unused_must_use)]
/// use rightkit_qa::harness::Harness;
/// fn export_is_loud_enough(h: &Harness) {
///     h.scenario("export loudness", "full", &["cmd:ffmpeg"], |_| {}).require_ran();
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a skipped scenario is not a pass: call .require_ran() on it, or inspect the Outcome"]
pub enum Outcome {
    Passed,
    Skipped(String),
}

impl Outcome {
    pub fn is_skipped(&self) -> bool {
        matches!(self, Outcome::Skipped(_))
    }

    /// True only for a skip because the scenario requires a known OS other than the host's
    /// (`platform:<os>`): such a scenario can never run here, so skipping it is correct and not
    /// a gap. A skip for any other reason is false, and so is an `unknown platform` requirement
    /// (a typo, not another OS).
    ///
    /// The reason is matched back through [`platform_mismatch`], the function that produces it, so
    /// the two cannot drift: a reason that names no known OS, or the host's own, is not an
    /// other-platform skip, however a runtime [`Scenario::skip`] words it.
    pub fn skipped_for_other_platform(&self) -> bool {
        let Outcome::Skipped(reason) = self else {
            return false;
        };
        reason
            .strip_prefix("platform is not ")
            .and_then(|os| platform_mismatch(&[format!("platform:{os}")]))
            .is_some_and(|expected| expected == *reason)
    }

    /// Consume the outcome as the end of a test whose scenario must have run: returns for
    /// [`Outcome::Passed`] and for a skip because the scenario is for another OS
    /// ([`Outcome::skipped_for_other_platform`]); panics for any other skip, naming its reason.
    ///
    /// Returns `()`, not `Self`, so a chain that ends here is not itself a dropped outcome.
    pub fn require_ran(self) {
        if let Outcome::Skipped(reason) = &self {
            if !self.skipped_for_other_platform() {
                panic!("scenario skipped: {reason}. A skipped scenario is not a pass.");
            }
        }
    }
}

/// Shared configuration for every scenario of a test crate. Cheap to rebuild per test.
#[derive(Debug, Clone)]
pub struct Harness {
    app: String,
    root: PathBuf,
    settings: Settings,
    tier_key: String,
    feature_tiers: Vec<String>,
    explicit_tiers: Option<String>,
    evidence_root: PathBuf,
    lock: Option<(PathBuf, Duration)>,
    identity: Value,
    prefix: String,
    run: Arc<Mutex<Option<crate::workspace::QaWorkspace>>>,
    run_root: PathBuf,
    scratch_root: PathBuf,
    allow_external_evidence: bool,
    keep_failed_home: bool,
    root_limits: crate::storage::RootLimits,
    /// Set once the QA root limits passed; shared by clones, which share one run.
    root_limits_checked: Arc<AtomicBool>,
    kind: crate::storage::RunKind,
    /// Set by any scenario that ran (passed or failed); shared by clones, which share one run.
    ran: Arc<AtomicBool>,
    /// Set by any scenario that failed.
    failed: Arc<AtomicBool>,
    /// The snapshot of the owner's real data this run holds ([`Harness::with_snapshot`]). Clones
    /// share it; the last clone to drop restores it.
    snapshot: Arc<Mutex<Option<crate::snapshot::Armed>>>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        if Arc::strong_count(&self.run) != 1 {
            return;
        }
        if let Ok(mut run) = self.run.lock() {
            if let Some(ws) = run.take() {
                // The marker records how the run ended; retention reads only this. A run in
                // which every scenario was skipped executed nothing and is recorded as such.
                let outcome = if std::thread::panicking() || self.failed.load(Ordering::Acquire) {
                    crate::storage::RunOutcome::Failed
                } else if self.ran.load(Ordering::Acquire) {
                    crate::storage::RunOutcome::Passed
                } else {
                    crate::storage::RunOutcome::Skipped
                };
                let _ = ws.set_outcome(outcome);
                if self.keep_failed_home && std::thread::panicking() {
                    let _ = ws.finish();
                    eprintln!(
                        "{} kept QA home of the failed run: {}",
                        self.prefix,
                        crate::storage::describe_kept_home(&ws.home)
                    );
                } else {
                    let _ = crate::workspace::dispose(&ws, true, 3, 10);
                }
                // Retention right after the job: failed runs and the newest pass per kind stay.
                if let Some(managed) = crate::retention::managed_root_of_run(&ws.root) {
                    let pruned = crate::retention::prune_runs_after_job(&managed, &self.app);
                    if !pruned.removed.is_empty() {
                        println!("{} run retention: {}", self.prefix, pruned.summary());
                    }
                }
            }
        }
    }
}

impl Harness {
    /// `app` names the evidence; `root` (usually the repository root) resolves `file:`
    /// requirements and is where [`Settings::discover`] searches.
    pub fn new(app: &str, root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        let settings = Settings::discover(&root)?;
        Ok(Self::with_parts(app, root, settings))
    }

    /// Test and embedding constructor with settings discovery and an explicit managed root.
    pub fn new_in_managed_root(
        app: &str,
        root: impl Into<PathBuf>,
        managed_root: impl Into<PathBuf>,
    ) -> Result<Self> {
        let root = root.into();
        let settings = Settings::discover(&root)?;
        Ok(Self::with_parts_in_managed_root(
            app,
            root,
            settings,
            managed_root,
        ))
    }

    /// Like [`Harness::new`] with settings already loaded.
    pub fn with_parts(app: &str, root: PathBuf, settings: Settings) -> Self {
        Self::with_parts_at(app, root, settings, None)
    }

    /// Test and embedding constructor with an explicit managed root. This keeps
    /// fixture runs off machine storage while preserving production defaults in
    /// [`Harness::with_parts`].
    pub fn with_parts_in_managed_root(
        app: &str,
        root: PathBuf,
        settings: Settings,
        managed_root: impl Into<PathBuf>,
    ) -> Self {
        let managed_root = managed_root.into();
        Self::with_parts_at(app, root, settings, Some(managed_root.as_path()))
    }

    fn with_parts_at(
        app: &str,
        root: PathBuf,
        settings: Settings,
        managed_root: Option<&Path>,
    ) -> Self {
        if let Some(p) = locate_ffprobe(app, &settings) {
            crate::media::set_ffprobe_bin(p);
        }
        let run = Some(
            crate::workspace::create_impl_for_harness(managed_root, app)
                .unwrap_or_else(|e| panic!("cannot create managed QA run: {e}")),
        );
        let evidence_root = run.as_ref().expect("managed run").evidence_dir.clone();
        let run_root = run.as_ref().expect("managed run").root.clone();
        Self {
            app: app.to_string(),
            root,
            settings,
            tier_key: DEFAULT_TIER_KEY.into(),
            feature_tiers: vec![],
            explicit_tiers: None,
            evidence_root,
            lock: None,
            identity: Value::Null,
            prefix: "[qa]".into(),
            scratch_root: run.as_ref().expect("managed run").home.join("scratch"),
            run: Arc::new(Mutex::new(run)),
            run_root,
            allow_external_evidence: managed_root.is_some(),
            keep_failed_home: crate::storage::keep_failed_home_requested(),
            root_limits: crate::storage::RootLimits::default(),
            root_limits_checked: Arc::new(AtomicBool::new(false)),
            kind: crate::storage::RunKind::Functional,
            ran: Arc::new(AtomicBool::new(false)),
            failed: Arc::new(AtomicBool::new(false)),
            snapshot: Arc::new(Mutex::new(None)),
        }
    }

    /// Run this harness's scenarios on the owner's real data under a snapshot (rightkit#1437): the
    /// app's data folders and credential items are copied now and restored and verified when the
    /// last clone of this harness drops (or, after a crash, at the next `rightkit-qa` start). A
    /// scenario that launches an app or its engine with no snapshot armed is refused. Panics when
    /// the snapshot cannot be taken (the app is running, a keychain item cannot be read, ...).
    pub fn with_snapshot(self, cfg: &crate::config::SnapshotConfig) -> Self {
        let managed = crate::retention::managed_root_of_run(&self.run_root)
            .unwrap_or_else(|| crate::storage::managed_root(None));
        let armed = crate::snapshot::arm(&self.app, cfg, &managed)
            .unwrap_or_else(|e| panic!("cannot snapshot the real data: {e}"));
        *self.snapshot.lock().unwrap_or_else(|e| e.into_inner()) = Some(armed);
        self
    }

    /// The run kind recorded in this harness run's marker. Default `functional`.
    ///
    /// The harness itself never takes a screenshot or a recording: files a scenario keeps with
    /// [`Scenario::keep`] are whatever the test wrote. The kind is what retention groups by, so a
    /// test crate that produces screens (an audit-visual run) declares `RunKind::Visual` and its
    /// newest passing run is kept separately from the functional one.
    pub fn with_run_kind(mut self, kind: crate::storage::RunKind) -> Self {
        crate::storage::set_run_kind(&self.run_root, kind)
            .unwrap_or_else(|e| panic!("cannot record QA run kind: {e}"));
        self.kind = kind;
        self
    }

    pub fn run_kind(&self) -> crate::storage::RunKind {
        self.kind
    }

    /// Keep the QA home when the run fails (the thread is panicking as the harness drops); its path
    /// and size are printed. Default: removed pass or fail, unless `RIGHTKIT_QA_KEEP_FAILED_HOME=1`.
    pub fn with_keep_failed_home(mut self, keep: bool) -> Self {
        self.keep_failed_home = keep;
        self
    }

    /// Per-product cap on the bytes this app's QA homes may hold, set in code: it wins over
    /// `RIGHTKIT_QA_ROOT_CAP_BYTES` (which a test run under `rustright cargo` never receives), and `0`
    /// disables it. Only this app's homes count; other products' homes never block the run. The
    /// default is 4 GB. The harness sweeps dead homes when it is built and checks the limits once,
    /// at the first scenario that runs, so call this before running a scenario. A refusal panics
    /// from that scenario and names the homes and `rightkit-qa clean`.
    pub fn with_root_cap_bytes(mut self, bytes: u64) -> Self {
        self.root_limits.cap_bytes = Some(bytes);
        self
    }

    /// Ceiling on the bytes the whole QA root, all products together, may hold, set in code: it
    /// wins over `RIGHTKIT_QA_ROOT_CEILING_BYTES`, and `0` disables it. The default is 32 GB. It
    /// exists for a disk at risk, not for tidiness: the refusal names the largest homes with their
    /// product. Checked together with [`Harness::with_root_cap_bytes`].
    pub fn with_root_ceiling_bytes(mut self, bytes: u64) -> Self {
        self.root_limits.ceiling_bytes = Some(bytes);
        self
    }

    /// The QA root limits, checked once per harness (clones share the answer).
    fn check_root_limits_once(&self) -> std::result::Result<(), crate::storage::RootOverCap> {
        if self.root_limits_checked.load(Ordering::Acquire) {
            return Ok(());
        }
        crate::storage::enforce_root_limits(&self.app, self.root_limits)?;
        self.root_limits_checked.store(true, Ordering::Release);
        Ok(())
    }

    /// Remove this run's home after a refused start, so the refusal does not add to the root it
    /// was refused for. Evidence of the refusal stays.
    fn release_refused_run(&self) {
        if let Ok(mut run) = self.run.lock() {
            if let Some(ws) = run.take() {
                let _ = ws.set_outcome(crate::storage::RunOutcome::Failed);
                let _ = crate::workspace::dispose(&ws, true, 3, 10);
            }
        }
    }

    /// Tiers enabled at compile time: `&[("full", cfg!(feature = "full")), ...]`.
    pub fn with_feature_tiers(mut self, tiers: &[(&str, bool)]) -> Self {
        self.feature_tiers = tiers
            .iter()
            .filter(|(_, on)| *on)
            .map(|(t, _)| t.to_string())
            .collect();
        self
    }

    /// Settings key whose value (comma list or `all`) replaces the computed tier selection.
    pub fn with_tier_key(mut self, key: &str) -> Self {
        self.tier_key = key.into();
        self
    }

    /// Fixed selection, ignoring features and settings.
    pub fn with_tiers(mut self, list: &str) -> Self {
        self.explicit_tiers = Some(list.into());
        self
    }

    pub fn with_evidence_root(mut self, dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        if !self.allow_external_evidence && !dir.starts_with(&self.run_root) {
            panic!(
                "QA evidence root must be inside managed run root: {}",
                self.run_root.display()
            );
        }
        self.evidence_root = dir;
        self
    }

    /// Serialize scenarios across threads and test binaries through a [`crate::lock`] directory.
    pub fn with_run_lock(mut self, lock_dir: impl Into<PathBuf>, timeout: Duration) -> Self {
        self.lock = Some((lock_dir.into(), timeout));
        self
    }

    /// A harness for journeys on the owner's real data: when no snapshot is armed yet, one is armed from the
    /// `[snapshot]` of the QA config at `config`; scenarios then take the run lock at `lock`.
    pub fn for_real_data(
        app: &str,
        root: impl Into<PathBuf>,
        config: &Path,
        lock: impl Into<PathBuf>,
        lock_timeout: Duration,
    ) -> Result<Harness> {
        let harness = Harness::new(app, root)?;
        let harness = if crate::snapshot::require_armed().is_err() {
            let config = crate::config::QaConfig::load(config)?;
            harness.with_snapshot(config.require_snapshot()?)
        } else {
            harness
        };
        Ok(harness.with_run_lock(lock, lock_timeout))
    }

    /// Extra identity fields bound into every evidence bundle (binary digests, revisions).
    /// `config.sha256` defaults to the settings file digest.
    pub fn with_identity(mut self, identity: Value) -> Self {
        self.identity = identity;
        self
    }

    /// Hash a file (the binary under test) into the identity as `binaries.<label>`.
    pub fn with_identity_file(mut self, label: &str, path: &Path) -> Result<Self> {
        crate::installed::refuse_installed(path, "binary under test")?;
        let digest = sha256_hex(&fs::read(path)?);
        if !self.identity.is_object() {
            self.identity = json!({});
        }
        self.identity["binaries"][label] = json!({"path": path, "sha256": digest});
        Ok(self)
    }

    /// Log line prefix (default `[qa]`; GenRight greps `[e2e]`).
    pub fn with_log_prefix(mut self, prefix: &str) -> Self {
        self.prefix = prefix.into();
        self
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn evidence_root(&self) -> &Path {
        &self.evidence_root
    }

    /// The active tier list: explicit, else the settings key, else `fast` plus feature tiers.
    pub fn selected_tiers(&self) -> String {
        if let Some(t) = &self.explicit_tiers {
            return t.clone();
        }
        if let Some(t) = self.settings.get(&self.tier_key) {
            return t;
        }
        let mut t = vec!["fast".to_string()];
        t.extend(self.feature_tiers.iter().cloned());
        t.join(",")
    }

    /// First unmet requirement, with `env:` answered by the settings (environment first).
    pub fn unmet(&self, requires: &[&str]) -> Option<String> {
        let reqs: Vec<String> = requires.iter().map(|s| s.to_string()).collect();
        unmet_requirement_with(&reqs, &self.root, &|k| self.settings.get(k))
    }

    /// Run one scenario. Returns [`Outcome::Passed`] or [`Outcome::Skipped`]; a failing body,
    /// a leaked process, or a lock timeout panics after its evidence is written.
    pub fn scenario(
        &self,
        name: &str,
        tier: &str,
        requires: &[&str],
        f: impl FnOnce(&Scenario),
    ) -> Outcome {
        let started = Instant::now();
        let dir = self.evidence_root.join(slug(name));
        let selected = self.selected_tiers();
        // A scenario for another OS reports that reason whatever else would skip it (tier, env,
        // file, command), so a caller can always tell it from a gap on this host.
        let reqs: Vec<String> = requires.iter().map(|s| s.to_string()).collect();
        let gate = if let Some(reason) = platform_mismatch(&reqs) {
            Some(reason)
        } else if !tier_selected(tier, &selected) {
            Some(format!("tier {tier} not selected (selected: {selected})"))
        } else {
            self.unmet(requires)
        };
        if let Some(reason) = gate {
            self.finish(
                name,
                tier,
                &dir,
                CheckStatus::Skipped,
                json!({"reason": reason}),
                &[],
                started,
            );
            return Outcome::Skipped(reason);
        }
        if let Err(e) = fs::create_dir_all(&dir) {
            panic!(
                "{} cannot create evidence dir {}: {e}",
                self.prefix,
                dir.display()
            );
        }
        if let Err(refusal) = self.check_root_limits_once() {
            let msg = format!("QA root limits: {refusal}");
            self.finish(
                name,
                tier,
                &dir,
                CheckStatus::Failed,
                json!({"error": msg}),
                &[],
                started,
            );
            self.release_refused_run();
            panic!("{msg}");
        }
        let mut lock = match &self.lock {
            Some((lock_dir, timeout)) => {
                if let Some(p) = lock_dir.parent() {
                    let _ = fs::create_dir_all(p);
                }
                match acquire(
                    lock_dir,
                    &format!("{}:{name}", self.app),
                    &LockOptions {
                        timeout: *timeout,
                        ..Default::default()
                    },
                ) {
                    Ok(l) => Some(l),
                    Err(e) => {
                        let msg = format!("run lock: {e}");
                        self.finish(
                            name,
                            tier,
                            &dir,
                            CheckStatus::Failed,
                            json!({"error": msg}),
                            &[],
                            started,
                        );
                        panic!("{msg}");
                    }
                }
            }
            None => None,
        };
        let sc = Scenario {
            name: name.to_string(),
            tier: tier.to_string(),
            dir: dir.clone(),
            tracker: Tracker::new(),
            settings: self.settings.clone(),
            artifacts: Mutex::new(vec![]),
            notes: Mutex::new(vec![]),
            skipped: Mutex::new(None),
            scratches: Mutex::new(vec![]),
            scratch_root: self.scratch_root.clone(),
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&sc)));
        let orphans = match &result {
            Ok(()) => sc.tracker.assert_no_orphans(),
            Err(_) => {
                sc.tracker.kill_all();
                Ok(())
            }
        };
        if let Some(l) = lock.as_mut() {
            l.release();
        }
        let arts = sc.artifacts.lock().unwrap().clone();
        let notes = sc.notes.lock().unwrap().clone();
        let skipped = sc.skipped.lock().unwrap().clone();
        let scratches = sc.scratches.lock().unwrap().clone();
        // Scratch dirs are removed once the scenario passes or skips (kept on failure for
        // debugging, when they hold a kept artifact, or with the `keep_scratch` setting): they
        // live in the OS temp dir, and model-sized fixtures leaked hundreds of GB otherwise.
        let clean_scratch = || {
            if self
                .settings
                .get_bool("keep_scratch")
                .ok()
                .flatten()
                .unwrap_or(false)
            {
                return;
            }
            for d in &scratches {
                if arts.iter().any(|(_, p)| p.starts_with(d)) {
                    continue;
                }
                let _ = fs::remove_dir_all(d);
            }
        };
        match (result, orphans) {
            (Ok(()), Ok(())) => match skipped {
                Some(reason) => {
                    self.finish(
                        name,
                        tier,
                        &dir,
                        CheckStatus::Skipped,
                        json!({"reason": reason, "notes": notes}),
                        &arts,
                        started,
                    );
                    clean_scratch();
                    Outcome::Skipped(reason)
                }
                None => {
                    self.finish(
                        name,
                        tier,
                        &dir,
                        CheckStatus::Passed,
                        json!({"notes": notes}),
                        &arts,
                        started,
                    );
                    clean_scratch();
                    Outcome::Passed
                }
            },
            (Ok(()), Err(e)) => {
                self.finish(
                    name,
                    tier,
                    &dir,
                    CheckStatus::Failed,
                    json!({"error": e.0, "notes": notes}),
                    &arts,
                    started,
                );
                panic!("{e}");
            }
            (Err(p), _) => {
                let msg = p
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_else(|| "panic".into());
                self.finish(
                    name,
                    tier,
                    &dir,
                    CheckStatus::Failed,
                    json!({"error": msg, "notes": notes}),
                    &arts,
                    started,
                );
                std::panic::resume_unwind(p);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish(
        &self,
        name: &str,
        tier: &str,
        dir: &Path,
        status: CheckStatus,
        mut details: Value,
        arts: &[(String, PathBuf)],
        started: Instant,
    ) {
        let ms = started.elapsed().as_millis() as u64;
        details["ms"] = json!(ms);
        details["tier"] = json!(tier);
        let evidence = dir.join("evidence.json");
        let written = self.write_bundle(name, status, details.clone(), arts, &evidence);
        // A pass whose evidence bundle cannot be written is not a pass: nothing can re-check it.
        let status = match (status, &written) {
            (CheckStatus::Passed, Err(e)) => {
                println!("{} evidence for {name} not written: {e}", self.prefix);
                CheckStatus::Failed
            }
            _ => status,
        };
        match status {
            CheckStatus::Passed => self.ran.store(true, Ordering::Release),
            CheckStatus::Failed => {
                self.ran.store(true, Ordering::Release);
                self.failed.store(true, Ordering::Release);
            }
            CheckStatus::Skipped => {}
            // Errored ran without reaching a verdict; NotRun never started. Neither is a pass,
            // so both fail the run.
            CheckStatus::Errored => {
                self.ran.store(true, Ordering::Release);
                self.failed.store(true, Ordering::Release);
            }
            CheckStatus::NotRun => {
                self.failed.store(true, Ordering::Release);
            }
        }
        let (word, reason) = match status {
            CheckStatus::Passed => ("PASS", None),
            CheckStatus::Skipped => ("SKIP", details["reason"].as_str().map(String::from)),
            CheckStatus::Failed => ("FAIL", details["error"].as_str().map(String::from)),
            CheckStatus::Errored => ("ERROR", details["error"].as_str().map(String::from)),
            CheckStatus::NotRun => ("NOTRUN", details["reason"].as_str().map(String::from)),
        };
        match &reason {
            Some(r) => println!("{} {word} {name}: {r}", self.prefix),
            None => println!("{} {word} {name} ({ms} ms)", self.prefix),
        }
        let line = json!({
            "name": name, "tier": tier, "status": status, "reason": reason, "ms": ms,
            "evidence": written.ok().map(|_| evidence),
        });
        let _ = fs::create_dir_all(&self.evidence_root);
        if let Ok(mut f) = fs::OpenOptions::new()
            .create(true)
            .read(true) // Windows locks no file opened only for append.
            .append(true)
            .open(self.evidence_root.join("summary.jsonl"))
        {
            // Locked, so test binaries sharing this file never interleave lines.
            let _ = f.lock();
            let _ = f.write_all(format!("{line}\n").as_bytes());
        }
    }

    fn write_bundle(
        &self,
        name: &str,
        status: CheckStatus,
        details: Value,
        arts: &[(String, PathBuf)],
        out: &Path,
    ) -> Result<()> {
        let platform = crate::util::platform().unwrap_or(std::env::consts::OS);
        let mut b = Bundle::new(
            &self.app,
            platform,
            &format!("{}-{}", std::process::id(), new_id()),
        )?;
        let mut names = vec![];
        let mut problems = vec![];
        for (n, p) in arts {
            match b.add_artifact(n, p) {
                Ok(_) => names.push(n.clone()),
                Err(e) => problems.push(e.0),
            }
        }
        let mut identity = if self.identity.is_object() {
            self.identity.clone()
        } else {
            json!({})
        };
        if identity.get("config").is_none() {
            let digest = self
                .settings
                .source()
                .and_then(|p| fs::read(p).ok())
                .map(|b| sha256_hex(&b))
                .unwrap_or_else(|| sha256_hex(b""));
            identity["config"] = json!({"sha256": digest, "settings": self.settings.source()});
        }
        identity["scenarios"] = json!([name]);
        identity["tiers"] = json!(self.selected_tiers());
        b.set_identity(identity)?;
        let mut details = details;
        if !problems.is_empty() {
            details["artifact_errors"] = json!(problems);
        }
        // An artifact that could not be hashed downgrades a pass: the receipt would be a claim.
        let status = if status == CheckStatus::Passed && !problems.is_empty() {
            CheckStatus::Failed
        } else {
            status
        };
        b.add_check(name, status, details, &names)?;
        // Only a pass (or an optional skip, which suite.rs already treats as non-failing)
        // may finish the bundle as passed; failed, errored and never-run checks never do.
        b.finish(
            if matches!(status, CheckStatus::Passed | CheckStatus::Skipped) {
                RunStatus::Passed
            } else {
                RunStatus::Failed
            },
        );
        b.write(out)
    }
}

/// The handle a scenario body receives.
pub struct Scenario {
    name: String,
    tier: String,
    dir: PathBuf,
    tracker: Tracker,
    settings: Settings,
    artifacts: Mutex<Vec<(String, PathBuf)>>,
    notes: Mutex<Vec<String>>,
    skipped: Mutex<Option<String>>,
    scratches: Mutex<Vec<PathBuf>>,
    scratch_root: PathBuf,
}

impl Scenario {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn tier(&self) -> &str {
        &self.tier
    }
    /// This scenario's evidence directory (exists; files written here sit beside `evidence.json`).
    pub fn dir(&self) -> &Path {
        &self.dir
    }
    /// Register every process the scenario starts here (`run_owned`, engine targets, sidecars,
    /// or `tracker().register(pid, label)` for anything spawned by hand).
    pub fn tracker(&self) -> &Tracker {
        &self.tracker
    }
    pub fn settings(&self) -> &Settings {
        &self.settings
    }
    /// Mark the scenario skipped from inside (a prerequisite only discoverable at run time);
    /// return from the body afterwards.
    pub fn skip(&self, reason: &str) {
        *self.skipped.lock().unwrap() = Some(reason.to_string());
    }
    /// Record a produced file; it is hashed into the evidence bundle when the scenario ends.
    pub fn keep(&self, name: &str, path: &Path) {
        self.artifacts
            .lock()
            .unwrap()
            .push((name.to_string(), path.to_path_buf()));
    }
    pub fn note(&self, msg: impl Into<String>) {
        self.notes.lock().unwrap().push(msg.into());
    }
    /// A fresh scratch directory inside this run's managed root. It is
    /// removed when the scenario passes or skips; kept on failure for debugging.
    pub fn scratch(&self, label: &str) -> PathBuf {
        let d = self
            .scratch_root
            .join(format!("rkqa-{}-{}", slug(label), &new_id()[..8]));
        let _ = fs::create_dir_all(&d);
        let d = crate::util::canonical_plain(&d).unwrap_or(d);
        self.scratches.lock().unwrap().push(d.clone());
        d
    }
}

// Resolve explicit Settings pins before PATH discovery. Generic key wins, followed
// by this app's key and GenRight's historical key for existing settings files.
fn locate_ffprobe(app: &str, settings: &Settings) -> Option<PathBuf> {
    let app_key: String = app
        .to_uppercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let app_key = format!("{app_key}_FFPROBE");
    let key = ["RIGHTKIT_QA_FFPROBE", app_key.as_str(), "GENRIGHT_FFPROBE"]
        .into_iter()
        .find(|key| settings.get(key).is_some())
        .unwrap_or("RIGHTKIT_QA_FFPROBE");
    crate::media::locate_tool("ffprobe", settings, key)
}

/// Filesystem-safe scenario directory name (bounded length, hash suffix keeps it unique).
pub fn slug(name: &str) -> String {
    let base: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let short: String = base.chars().take(60).collect();
    format!("{short}-{}", &sha256_hex(name.as_bytes())[..8])
}

/// Read back `summary.jsonl` (one JSON object per finished scenario).
pub fn read_summary(evidence_root: &Path) -> Result<Vec<Value>> {
    let text = fs::read_to_string(evidence_root.join("summary.jsonl"))?;
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| Ok(serde_json::from_str(l)?))
        .collect()
}

#[cfg(test)]
mod finish_tests {
    use super::*;

    #[test]
    fn a_pass_whose_evidence_cannot_be_written_fails_the_run() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!("rk-finish-{}-{nanos}", std::process::id()));
        let dir = base.join("check");
        // A directory where the bundle file goes makes the bundle write fail.
        fs::create_dir_all(dir.join("evidence.json")).expect("test directory");
        let harness = Harness::with_parts_in_managed_root(
            "finish-test",
            base.clone(),
            Settings::from_pairs(Vec::<(String, String)>::new()),
            base.join("managed"),
        );
        harness.finish(
            "check",
            "tier",
            &dir,
            CheckStatus::Passed,
            json!({}),
            &[],
            Instant::now(),
        );
        let failed = harness.failed.load(Ordering::Acquire);
        drop(harness);
        let _ = fs::remove_dir_all(&base);
        assert!(failed, "a pass without its evidence must fail the run");
    }
}
