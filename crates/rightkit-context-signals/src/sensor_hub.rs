use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The problem type this hub reports, from the graph crate it is built against.
pub use rightkit_repo_graph::diagnostic_problem::Problem;
use rightkit_repo_graph::diagnostic_store::{
    DiagnosticKey, DiagnosticStore, PutOutcome, StoredResult,
};
use rightkit_repo_graph::sensor_adapters::{
    adapter_for, CompletionContract, SensorTool, ToolAuthority,
};
use rightkit_repo_graph::sensor_key::{digest_parts, SensorKey, SensorLanguage, SensorTier};
use rightkit_repo_graph::sensor_scheduler::{
    tiers_for, Admission, ChangeType, CheckRequest, Coalescer, CompletionVerdict, Scheduler,
    COALESCE_WINDOW_MS,
};
use rightkit_sandbox::{ResourceAuthority, ResourceProfile, Sandbox};
use serde_json::{json, Value};

use crate::sensor_compile_control::{
    launch_sensor, qualify_recorded, AnalyserSpec, CompileControl, CompilerSet, SensorLaunch,
    COMPILER_CHECK_PENDING,
};
use crate::sensor_lsp::LspSession;
use crate::sensor_one_shot::{run_one_shot, run_tool};
use crate::sensor_parse::{parse_problems, relative_path};
use crate::sensor_program::tool_program;
use crate::sensor_supervisor::{
    DeferReason, Readiness, SensorSupervisor, StartDecision, SupervisorConfig, SupervisorEvent,
    TERMINATE_GRACE,
};

const MACHINE_MEMORY_BUDGET_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const LIVE_SENSOR_MEMORY_BYTES: u64 = 512 * 1024 * 1024;
const CONTROL_UNQUALIFIED_REASON: &str = "compile control qualification not recorded";
const COMPILER_NAMES: [&str; 3] = ["cargo", "rustc", "clippy-driver"];

/// What the resident's owner supplies.
#[derive(Clone, Copy)]
pub struct SensorHost {
    /// Build recorded with a compile-control qualification.
    pub build: &'static str,
    /// Takes the problems of a finished fast-local check of `file`; the flag is false
    /// when a tool did not finish.
    pub complete_file: fn(&Path, &Path, Vec<Problem>, bool),
    /// Result shown for the tiers this hub does not run itself.
    pub routed_label: &'static str,
}

static HUB: Mutex<Option<SensorHub>> = Mutex::new(None);
static COALESCE_TIMER: AtomicBool = AtomicBool::new(false);

struct KeyView {
    tier: SensorTier,
    label: String,
}

#[derive(Clone)]
struct Job {
    root: PathBuf,
    file: PathBuf,
    language: SensorLanguage,
    request: CheckRequest,
}

struct SensorHub {
    host: SensorHost,
    supervisor: SensorSupervisor,
    scheduler: Scheduler,
    coalescer: Coalescer,
    control: CompileControl,
    qualification_started: bool,
    sessions: BTreeMap<SensorKey, Arc<LspSession>>,
    compilers: CompilerSet,
    roots: BTreeMap<String, PathBuf>,
    versions: BTreeMap<String, u64>,
    pending: BTreeMap<(SensorTier, String), Job>,
    views: BTreeMap<SensorKey, KeyView>,
    diagnostics: DiagnosticStore,
    diagnostic_files: BTreeMap<(SensorTier, String), DiagnosticKey>,
}

fn hub() -> MutexGuard<'static, Option<SensorHub>> {
    HUB.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

fn tier_name(tier: SensorTier) -> &'static str {
    match tier {
        SensorTier::Syntax => "syntax",
        SensorTier::FastLocal => "fast_local",
        SensorTier::LiveSemantic => "live_semantic",
        SensorTier::Targeted => "targeted",
        SensorTier::Full => "full",
    }
}

fn readiness_name(readiness: Readiness) -> &'static str {
    match readiness {
        Readiness::NotStarted => "not_started",
        Readiness::Pending => "pending",
        Readiness::Ready => "ready",
        Readiness::Unknown => "unknown",
        Readiness::Disabled => "disabled",
    }
}

fn defer_name(reason: DeferReason) -> &'static str {
    match reason {
        DeferReason::Backoff => "backoff",
        DeferReason::MemoryBudget => "memory budget",
        DeferReason::ProcessSlots => "process slots",
    }
}

