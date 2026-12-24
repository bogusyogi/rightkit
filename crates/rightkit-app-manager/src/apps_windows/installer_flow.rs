//! What happens when a package arrives in a watched folder: wait until the download has settled,
//! check a private copy of it, decide whether to ask or to install, and carry out the person's
//! choice (install, replace, quit and update, undo, open, recycle). The host renders each
//! [`Prompt`] in its own words and passes the chosen [`Choice`] back.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rightkit_child_process::OwnedCommand;
use rightkit_child_process::reveal::{PathScope, RevealAction};
use rightkit_file_watch::{TypedOptions, TypedWatcher, WatchEvent};

use super::installer::{self as pkg, InstallError, Look, PackageKind, Staged};

const MAX_HANDLED: usize = 512;
const WATCH_POLL: Duration = Duration::from_secs(1);

/// What the person can do with a prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Install,
    Replace,
    QuitAndUpdate,
    Undo,
    Open,
    Recycle,
    OpenInstaller,
    ShowFile,
    Cancel,
    Dismiss,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Trust {
    /// The signature verified; the name is `None` when the certificate gives none.
    Signed(Option<String>),
    Unsigned,
}

/// A package that was looked at.
#[derive(Clone, Debug)]
pub struct Item {
    pub path: PathBuf,
    pub kind: PackageKind,
    pub trust: Trust,
    pub name: String,
    pub version: String,
    pub installed: Option<String>,
    id: String,
    location: Option<String>,
    running: bool,
    uncertain: bool,
    same_signer: bool,
    relaunch: Vec<PathBuf>,
    staged: Option<Staged>,
}

impl Item {
    fn work_path(&self) -> &Path {
        self.staged.as_ref().map_or(&self.path, |s| &s.file)
    }

    fn signed(&self) -> bool {
        matches!(self.trust, Trust::Signed(_))
    }
}

/// How the installed and the downloaded version compare, for wording a replacement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Replacement {
    /// The same three-part version with another build number.
    OtherBuild {
        version: String,
        installed: u64,
        download: u64,
    },
    /// Either version is unknown.
    Unknown,
    Same {
        installed: String,
    },
    Different {
        installed: String,
        download: String,
    },
}

pub fn replacement(download: &str, installed: &str) -> Replacement {
    let parts = |text: &str| crate::apps::dotted_version_parts(text).unwrap_or_default();
    match (parts(installed).as_slice(), parts(download).as_slice()) {
        (&[a, b, c, old], &[d, e, f, new]) if [a, b, c] == [d, e, f] && old != new => {
            Replacement::OtherBuild {
                version: format!("{a}.{b}.{c}"),
                installed: old,
                download: new,
            }
        }
        _ if download.is_empty() || installed.is_empty() => Replacement::Unknown,
        _ if crate::apps::dotted_versions_equal(download, installed) => Replacement::Same {
            installed: installed.to_string(),
        },
        _ => Replacement::Different {
            installed: installed.to_string(),
            download: download.to_string(),
        },
    }
}

#[derive(Clone, Debug)]
pub enum Failure {
    /// The installer's own account.
    Install(String),
    Remove,
    Recycle,
}

/// What the person is being told or asked.
#[derive(Clone, Debug)]
pub enum Prompt {
    Ask(Item),
    Untrusted(Item),
    Replace(Item),
    QuitAndUpdate(Item),
    Unverifiable(Item),
    Installer(Item),
    Several(usize),
    Installing {
        name: String,
        cancel: bool,
    },
    Installed {
        name: String,
        version: String,
        previous: Option<String>,
        reopened: bool,
    },
    Closing(String),
    Undoing(String),
    Undone {
        name: String,
        updated: bool,
    },
    Cancelled(String),
    Failed {
        name: String,
        why: Failure,
    },
    StillOpen(String),
    Recycling(String),
    Recycled {
        name: String,
        undoable: bool,
    },
}

/// What a prompt is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Ask,
    Working,
    Done,
    Problem,
}

impl Prompt {
    pub fn stage(&self) -> Stage {
        match self {
            Self::Ask(_)
            | Self::Untrusted(_)
            | Self::Replace(_)
            | Self::QuitAndUpdate(_)
            | Self::Unverifiable(_)
            | Self::Installer(_)
            | Self::Several(_) => Stage::Ask,
            Self::Installing { .. } | Self::Closing(_) | Self::Undoing(_) | Self::Recycling(_) => {
                Stage::Working
            }
            Self::Installed { .. }
            | Self::Undone { .. }
            | Self::Cancelled(_)
            | Self::Recycled { .. } => Stage::Done,
            Self::Failed { .. } | Self::StillOpen(_) => Stage::Problem,
        }
    }

    fn item(&self) -> Option<&Item> {
        match self {
            Self::Ask(item)
            | Self::Untrusted(item)
            | Self::Replace(item)
            | Self::QuitAndUpdate(item)
            | Self::Unverifiable(item)
            | Self::Installer(item) => Some(item),
            _ => None,
        }
    }
}

/// The mark a prompt's card leads with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Something went wrong.
    Problem,
    /// Finished, with nothing left to do about it.
    Finished,
    /// The package itself.
    Package,
}