fn language_of(path: &Path) -> Option<SensorLanguage> {
    path.extension()
        .and_then(|extension| extension.to_str())
        .and_then(SensorLanguage::from_extension)
}

fn discover_compilers() -> CompilerSet {
    let compilers = COMPILER_NAMES
        .iter()
        // A compiler that is only a batch file is still one to deny.
        .map(|name| tool_program(name).map_or_else(|batch| batch.shim, |found| found.program))
        .filter(|path| path.is_absolute())
        .collect();
    CompilerSet {
        compilers,
        toolchain_source_roots: Vec::new(),
    }
}

fn config_files(language: SensorLanguage) -> &'static [&'static str] {
    match language {
        SensorLanguage::Rust => &["Cargo.toml", "rust-toolchain.toml", "rust-toolchain"],
        SensorLanguage::TypeScript => &["tsconfig.json", "package.json", ".eslintrc.json"],
        SensorLanguage::Python => &["pyproject.toml", "ruff.toml", "pyrightconfig.json"],
        SensorLanguage::Swift => &["Package.swift", ".swiftlint.yml"],
    }
}

fn sensor_key(root: &Path, language: SensorLanguage) -> SensorKey {
    let mut contents = Vec::new();
    for name in config_files(language) {
        let text = std::fs::read_to_string(root.join(name)).unwrap_or_default();
        contents.push(format!("{name}\n{text}"));
    }
    let parts: Vec<&str> = contents.iter().map(String::as_str).collect();
    let toolchain = std::fs::read_to_string(root.join("rust-toolchain.toml"))
        .or_else(|_| std::fs::read_to_string(root.join("rust-toolchain")))
        .unwrap_or_default();
    SensorKey::new(
        root.to_string_lossy().into_owned(),
        language,
        digest_parts(&[&toolchain]),
        digest_parts(&parts),
        format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
    )
}

impl SensorHub {
    fn new(host: SensorHost) -> Self {
        Self {
            host,
            supervisor: SensorSupervisor::new(
                SupervisorConfig::new(MACHINE_MEMORY_BUDGET_BYTES),
                ResourceAuthority::new(ResourceProfile::Practical),
            ),
            scheduler: Scheduler::default(),
            coalescer: Coalescer::default(),
            control: CompileControl::Unqualified {
                platform: std::env::consts::OS,
                reason: CONTROL_UNQUALIFIED_REASON.into(),
            },
            qualification_started: false,
            sessions: BTreeMap::new(),
            compilers: discover_compilers(),
            roots: BTreeMap::new(),
            versions: BTreeMap::new(),
            pending: BTreeMap::new(),
            views: BTreeMap::new(),
            diagnostics: DiagnosticStore::default(),
            diagnostic_files: BTreeMap::new(),
        }
    }

    fn set_view(&mut self, key: SensorKey, tier: SensorTier, label: String) {
        self.views.insert(key, KeyView { tier, label });
    }

    fn record_event(&mut self, event: SupervisorEvent) {
        let (key, label) = match event {
            SupervisorEvent::Crashed { key, .. } => (key, "analyser exited; result unknown"),
            SupervisorEvent::Disabled { key } => (key, "analyser disabled after repeated crashes"),
            SupervisorEvent::IdleStopped { key } => (key, "analyser stopped after idle period"),
            SupervisorEvent::Evicted { key } => (key, "analyser stopped to free memory"),
        };
        self.sessions.remove(&key);
        let tier = self
            .views
            .get(&key)
            .map_or(SensorTier::LiveSemantic, |view| view.tier);
        self.set_view(key, tier, label.into());
    }

    fn admit(&mut self, job: Job) -> Option<Job> {
        let key = (job.request.tier, job.request.input_digest.clone());
        match self.scheduler.submit(job.request.clone()) {
            Admission::Run => {
                self.pending.insert(key, job.clone());
                Some(job)
            }
            Admission::Queued => {
                self.pending.insert(key, job);
                None
            }
            Admission::Joined => None,
        }
    }

    fn drain_queue(&mut self, jobs: &mut Vec<Job>) {
        while let Some(request) = self.scheduler.next_runnable() {
            let key = (request.tier, request.input_digest.clone());
            if let Some(job) = self.pending.get(&key) {
                jobs.push(job.clone());
            }
        }
    }

    fn plan(&mut self, now: Instant) -> Vec<Job> {
        let events = self.supervisor.tick(now);
        for event in events {
            self.record_event(event);
        }
        let mut jobs = Vec::new();
        for scope in self.coalescer.drain_ready(now_ms()) {
            let Some(root) = self.roots.remove(&scope) else {
                continue;
            };
            let file = PathBuf::from(&scope);
            let Some(language) = language_of(&file) else {
                continue;
            };
            let content = std::fs::read(&file).unwrap_or_default();
            let content = String::from_utf8_lossy(&content).into_owned();
            let version = {
                let slot = self.versions.entry(scope.clone()).or_insert(0);
                *slot += 1;
                *slot
            };
            for tier in tiers_for(ChangeType::BodyEdit) {
                let digest = digest_parts(&[
                    &scope,
                    &root.to_string_lossy(),
                    language.as_str(),
                    tier_name(tier),
                    &content,
                ]);
                let job = Job {
                    root: root.clone(),
                    file: file.clone(),
                    language,
                    request: CheckRequest {
                        scope: scope.clone(),
                        tier,
                        input_digest: digest,
                        version,
                    },
                };
                if let Some(job) = self.admit(job) {
                    jobs.push(job);
                }
            }
        }
        self.drain_queue(&mut jobs);
        jobs
    }

    fn finish(&mut self, job: &Job, label: String) -> Vec<Job> {
        let request = &job.request;
        let verdict = self
            .scheduler
            .complete(request.tier, &request.input_digest, request.version);
        self.pending
            .remove(&(request.tier, request.input_digest.clone()));
        if matches!(verdict, CompletionVerdict::Accepted { .. }) {
            let mut label = label;
            if job.language == SensorLanguage::Rust {
                if let Some(pending) = self.control.rust_result_label(false) {
                    label = format!("{label}; {pending}");
                }
            }
            let key = sensor_key(&job.root, job.language);
            self.set_view(key, request.tier, label);
        }
        let mut more = Vec::new();
        self.drain_queue(&mut more);
        more
    }

    fn qualification_pending(&mut self) -> Option<String> {
        let CompileControl::Unqualified { reason, .. } = &self.control else {
            return None;
        };
        let label = format!("{COMPILER_CHECK_PENDING}: {reason}");
        if !self.qualification_started {
            let compilers = self.compilers.clone();
            let build = self.host.build;
            let spawned = std::thread::Builder::new()
                .name("sensor-qualify".into())
                .spawn(move || qualify_control(&compilers, build));
            match spawned {
                Ok(_) => self.qualification_started = true,
                Err(error) => stderr_line!("[sensor] qualification not started: {error}"),
            }
        }
        Some(label)
    }

    fn live_session(
        &mut self,
        job: &Job,
        tool: &'static SensorTool,
    ) -> Result<(SensorKey, Arc<LspSession>), String> {
        let key = sensor_key(&job.root, job.language);
        let now = Instant::now();
        let (decision, events) = self.supervisor.request(&key, LIVE_SENSOR_MEMORY_BYTES, now);
        for event in events {
            self.record_event(event);
        }
        match decision {
            StartDecision::AlreadyRunning => {}
            StartDecision::Disabled => {
                return Err("analyser disabled after repeated crashes".into())
            }
            StartDecision::Deferred(reason) => {
                return Err(format!("live analysis deferred: {}", defer_name(reason)));
            }
            StartDecision::Start => match self.start_analyser(job, tool, &key) {
                Ok(session) => {
                    self.sessions.insert(key.clone(), Arc::new(session));
                }
                Err(refusal) => {
                    for event in self.supervisor.launch_failed(&key, now) {
                        self.record_event(event);
                    }
                    return Err(refusal);
                }
            },
        }
        let Some(session) = self.sessions.get(&key).cloned() else {
            return Err("live analyser not ready; result unknown".into());
        };
        if !self.supervisor.begin_use(&key, now) {
            return Err("live analyser not ready; result unknown".into());
        }
        Ok((key, session))
    }