impl Prompt {
    /// The buttons it offers, in order. Closing the card is always offered besides.
    pub fn choices(&self) -> Vec<Choice> {
        match self {
            Self::Ask(_) | Self::Untrusted(_) => vec![Choice::Install],
            Self::Replace(_) => vec![Choice::Replace],
            Self::QuitAndUpdate(_) | Self::StillOpen(_) => vec![Choice::QuitAndUpdate],
            Self::Unverifiable(_) | Self::Several(_) | Self::Failed { .. } => {
                vec![Choice::ShowFile]
            }
            Self::Installer(_) => vec![Choice::OpenInstaller],
            Self::Installing { cancel: true, .. } => vec![Choice::Cancel],
            Self::Installed { .. } => vec![Choice::Open, Choice::Undo, Choice::Recycle],
            Self::Recycled { undoable: true, .. } => vec![Choice::Open, Choice::Undo],
            Self::Installing { .. }
            | Self::Closing(_)
            | Self::Undoing(_)
            | Self::Undone { .. }
            | Self::Cancelled(_)
            | Self::Recycling(_)
            | Self::Recycled { .. } => Vec::new(),
        }
    }

    /// Whether `choice` on this card acts on a package that could not be verified: the host words
    /// that button as such.
    pub fn acts_unverified(&self, choice: Choice) -> bool {
        matches!(
            (self, choice),
            (Self::Untrusted(_), Choice::Install) | (Self::Unverifiable(_), Choice::ShowFile)
        )
    }

    /// Whether the card has a button row: work that cannot be stopped has none.
    pub fn has_buttons(&self) -> bool {
        self.stage() != Stage::Working || !self.choices().is_empty()
    }

    pub fn mark(&self) -> Mark {
        match self.stage() {
            Stage::Problem => Mark::Problem,
            Stage::Done if self.choices().is_empty() => Mark::Finished,
            _ => Mark::Package,
        }
    }

    /// The package asked about, for its icon.
    pub fn package_path(&self) -> Option<&Path> {
        self.item().map(|item| item.path.as_path())
    }
}

/// Timings and thread names.
#[derive(Clone, Copy, Debug)]
pub struct FlowConfig {
    /// How long a file must hold still before it is looked at.
    pub settle: Duration,
    pub give_up: Duration,
    /// The window in which an unasked install can still be cancelled.
    pub grace: Duration,
    pub ask_hold: Duration,
    pub undo_hold: Duration,
    pub note_hold: Duration,
    pub watch_thread: &'static str,
    pub tick_thread: &'static str,
    pub job_thread: &'static str,
    pub check_thread: &'static str,
    pub open_thread: &'static str,
}

/// What the flow asks of its host.
pub trait InstallerHost: Sync {
    /// Where private copies are checked.
    fn stage_root(&self) -> Option<PathBuf>;
    /// The folder watched for packages.
    fn watched_dir(&self) -> Option<PathBuf>;
    /// Whether arrivals are offered at all.
    fn watching_enabled(&self) -> bool;
    /// Whether a newer build of an installed app replaces it unasked.
    fn auto_update(&self) -> bool;
    /// The prompt changed.
    fn changed(&self);
    fn log(&self, event: &str, fields: &[(&str, &str)]);
}

/// The prompt on screen and the file it is about.
#[derive(Clone, Debug)]
pub struct Shown {
    pub prompt: Prompt,
    pub icon: Option<PathBuf>,
    hold: Option<Duration>,
    expires: Option<Instant>,
}

#[derive(Clone, Debug)]
struct Undo {
    kind: PackageKind,
    name: String,
    target: String,
    updated: bool,
}

#[derive(Default)]
struct Context {
    item: Option<Item>,
    undo: Option<Undo>,
    path: Option<PathBuf>,
    cancel: Option<Arc<AtomicBool>>,
}

struct Pending {
    first: Instant,
    last: Instant,
    len: Option<u64>,
}

#[derive(Default)]
struct Model {
    shown: Option<Shown>,
    ctx: Context,
    hovering: bool,
    auto: bool,
    busy: bool,
    pending: HashMap<PathBuf, Pending>,
    handled: HashSet<(PathBuf, u64)>,
    queue: VecDeque<Vec<PathBuf>>,
}

/// Where a looked-at package goes. The order of the tests is the safety rule: an installer
/// program is only ever offered, a package without a checked private copy is never installed,
/// and an unverified signature is never installed unasked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Installer,
    Unverifiable,
    Untrusted,
    QuitAndUpdate,
    AskReplace,
    AutoReplace,
    AutoInstall,
    Ask,
}

#[derive(Clone, Copy, Debug)]
struct Facts {
    kind: PackageKind,
    signed: bool,
    staged: bool,
    installed: bool,
    running: bool,
    replaces: bool,
    auto: bool,
}

fn route(facts: Facts) -> Route {
    match facts.kind {
        PackageKind::Exe if facts.signed => Route::Installer,
        kind if kind != PackageKind::Exe && !facts.staged => Route::Unverifiable,
        _ if !facts.signed => Route::Untrusted,
        _ if facts.installed && facts.running && !facts.replaces => Route::QuitAndUpdate,
        _ if facts.installed && !facts.replaces => Route::AskReplace,
        _ if facts.replaces => Route::AutoReplace,
        _ if facts.auto => Route::AutoInstall,
        _ => Route::Ask,
    }
}