    fn start_analyser(
        &mut self,
        job: &Job,
        tool: &'static SensorTool,
        key: &SensorKey,
    ) -> Result<LspSession, String> {
        let found = tool_program(tool.program).map_err(|refused| refused.to_string())?;
        let spec = AnalyserSpec {
            program: found.program,
            args: found
                .leading_args
                .into_iter()
                .chain(tool.args.iter().map(|arg| (*arg).into()))
                .collect(),
            cwd: job.root.clone(),
            helpers: Vec::new(),
            rustright_client: None,
            read_roots: std::iter::once(job.root.clone())
                .chain(found.read_roots)
                .collect(),
            write_roots: Vec::new(),
            env: Vec::new(),
        };
        let sandbox = Sandbox::new(self.supervisor.authority().clone());
        let mut child = launch_sensor(
            &sandbox,
            SensorLaunch {
                control: &self.control,
                tool,
                spec: &spec,
            },
        )
        .map_err(|refusal| refusal.to_string())?;
        let pipes = child.take_stdin().zip(child.take_stdout());
        if let Some(mut errors) = child.take_stderr() {
            let drained = std::thread::Builder::new()
                .name("sensor-stderr".into())
                .spawn(move || {
                    if let Err(error) = std::io::copy(&mut errors, &mut std::io::sink()) {
                        stderr_line!("[sensor] analyser stderr unreadable: {error}");
                    }
                });
            if let Err(error) = drained {
                stderr_line!("[sensor] analyser stderr not drained: {error}");
            }
        }
        if let Err(mut orphan) = self.supervisor.attach(key, child) {
            if orphan.terminate_tree_bounded(TERMINATE_GRACE).is_err() {
                return Err("live analyser start refused; orphan not stopped".into());
            }
            return Err("live analyser start refused".into());
        }
        self.supervisor.mark_ready(key);
        let (input, output) = pipes.ok_or("live analyser has no pipes")?;
        LspSession::start(input, output, job.root.clone())
    }
}

fn qualify_control(compilers: &CompilerSet, build: &str) {
    let interpreter = ["python3", "python"]
        .into_iter()
        .filter_map(|name| tool_program(name).ok().map(|found| found.program))
        .find(|path| path.is_absolute());
    match qualify_recorded(&crate::cli::state_root(), compilers, interpreter, build) {
        Ok(control) => {
            if let Some(hub) = hub().as_mut() {
                hub.control = control;
            }
        }
        Err(error) => stderr_line!("[sensor] compile control not qualified: {error}"),
    }
}

fn live_label(job: &Job) -> String {
    let Some(tool) = adapter_for(job.language)
        .configured_tools(&job.root)
        .into_iter()
        .find(|tool| tool.tier == SensorTier::LiveSemantic)
        .filter(|_| job.language != SensorLanguage::Rust || job.root.join("Cargo.toml").is_file())
    else {
        return "no live analyser configured".into();
    };
    let relative = relative_path(&job.root, &job.file.to_string_lossy());
    let before = content_digest(&job.file);
    let (compilers, session) = {
        let mut slot = hub();
        let Some(hub) = slot.as_mut() else {
            return "resident stopped".into();
        };
        if let Some(pending) = hub.qualification_pending() {
            return pending;
        }
        let session = if tool.completion == CompletionContract::LspVersionAndQuiescence {
            match hub.live_session(job, tool) {
                Ok(session) => Some(session),
                Err(label) => return label,
            }
        } else {
            None
        };
        (hub.compilers.clone(), session)
    };
    let checked = match &session {
        Some((_, session)) => session.check(tool.name, &job.file, &relative),
        None => {
            let sandbox = Sandbox::new(ResourceAuthority::new(ResourceProfile::Practical));
            let result = run_tool(&sandbox, &job.root, tool, &job.file, &compilers);
            result
                .complete
                .then(|| parse_problems(result.tool, &result.stdout, result.exit_code, &job.root))
                .flatten()
                .map(|problems| {
                    problems
                        .into_iter()
                        .filter(|problem| problem.path == relative)
                        .collect()
                })
                .ok_or_else(|| "check incomplete".to_owned())
        }
    };
    if let Some((key, _)) = &session {
        if let Some(hub) = hub().as_mut() {
            hub.supervisor.end_use(key, Instant::now());
        }
    }
    match checked {
        Ok(problems) => {
            store_diagnostics(job, &before, &[tool.name], &relative, &problems, true);
            format!("{}: {} problems", tool.name, problems.len())
        }
        Err(error) => {
            if let Some(hub) = hub().as_mut() {
                hub.diagnostic_files
                    .remove(&(SensorTier::LiveSemantic, relative));
            }
            format!("{}: result unknown, {error}", tool.name)
        }
    }
}

fn fast_local_label(job: &Job, compilers: &CompilerSet) -> String {
    let sandbox = Sandbox::new(ResourceAuthority::new(ResourceProfile::Practical));
    let relative = relative_path(&job.root, &job.file.to_string_lossy());
    let before = content_digest(&job.file);
    let mut problems = Vec::new();
    let mut all_complete = true;
    let results: Vec<String> = adapter_for(job.language)
        .configured_tools(&job.root)
        .into_iter()
        .filter(|tool| tool.tier == SensorTier::FastLocal && tool.authority == ToolAuthority::Pure)
        .map(|tool| {
            let result = run_tool(&sandbox, &job.root, tool, &job.file, compilers);
            let parsed = result
                .complete
                .then(|| parse_problems(result.tool, &result.stdout, result.exit_code, &job.root))
                .flatten();
            match (parsed, result.exit_code) {
                (Some(found), Some(code)) => {
                    problems.extend(found.into_iter().filter(|problem| problem.path == relative));
                    format!("{}: exit {code}", result.tool)
                }
                _ => {
                    all_complete = false;
                    format!("{}: incomplete", result.tool)
                }
            }
        })
        .collect();
    if results.is_empty() {
        return "no fast-local tool configured".into();
    }
    let tool_names: Vec<&str> = adapter_for(job.language)
        .configured_tools(&job.root)
        .into_iter()
        .filter(|tool| tool.tier == SensorTier::FastLocal && tool.authority == ToolAuthority::Pure)
        .map(|tool| tool.name)
        .collect();
    store_diagnostics(
        job,
        &before,
        &tool_names,
        &relative,
        &problems,
        all_complete,
    );
    if !all_complete {
        if let Some(hub) = hub().as_mut() {
            hub.diagnostic_files
                .remove(&(SensorTier::FastLocal, relative));
        }
    }
    let host = hub().as_ref().map(|hub| hub.host);
    if let Some(host) = host {
        (host.complete_file)(&job.root, &job.file, problems, all_complete);
    }
    results.join("; ")
}

const BASELINE_EXTRA_CONFIG: [&str; 2] = ["rustfmt.toml", ".rustfmt.toml"];

/// Fast-local problems of the committed `content` of a file, or `None` when the check
/// could not be completed.
pub fn analyse_committed(root: &Path, relative: &str, content: &[u8]) -> Option<Vec<Problem>> {
    let target = Path::new(relative);
    let confined = target
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)));
    if !confined {
        return None;
    }
    let Some(language) = language_of(target) else {
        return Some(Vec::new());
    };
    let parent = crate::cli::state_root().join("scratch");
    std::fs::create_dir_all(&parent).ok()?;
    let scratch = tempfile::Builder::new()
        .prefix("baseline-")
        .tempdir_in(&parent)
        .ok()?;
    let file = scratch.path().join(relative);
    std::fs::create_dir_all(file.parent()?).ok()?;
    std::fs::write(&file, content).ok()?;
    for name in config_files(language)
        .iter()
        .chain(BASELINE_EXTRA_CONFIG.iter())
    {
        let from = root.join(name);
        if from.is_file() {
            rightkit_fs::copy_tree(
                &from,
                &scratch.path().join(name),
                rightkit_fs::CopyOptions::new(false, false),
            )
            .ok()?;
        }
    }
    let adapter = adapter_for(language);
    let names = |folder: &Path| -> Vec<&'static str> {
        adapter
            .configured_tools(folder)
            .into_iter()
            .map(|tool| tool.name)
            .collect()
    };
    if names(root) != names(scratch.path()) {
        return None;
    }
    let sandbox = Sandbox::new(ResourceAuthority::new(ResourceProfile::Practical));
    let compilers = discover_compilers();
    let mut problems = Vec::new();
    for tool in adapter
        .configured_tools(scratch.path())
        .into_iter()
        .filter(|tool| tool.tier == SensorTier::FastLocal && tool.authority == ToolAuthority::Pure)
    {
        let result = run_tool(&sandbox, scratch.path(), tool, &file, &compilers);
        if !result.complete {
            return None;
        }
        problems.extend(
            parse_problems(
                result.tool,
                &result.stdout,
                result.exit_code,
                scratch.path(),
            )?
            .into_iter()
            .filter(|problem| problem.path == relative),
        );
    }
    Some(problems)
}