enum Fail {
    Cancelled,
    Failed(String),
    Changed,
}

pub struct InstallerFlow<H: InstallerHost + 'static> {
    host: H,
    config: FlowConfig,
    model: Mutex<Option<Model>>,
    started: AtomicBool,
    stop: AtomicBool,
    woken: Mutex<bool>,
    wake: Condvar,
}

struct ModelGuard<'a>(MutexGuard<'a, Option<Model>>);

impl std::ops::Deref for ModelGuard<'_> {
    type Target = Model;
    fn deref(&self) -> &Model {
        self.0.as_ref().expect("filled when locked")
    }
}

impl std::ops::DerefMut for ModelGuard<'_> {
    fn deref_mut(&mut self) -> &mut Model {
        self.0.as_mut().expect("filled when locked")
    }
}

impl<H: InstallerHost + 'static> InstallerFlow<H> {
    pub const fn new(host: H, config: FlowConfig) -> Self {
        Self {
            host,
            config,
            model: Mutex::new(None),
            started: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            woken: Mutex::new(false),
            wake: Condvar::new(),
        }
    }

    fn model(&self) -> ModelGuard<'_> {
        let mut guard = self.model.lock().unwrap_or_else(PoisonError::into_inner);
        guard.get_or_insert_with(|| Model {
            auto: true,
            ..Model::default()
        });
        ModelGuard(guard)
    }

    fn wake_ticker(&self) {
        *self.woken.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.wake.notify_all();
    }

    fn notify(&self) {
        self.wake_ticker();
        self.host.changed();
    }

    fn hold(&self, prompt: &Prompt) -> Option<Duration> {
        match prompt {
            Prompt::Installed { .. } => Some(self.config.undo_hold),
            Prompt::Recycled { undoable: true, .. } => Some(self.config.undo_hold),
            Prompt::Recycled { .. } | Prompt::Undone { .. } | Prompt::Cancelled(_) => {
                Some(self.config.note_hold)
            }
            _ if prompt.stage() == Stage::Working => None,
            _ => Some(self.config.ask_hold),
        }
    }

    fn show(&self, prompt: Prompt) {
        let hold = self.hold(&prompt);
        let mut model = self.model();
        let icon = prompt
            .item()
            .or(model.ctx.item.as_ref())
            .map(|item| item.path.clone())
            .filter(|path| !path.as_os_str().is_empty());
        model.shown = Some(Shown {
            prompt,
            icon,
            hold,
            expires: hold.map(|hold| Instant::now() + hold),
        });
        drop(model);
        self.notify();
    }

    fn finish(&self) {
        self.model().busy = false;
        self.notify();
    }

    /// Starts watching. Once until [`InstallerFlow::stop`].
    pub fn start(&'static self, auto: bool) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        self.stop.store(false, Ordering::SeqCst);
        self.model().auto = auto;
        if let Some(root) = self.host.stage_root() {
            pkg::clean_stage_root(&root);
        }
        let Some(dir) = self.host.watched_dir() else {
            self.host
                .log("installer_no_downloads", &[("action", "not_watching")]);
            return;
        };
        let watching = std::thread::Builder::new()
            .name(self.config.watch_thread.into())
            .spawn(move || self.watcher(&dir));
        if let Err(error) = watching {
            self.thread_failed(&error);
            return;
        }
        let ticking = std::thread::Builder::new()
            .name(self.config.tick_thread.into())
            .spawn(move || self.ticker());
        if let Err(error) = ticking {
            self.thread_failed(&error);
        }
    }

    fn thread_failed(&self, error: &std::io::Error) {
        self.host.log(
            "installer_thread_failed",
            &[("reason", error.to_string().as_str())],
        );
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.started.store(false, Ordering::SeqCst);
        self.wake_ticker();
    }

    /// Whether a new package installs without being asked.
    pub fn set_auto(&self, on: bool) {
        self.model().auto = on;
    }

    pub fn shown(&self) -> Option<Shown> {
        self.model().shown.clone()
    }

    pub fn is_shown(&self) -> bool {
        self.model().shown.is_some()
    }

    /// A prompt under the pointer does not expire; leaving it starts its time again.
    pub fn hover(&self, on: bool) {
        let mut model = self.model();
        model.hovering = on;
        if !on {
            let now = Instant::now();
            if let Some(shown) = model.shown.as_mut() {
                shown.expires = shown.hold.map(|hold| now + hold);
            }
        }
    }

    fn clear_stage(ctx: &Context) {
        if let Some(staged) = ctx.item.as_ref().and_then(|item| item.staged.as_ref()) {
            pkg::discard_stage(staged);
        }
    }

    fn discard_stage(item: &Item) {
        if let Some(staged) = &item.staged {
            pkg::discard_stage(staged);
        }
    }

    pub fn perform(&'static self, choice: Choice) {
        let (item, undo, path, cancel, was_working) = {
            let mut model = self.model();
            let snapshot = (
                model.ctx.item.clone(),
                model.ctx.undo.clone(),
                model.ctx.path.clone(),
                model.ctx.cancel.clone(),
                model
                    .shown
                    .as_ref()
                    .is_some_and(|shown| shown.prompt.stage() == Stage::Working),
            );
            if choice != Choice::Cancel {
                model.shown = None;
            }
            if choice == Choice::Dismiss {
                if !snapshot.4 {
                    Self::clear_stage(&model.ctx);
                }
                model.ctx = Context::default();
            }
            snapshot
        };
        match choice {
            Choice::Dismiss => {
                if was_working && let Some(flag) = &cancel {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            Choice::Cancel => {
                if let Some(flag) = &cancel {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            Choice::ShowFile => {
                if let Some(path) = path.or_else(|| item.as_ref().map(|i| i.path.clone())) {
                    self.reveal(&path);
                }
            }
            Choice::Install | Choice::Replace => {
                if let Some(item) = item {
                    if item.kind == PackageKind::Exe {
                        self.open_file(&item.path);
                    } else {
                        self.spawn_job(move |cancel| self.install_job(item, false, cancel));
                    }
                }
            }
            Choice::QuitAndUpdate => {
                if let Some(item) = item {
                    self.spawn_job(move |cancel| self.quit_job(item, cancel));
                }
            }
            Choice::OpenInstaller => {
                if let Some(item) = item {
                    self.open_file(&item.path);
                }
            }
            Choice::Undo => {
                if let Some(undo) = undo {
                    self.spawn_job(move |_| self.undo_job(&undo));
                }
            }
            Choice::Open => {
                if let Some(undo) = undo {
                    let opening = std::thread::Builder::new()
                        .name(self.config.open_thread.into())
                        .spawn(move || self.open_installed(&undo));
                    if let Err(error) = opening {
                        self.host.log(
                            "installer_open",
                            &[("result", "no_thread"), ("reason", &error.to_string())],
                        );
                    }
                }
            }
            Choice::Recycle => {
                if let Some(item) = item {
                    let undoable = undo.is_some();
                    self.spawn_job(move |_| self.recycle_job(&item, undoable));
                }
            }
        }
        self.notify();
    }

    fn spawn_job<F>(&'static self, job: F)
    where
        F: FnOnce(Arc<AtomicBool>) + Send + 'static,
    {
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut model = self.model();
            model.busy = true;
            model.ctx.cancel = Some(cancel.clone());
        }
        let spawned = std::thread::Builder::new()
            .name(self.config.job_thread.into())
            .spawn(move || job(cancel));
        if let Err(error) = spawned {
            self.thread_failed(&error);
            self.finish();
        }
    }

    fn watcher(&self, dir: &Path) {
        let Ok(watch) = TypedWatcher::watch_with(dir, TypedOptions::new()) else {
            self.host
                .log("installer_watch_failed", &[("action", "not_watching")]);
            return;
        };
        let root = dir.canonicalize().ok();
        while !self.stop.load(Ordering::Relaxed) {
            let first = match watch.recv_timeout(WATCH_POLL) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            let mut names = Vec::new();
            let mut failed = false;
            for event in std::iter::once(first).chain(std::iter::from_fn(|| watch.try_recv().ok()))
            {
                match event {
                    WatchEvent::Create(path) | WatchEvent::Modify(path) => {
                        names.extend(folder_name(&path, dir, root.as_deref()));
                    }
                    WatchEvent::Rename { to, .. } => {
                        names.extend(folder_name(&to, dir, root.as_deref()));
                    }
                    WatchEvent::Error(_) => {
                        failed = true;
                        break;
                    }
                    WatchEvent::Delete(_) | WatchEvent::Overflow => {}
                }
            }
            if self.host.watching_enabled() {
                let now = Instant::now();
                let mut model = self.model();
                for name in names {
                    if pkg::kind_of(&name).is_none() {
                        continue;
                    }
                    model.pending.insert(
                        dir.join(&name),
                        Pending {
                            first: now,
                            last: now,
                            len: None,
                        },
                    );
                }
            }
            self.wake_ticker();
            if failed {
                break;
            }
        }
    }

    fn ticker(&'static self) {
        while !self.stop.load(Ordering::Relaxed) {
            let busy = {
                let model = self.model();
                !model.pending.is_empty()
                    || model.shown.is_some()
                    || model.busy
                    || !model.queue.is_empty()
            };
            {
                let mut woken = self.woken.lock().unwrap_or_else(PoisonError::into_inner);
                if !*woken && !self.stop.load(Ordering::Relaxed) {
                    let wait = if busy {
                        Duration::from_millis(500)
                    } else {
                        Duration::from_secs(5)
                    };
                    woken = self
                        .wake
                        .wait_timeout_while(woken, wait, |woken| !*woken)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
                *woken = false;
            }
            if self.stop.load(Ordering::Relaxed) {
                break;
            }
            let batch = self.settled();
            let asked = {
                let model = self.model();
                (!model.busy
                    && model
                        .shown
                        .as_ref()
                        .is_some_and(|shown| shown.prompt.stage() == Stage::Ask))
                .then(|| model.ctx.item.as_ref().map(|item| item.path.clone()))
                .flatten()
            };
            let asked_gone = asked.filter(|path| matches!(path.try_exists(), Ok(false)));
            let next = {
                let mut model = self.model();
                if let Some(batch) = batch {
                    model.queue.push_back(batch);
                }
                let moot = asked_gone.is_some_and(|gone| {
                    model
                        .ctx
                        .item
                        .as_ref()
                        .is_some_and(|item| item.path == gone)
                }) && !model.busy
                    && model
                        .shown
                        .as_ref()
                        .is_some_and(|shown| shown.prompt.stage() == Stage::Ask);
                let expired = model
                    .shown
                    .as_ref()
                    .and_then(|shown| shown.expires)
                    .is_some_and(|at| Instant::now() >= at)
                    && !model.hovering
                    && !model.busy;
                if moot || expired {
                    model.shown = None;
                    Self::clear_stage(&model.ctx);
                    model.ctx = Context::default();
                    self.notify();
                }
                if model.shown.is_none() && !model.busy {
                    let next = model.queue.pop_front();
                    if next.is_some() {
                        model.busy = true;
                    }
                    next
                } else {
                    None
                }
            };
            if let Some(paths) = next {
                let spawned = std::thread::Builder::new()
                    .name(self.config.check_thread.into())
                    .spawn(move || self.check_job(&paths, true));
                if spawned.is_err() {
                    self.finish();
                }
            }
        }
    }

    fn settled(&self) -> Option<Vec<PathBuf>> {
        let due: Vec<(PathBuf, Option<u64>, Instant)> = {
            let model = self.model();
            model
                .pending
                .iter()
                .filter(|(_, entry)| entry.last.elapsed() >= self.config.settle)
                .map(|(key, entry)| (key.clone(), entry.len, entry.last))
                .collect()
        };
        let looks: Vec<(PathBuf, Instant, Look)> = due
            .into_iter()
            .map(|(key, known, last)| {
                let look = pkg::look(&key, known);
                (key, last, look)
            })
            .collect();
        let mut model = self.model();
        let mut ready = Vec::new();
        let mut gone = Vec::new();
        for (key, seen_last, look) in looks {
            let Some(entry) = model.pending.get_mut(&key) else {
                continue;
            };
            if entry.last != seen_last {
                continue;
            }
            match look {
                Look::Gone => gone.push(key),
                Look::Grew(len) => {
                    entry.len = Some(len);
                    entry.last = Instant::now();
                }
                Look::Same { len, open } => {
                    if open && len > 0 {
                        ready.push((key, len));
                    } else if entry.first.elapsed() > self.config.give_up {
                        gone.push(key);
                    }
                }
            }
        }
        for key in gone {
            model.pending.remove(&key);
        }
        let mut batch = Vec::new();
        for (key, len) in ready {
            model.pending.remove(&key);
            if model.handled.len() >= MAX_HANDLED {
                model.handled.clear();
            }
            if model.handled.insert((key.clone(), len)) {
                batch.push(key);
            }
        }
        (!batch.is_empty()).then_some(batch)
    }

    fn check_job(&'static self, paths: &[PathBuf], may_auto: bool) {
        if paths.len() > 1 {
            let dir = paths[0].parent().map(Path::to_path_buf);
            let mut model = self.model();
            Self::clear_stage(&model.ctx);
            model.ctx = Context {
                path: dir,
                ..Context::default()
            };
            drop(model);
            self.show(Prompt::Several(paths.len()));
            self.finish();
            return;
        }
        let Some(source) = paths.first() else {
            self.finish();
            return;
        };
        let staged = if pkg::kind_of(&source.file_name().unwrap_or_default().to_string_lossy())
            .is_some_and(|kind| kind != PackageKind::Exe)
        {
            self.host
                .stage_root()
                .and_then(|root| pkg::stage(&root, source))
        } else {
            None
        };
        let Some(item) = analyze(source, staged) else {
            self.finish();
            return;
        };
        let auto = {
            let mut model = self.model();
            Self::clear_stage(&model.ctx);
            model.ctx = Context {
                item: Some(item.clone()),
                undo: None,
                path: Some(item.path.clone()),
                cancel: None,
            };
            may_auto && model.auto && item.staged.is_some()
        };
        let auto_update = may_auto && item.staged.is_some() && self.host.auto_update();
        let replaces = item.installed.is_some() && (auto || auto_update) && auto_replaceable(&item);
        let facts = Facts {
            kind: item.kind,
            signed: item.signed(),
            staged: item.staged.is_some(),
            installed: item.installed.is_some(),
            running: item.running,
            replaces,
            auto,
        };
        match route(facts) {
            Route::Installer => self.show(Prompt::Installer(item)),
            Route::Unverifiable => self.show(Prompt::Unverifiable(item)),
            Route::Untrusted => self.show(Prompt::Untrusted(item)),
            Route::QuitAndUpdate => self.show(Prompt::QuitAndUpdate(item)),
            Route::AskReplace => self.show(Prompt::Replace(item)),
            Route::AutoReplace => {
                let cancel = Arc::new(AtomicBool::new(false));
                self.model().ctx.cancel = Some(cancel.clone());
                self.replace_job(item, cancel);
                return;
            }
            Route::AutoInstall => {
                let cancel = Arc::new(AtomicBool::new(false));
                self.model().ctx.cancel = Some(cancel.clone());
                self.install_job(item, true, cancel);
                return;
            }
            Route::Ask => self.show(Prompt::Ask(item)),
        }
        self.finish();
    }

    fn grace_window(&self, item: &Item, cancel: &AtomicBool) -> bool {
        self.show(Prompt::Installing {
            name: item.name.clone(),
            cancel: true,
        });
        let cancelled = rightkit_wait::named("the install cancel window").poll_until(
            Instant::now() + self.config.grace,
            Duration::from_millis(100),
            || cancel.load(Ordering::SeqCst).then_some(()),
        );
        if cancelled.is_some() {
            Self::discard_stage(item);
            self.model().ctx = Context::default();
            self.show(Prompt::Cancelled(item.name.clone()));
            self.finish();
            return false;
        }
        true
    }

    fn replace_job(&'static self, item: Item, cancel: Arc<AtomicBool>) {
        if !self.grace_window(&item, &cancel) {
            return;
        }
        if item.running {
            self.quit_job(item, cancel);
        } else {
            self.install_job(item, false, cancel);
        }
    }

    fn install_job(&'static self, item: Item, grace: bool, cancel: Arc<AtomicBool>) {
        if grace && !self.grace_window(&item, &cancel) {
            return;
        }
        self.show(Prompt::Installing {
            name: item.name.clone(),
            cancel: false,
        });
        let outcome = do_install(&item);
        Self::discard_stage(&item);
        match outcome {
            Err(Fail::Changed) => {
                self.host
                    .log("installer_stage_changed", &[("kind", kind_name(item.kind))]);
                self.check_job(std::slice::from_ref(&item.path), false);
                return;
            }
            Ok(undo) => {
                pkg::relaunch_apps(&item.relaunch);
                self.model().ctx.undo = Some(undo);
                self.show(Prompt::Installed {
                    name: item.name.clone(),
                    version: item.version.clone(),
                    previous: item.installed.clone(),
                    reopened: !item.relaunch.is_empty(),
                });
            }
            Err(Fail::Cancelled) => self.show(Prompt::Cancelled(item.name.clone())),
            Err(Fail::Failed(why)) => {
                self.host
                    .log("installer_failed", &[("kind", kind_name(item.kind))]);
                self.show(Prompt::Failed {
                    name: item.name.clone(),
                    why: Failure::Install(why),
                });
            }
        }
        self.finish();
    }

    fn quit_job(&'static self, mut item: Item, cancel: Arc<AtomicBool>) {
        self.show(Prompt::Closing(item.name.clone()));
        let (left, exes) = item
            .location
            .as_deref()
            .and_then(|location| pkg::running_processes(location, true))
            .unwrap_or((1, Vec::new()));
        item.relaunch = exes;
        if left > 0 {
            self.model().ctx.item = Some(item.clone());
            self.show(Prompt::StillOpen(item.name.clone()));
            self.finish();
            return;
        }
        self.install_job(item, false, cancel);
    }

    fn undo_job(&self, undo: &Undo) {
        self.show(Prompt::Undoing(undo.name.clone()));
        if pkg::remove_package(undo.kind, &undo.target) {
            self.show(Prompt::Undone {
                name: undo.name.clone(),
                updated: undo.updated,
            });
        } else {
            self.show(Prompt::Failed {
                name: undo.name.clone(),
                why: Failure::Remove,
            });
        }
        self.finish();
    }

    fn open_installed(&self, undo: &Undo) {
        let started = pkg::open_installed(undo.kind, &undo.target, &undo.name);
        self.host.log(
            "installer_opened",
            &[("result", if started { "started" } else { "not_found" })],
        );
    }

    fn recycle_job(&self, item: &Item, undoable: bool) {
        self.show(Prompt::Recycling(item.name.clone()));
        if pkg::recycle_download(&item.path) {
            self.host
                .log("installer_recycled", &[("result", "recycled")]);
            self.show(Prompt::Recycled {
                name: item.name.clone(),
                undoable,
            });
        } else {
            self.host.log("installer_recycled", &[("result", "failed")]);
            self.show(Prompt::Failed {
                name: item.name.clone(),
                why: Failure::Recycle,
            });
        }
        self.finish();
    }

    fn reveal(&self, path: &Path) {
        let Some(parent) = path.parent() else {
            return;
        };
        let Ok(scope) = PathScope::new([parent]) else {
            return;
        };
        let action = if path.is_dir() {
            RevealAction::Open
        } else {
            RevealAction::Reveal
        };
        if let Err(error) = rightkit_child_process::reveal::launch(path, &scope, action) {
            self.host.log(
                "installer_reveal",
                &[("result", "failed"), ("reason", &error.to_string())],
            );
        }
    }

    fn open_file(&self, path: &Path) {
        if !path.exists() {
            return;
        }
        if is_setup_program(path) {
            if let Some(parent) = path.parent()
                && let Ok(scope) = PathScope::new([parent])
                && let Err(error) = rightkit_child_process::reveal::open_installer(path, &scope)
            {
                self.host.log(
                    "installer_open",
                    &[("result", "failed"), ("reason", &error.to_string())],
                );
            }
            return;
        }
        let mut command = OwnedCommand::new(pkg::system_file("explorer.exe"));
        command.command_mut().arg(path);
        if let Err(error) = command.spawn_uncontained_detached() {
            self.host.log(
                "installer_open",
                &[("result", "failed"), ("reason", &error.to_string())],
            );
        }
    }
}

fn is_setup_program(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["exe", "msi", "msp"]
                .iter()
                .any(|setup| ext.eq_ignore_ascii_case(setup))
        })
}

fn folder_name(path: &Path, dir: &Path, root: Option<&Path>) -> Option<String> {
    let parent = path.parent()?;
    if parent != dir && Some(parent) != root {
        return None;
    }
    Some(path.file_name()?.to_string_lossy().into_owned())
}

fn analyze(path: &Path, staged: Option<Staged>) -> Option<Item> {
    let file = path.file_name()?.to_string_lossy().into_owned();
    let kind = pkg::kind_of(&file)?;
    let checked = staged.as_ref().map_or(path, |s| s.file.as_path());
    let trust = if pkg::is_trusted(checked) {
        Trust::Signed(pkg::signer_name(checked))
    } else {
        Trust::Unsigned
    };
    let mut item = Item {
        path: path.to_path_buf(),
        kind,
        trust,
        name: pkg::name_from_file(path),
        version: String::new(),
        id: String::new(),
        installed: None,
        location: None,
        running: false,
        uncertain: false,
        same_signer: false,
        relaunch: Vec::new(),
        staged,
    };
    let signed = item.signed();
    let facts = match kind {
        PackageKind::Exe => None,
        PackageKind::Msi => pkg::msi_facts(item.work_path(), signed),
        PackageKind::Msix => pkg::msix_facts(item.work_path()),
    };
    if let Some(facts) = facts {
        if let Some(name) = facts.name {
            item.name = name;
        }
        item.version = facts.version;
        item.id = facts.id;
        item.installed = facts.installed;
        item.location = facts.location;
        item.same_signer = facts.same_signer;
    }
    if let Some(location) = item.location.clone()
        && item.installed.is_some()
    {
        match pkg::running_count(&location, false) {
            Some(count) => item.running = count > 0,
            None => item.uncertain = true,
        }
    }
    Some(item)
}

fn auto_replaceable(item: &Item) -> bool {
    let exe = std::env::current_exe().ok();
    crate::apps::auto_replace_allowed(&crate::apps::AutoReplaceFacts {
        download_version: &item.version,
        installed_version: item.installed.as_deref(),
        uncertain: item.uncertain,
        same_signer: item.same_signer,
        location: item.location.as_deref(),
        host_dir: exe.as_deref().and_then(Path::parent),
    })
}

fn kind_name(kind: PackageKind) -> &'static str {
    match kind {
        PackageKind::Msi => "msi",
        PackageKind::Msix => "msix",
        PackageKind::Exe => "exe",
    }
}

fn do_install(item: &Item) -> Result<Undo, Fail> {
    let updated = item.installed.is_some();
    let target =
        pkg::install_package(item.kind, item.staged.as_ref(), &item.id).map_err(|e| match e {
            InstallError::Cancelled => Fail::Cancelled,
            InstallError::Failed(why) => Fail::Failed(why),
            InstallError::Changed => Fail::Changed,
        })?;
    Ok(Undo {
        kind: item.kind,
        name: item.name.clone(),
        target,
        updated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(kind: PackageKind) -> Facts {
        Facts {
            kind,
            signed: true,
            staged: true,
            installed: false,
            running: false,
            replaces: false,
            auto: true,
        }
    }

    #[test]
    fn each_card_offers_only_what_was_checked() {
        use Choice::*;
        let item = Item {
            path: PathBuf::from("app.msi"),
            kind: PackageKind::Msi,
            trust: Trust::Unsigned,
            name: "App".into(),
            version: "2".into(),
            installed: None,
            id: "app".into(),
            location: None,
            running: false,
            uncertain: false,
            same_signer: false,
            relaunch: Vec::new(),
            staged: None,
        };
        let name = || String::from("App");
        let cases: Vec<(Prompt, &[Choice])> = vec![
            (Prompt::Ask(item.clone()), &[Install]),
            (Prompt::Untrusted(item.clone()), &[Install]),
            (Prompt::Replace(item.clone()), &[Replace]),
            (Prompt::QuitAndUpdate(item.clone()), &[QuitAndUpdate]),
            (Prompt::StillOpen(name()), &[QuitAndUpdate]),
            (Prompt::Unverifiable(item.clone()), &[ShowFile]),
            (Prompt::Several(2), &[ShowFile]),
            (
                Prompt::Failed {
                    name: name(),
                    why: Failure::Remove,
                },
                &[ShowFile],
            ),
            (Prompt::Installer(item), &[OpenInstaller]),
            (
                Prompt::Installed {
                    name: name(),
                    version: "2".into(),
                    previous: None,
                    reopened: false,
                },
                &[Open, Undo, Recycle],
            ),
            (
                Prompt::Installing {
                    name: name(),
                    cancel: true,
                },
                &[Cancel],
            ),
            (
                Prompt::Installing {
                    name: name(),
                    cancel: false,
                },
                &[],
            ),
            (Prompt::Closing(name()), &[]),
            (Prompt::Undoing(name()), &[]),
            (
                Prompt::Undone {
                    name: name(),
                    updated: false,
                },
                &[],
            ),
            (Prompt::Cancelled(name()), &[]),
            (Prompt::Recycling(name()), &[]),
        ];
        for (prompt, offered) in cases {
            assert_eq!(prompt.choices(), offered, "{prompt:?}");
        }
    }

    #[test]
    fn only_a_button_on_an_unverified_package_is_worded_as_such() {
        let item = Item {
            path: PathBuf::from("app.msi"),
            kind: PackageKind::Msi,
            trust: Trust::Unsigned,
            name: "App".into(),
            version: "2".into(),
            installed: None,
            id: "app".into(),
            location: None,
            running: false,
            uncertain: false,
            same_signer: false,
            relaunch: Vec::new(),
            staged: None,
        };
        let untrusted = Prompt::Untrusted(item.clone());
        let unverifiable = Prompt::Unverifiable(item.clone());
        assert!(untrusted.acts_unverified(Choice::Install));
        assert!(unverifiable.acts_unverified(Choice::ShowFile));
        assert!(!Prompt::Ask(item).acts_unverified(Choice::Install));
        assert!(!Prompt::Several(2).acts_unverified(Choice::ShowFile));
        assert!(!untrusted.acts_unverified(Choice::Dismiss));
    }

    #[test]
    fn open_and_undo_are_offered_only_while_an_install_can_be_undone() {
        let recycled = |undoable| Prompt::Recycled {
            name: "App".into(),
            undoable,
        };
        assert_eq!(recycled(true).choices(), [Choice::Open, Choice::Undo]);
        assert_eq!(recycled(false).choices(), []);
        assert_eq!(recycled(false).mark(), Mark::Finished);
        assert_eq!(recycled(true).mark(), Mark::Package);
    }

    #[test]
    fn only_work_that_can_be_stopped_has_buttons() {
        let installing = |cancel| Prompt::Installing {
            name: "App".into(),
            cancel,
        };
        assert!(installing(true).has_buttons());
        assert!(!installing(false).has_buttons());
        assert!(Prompt::Cancelled("App".into()).has_buttons());
        assert_eq!(Prompt::StillOpen("App".into()).mark(), Mark::Problem);
    }

    #[test]
    fn nothing_unchecked_or_unsigned_installs_unasked() {
        let msi = facts(PackageKind::Msi);
        assert_eq!(route(msi), Route::AutoInstall);
        assert_eq!(
            route(Facts {
                signed: false,
                ..msi
            }),
            Route::Untrusted
        );
        assert_eq!(
            route(Facts {
                staged: false,
                signed: false,
                ..msi
            }),
            Route::Unverifiable
        );
        assert_eq!(route(facts(PackageKind::Exe)), Route::Installer);
        assert_eq!(
            route(Facts {
                signed: false,
                staged: false,
                ..facts(PackageKind::Exe)
            }),
            Route::Untrusted
        );
    }

    #[test]
    fn each_refusal_alone_stops_an_unasked_install() {
        let msi = facts(PackageKind::Msi);
        let refusals = [
            (
                Facts {
                    signed: false,
                    ..msi
                },
                Route::Untrusted,
            ),
            (
                Facts {
                    staged: false,
                    ..msi
                },
                Route::Unverifiable,
            ),
            (Facts { auto: false, ..msi }, Route::Ask),
            (facts(PackageKind::Exe), Route::Installer),
            (
                Facts {
                    installed: true,
                    ..msi
                },
                Route::AskReplace,
            ),
            (
                Facts {
                    installed: true,
                    running: true,
                    ..msi
                },
                Route::QuitAndUpdate,
            ),
        ];
        for (refused, expected) in refusals {
            assert_eq!(route(refused), expected, "{expected:?}");
        }
        let replacing = Facts {
            installed: true,
            replaces: true,
            ..msi
        };
        assert_eq!(route(replacing), Route::AutoReplace);
        assert_eq!(
            route(Facts {
                signed: false,
                ..replacing
            }),
            Route::Untrusted
        );
        assert_eq!(
            route(Facts {
                staged: false,
                ..replacing
            }),
            Route::Unverifiable
        );
    }

    #[test]
    fn an_installed_app_is_replaced_unasked_only_when_allowed() {
        let installed = Facts {
            installed: true,
            ..facts(PackageKind::Msix)
        };
        assert_eq!(route(installed), Route::AskReplace);
        assert_eq!(
            route(Facts {
                running: true,
                ..installed
            }),
            Route::QuitAndUpdate
        );
        assert_eq!(
            route(Facts {
                replaces: true,
                running: true,
                ..installed
            }),
            Route::AutoReplace
        );
    }

    #[test]
    fn versions_compare_by_build_then_as_a_whole() {
        assert_eq!(
            replacement("1.2.3.5", "1.2.3.4"),
            Replacement::OtherBuild {
                version: "1.2.3".into(),
                installed: 4,
                download: 5
            }
        );
        assert_eq!(replacement("", "1.0"), Replacement::Unknown);
        assert_eq!(
            replacement("2.0", "1.0"),
            Replacement::Different {
                installed: "1.0".into(),
                download: "2.0".into()
            }
        );
    }

    #[test]
    fn a_setup_program_is_known_by_its_extension() {
        assert!(is_setup_program(Path::new("a/Setup.MSI")));
        assert!(!is_setup_program(Path::new("a/app.msix")));
    }
}