fn content_digest(file: &Path) -> Option<String> {
    let bytes = std::fs::read(file).ok()?;
    Some(digest_parts(&[&String::from_utf8_lossy(&bytes)]))
}

fn store_diagnostics(
    job: &Job,
    before: &Option<String>,
    tool_names: &[&str],
    relative: &str,
    problems: &[Problem],
    complete: bool,
) {
    let Some(before) = before else {
        return;
    };
    if content_digest(&job.file).as_ref() != Some(before) {
        return;
    }
    let config = sensor_key(&job.root, job.language).digest();
    let key = DiagnosticKey::local_lint(before, &config, &tool_names.join(","), relative);
    let result = StoredResult {
        problems: problems.to_vec(),
        complete,
    };
    let mut slot = hub();
    let Some(hub) = slot.as_mut() else {
        return;
    };
    if matches!(
        hub.diagnostics.put(key.clone(), result),
        PutOutcome::Stored { .. }
    ) {
        hub.diagnostic_files
            .insert((job.request.tier, relative.to_owned()), key);
    }
}

fn diagnostics_json(hub: &mut SensorHub) -> Value {
    let files: Vec<((SensorTier, String), DiagnosticKey)> = hub
        .diagnostic_files
        .iter()
        .map(|(entry, key)| (entry.clone(), key.clone()))
        .collect();
    let mut shown = Vec::new();
    for ((tier, path), key) in files {
        let Some(stored) = hub.diagnostics.get(&key) else {
            hub.diagnostic_files.remove(&(tier, path));
            continue;
        };
        shown.push(json!({
            "path": path,
            "tier": tier_name(tier),
            "complete": stored.complete,
            "problems": stored.problems.iter().map(|problem| json!({
                "tool": problem.tool,
                "code": problem.code,
                "message": problem.message,
                "line": problem.line,
            })).collect::<Vec<Value>>(),
        }));
    }
    json!({
        "entries": hub.diagnostics.len(),
        "bytes": hub.diagnostics.total_bytes(),
        "quotaBytes": hub.diagnostics.quota(),
        "files": shown,
    })
}

fn execute(job: &Job) -> String {
    match job.request.tier {
        SensorTier::Syntax => "syntax: graph refresh".into(),
        SensorTier::FastLocal => {
            let compilers = hub()
                .as_ref()
                .map(|hub| hub.compilers.clone())
                .unwrap_or_else(|| CompilerSet {
                    compilers: Vec::new(),
                    toolchain_source_roots: Vec::new(),
                });
            fast_local_label(job, &compilers)
        }
        SensorTier::LiveSemantic => live_label(job),
        SensorTier::Targeted | SensorTier::Full => hub()
            .as_ref()
            .map_or_else(String::new, |hub| hub.host.routed_label.into()),
    }
}

fn run_jobs(mut jobs: Vec<Job>) {
    while let Some(job) = jobs.pop() {
        let label = execute(&job);
        let mut slot = hub();
        let Some(hub) = slot.as_mut() else {
            return;
        };
        jobs.extend(hub.finish(&job, label));
    }
}

pub fn start(host: SensorHost) {
    let mut slot = hub();
    if slot.is_none() {
        *slot = Some(SensorHub::new(host));
    }
}

pub fn tick() {
    let jobs = {
        let mut slot = hub();
        let Some(hub) = slot.as_mut() else {
            return;
        };
        hub.plan(Instant::now())
    };
    if jobs.is_empty() {
        return;
    }
    let worker_jobs = jobs.clone();
    let spawned = std::thread::Builder::new()
        .name("sensor-run".into())
        .spawn(move || run_jobs(worker_jobs));
    if spawned.is_err() {
        let mut slot = hub();
        if let Some(hub) = slot.as_mut() {
            for job in &jobs {
                hub.finish(job, "sensor worker unavailable".into());
            }
        }
    }
}

pub fn shutdown() -> usize {
    match hub().take() {
        Some(mut hub) => hub.supervisor.shutdown_all(),
        None => 0,
    }
}

fn pending_edits() -> bool {
    hub().as_ref().is_some_and(|hub| !hub.coalescer.is_empty())
}

fn arm_coalesce_timer() {
    if COALESCE_TIMER.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("sensor-coalesce".into())
        .spawn(|| {
            loop {
                rightkit_wait::named("sensor coalesce window")
                    .settle(Duration::from_millis(COALESCE_WINDOW_MS + 50));
                tick();
                if !pending_edits() {
                    break;
                }
            }
            COALESCE_TIMER.store(false, Ordering::Release);
            if pending_edits() {
                arm_coalesce_timer();
            }
        });
    if spawned.is_err() {
        COALESCE_TIMER.store(false, Ordering::Release);
    }
}

pub fn note_edit(root: &Path, file: &str) {
    let path = if Path::new(file).is_absolute() {
        PathBuf::from(file)
    } else {
        root.join(file)
    };
    if language_of(&path).is_none() {
        return;
    }
    {
        let mut slot = hub();
        let Some(hub) = slot.as_mut() else {
            return;
        };
        let scope = path.to_string_lossy().into_owned();
        hub.roots.insert(scope.clone(), root.to_path_buf());
        hub.coalescer.push(scope, now_ms());
    }
    arm_coalesce_timer();
}

pub fn status_json() -> Value {
    let mut slot = hub();
    let Some(hub) = slot.as_mut() else {
        return json!({"resident": false, "keys": []});
    };
    let diagnostics = diagnostics_json(hub);
    let hub = &*hub;
    let keys: Vec<Value> = hub
        .views
        .iter()
        .map(|(key, view)| {
            json!({
                "repositoryRoot": key.repository_root,
                "language": key.language.as_str(),
                "digest": key.digest(),
                "state": readiness_name(hub.supervisor.readiness(key)),
                "tier": tier_name(view.tier),
                "lastResult": view.label,
            })
        })
        .collect();
    json!({
        "resident": true,
        "compileControl": if hub.control.qualified().is_some() { "qualified" } else { "unqualified" },
        "running": hub.supervisor.running_count(),
        "queued": hub.scheduler.queued_count(),
        "keys": keys,
        "diagnostics": diagnostics,
    })
}

pub fn check_one_shot(root: &Path, file: &str) -> Result<Value, String> {
    let path = if Path::new(file).is_absolute() {
        PathBuf::from(file)
    } else {
        root.join(file)
    };
    let language = language_of(&path)
        .ok_or_else(|| format!("blueprint check: no sensor adapter for {file}"))?;
    let report = run_one_shot(root, language, &path, &discover_compilers());
    let results: Vec<Value> = report
        .results
        .iter()
        .map(|result| {
            json!({
                "tool": result.tool,
                "tier": tier_name(result.tier),
                "complete": result.complete,
                "exitCode": result.exit_code,
                "output": result.stdout,
            })
        })
        .collect();
    Ok(json!({
        "mode": "one_shot",
        "label": report.label,
        "tiers": report.tiers.iter().map(|tier| tier_name(*tier)).collect::<Vec<_>>(),
        "results": results,
        "skippedLiveTiers": report.skipped_live_tiers.iter().map(|tier| tier_name(*tier)).collect::<Vec<_>>(),
    }))
}

pub fn resident_check(args: &Value) -> Option<Result<Value, String>> {
    let query = args.get("query").and_then(Value::as_array)?;
    if query.first().and_then(Value::as_str) != Some("check") {
        return None;
    }
    let file = query.get(1).and_then(Value::as_str);
    let cwd = args.get("cwd").and_then(Value::as_str);
    let (Some(file), Some(cwd)) = (file, cwd) else {
        return Some(Err("blueprint check requires a file".into()));
    };
    note_edit(Path::new(cwd), file);
    Some(Ok(
        json!({"mode": "resident", "queued": true, "sensors": status_json()}),
    ))
}

pub fn observe_blueprint(args: &Value, result: Result<Value, String>) -> Result<Value, String> {
    let verb = args
        .get("query")
        .and_then(Value::as_array)
        .and_then(|query| query.first())
        .and_then(Value::as_str);
    match (verb, result) {
        (Some("refresh"), Ok(data)) => {
            let cwd = args.get("cwd").and_then(Value::as_str);
            let file = args.get("file").and_then(Value::as_str);
            if let (Some(cwd), Some(file)) = (cwd, file) {
                note_edit(Path::new(cwd), file);
            }
            Ok(data)
        }
        (Some("status"), Ok(Value::Object(mut fields))) => {
            fields.insert("sensors".into(), status_json());
            Ok(Value::Object(fields))
        }
        (_, other) => other,
    }
}
