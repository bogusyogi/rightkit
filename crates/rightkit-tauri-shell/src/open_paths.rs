//! File paths the OS hands the app at launch, from a second launch, or (macOS) as `file://` URLs
//! of `RunEvent::Opened`, delivered to the renderer only after the path broker granted them.
//!
//! Mechanism: host's `PendingOpenPaths` (`commands/dialogs.rs`) and its second-instance path
//! filter, with two changes: only existing regular files survive the filter, and the renderer never
//! receives a raw path. A path on the command line (`app.exe C:\docs\a.docx`, `app /tmp/a.md`) is
//! queued until the renderer calls [`rk_shell_open_paths_ready`], which grants every queued file
//! through [`crate::PathBroker::grant_file`] (canonical path, regular file) and returns the granted
//! display paths. After that, later paths (a second launch, a macOS open-file event) are granted and
//! emitted as [`EVENT_OPEN_PATHS`] `{ paths }` to the main webview only.
//!
//! The gate has the same shape as the deep-link queue (`rk_shell_ready` flushes
//! [`crate::deep_link::DeepLinkQueue`]): paths that arrive before the renderer listens wait, in
//! arrival order, and are handed over exactly once. The queue holds at most [`MAX_QUEUED`] paths; the
//! oldest are kept and extra ones dropped. A renderer that reloads and calls ready again receives
//! only paths that arrived since.
//!
//! Only the main webview can say it is ready, and a page load or the window's destruction ends that.
//! Paths taken for a page that is gone, or that could not be sent, go back in the queue. One case
//! remains: the ready call carries no page identity, so a call the old page sent that is handled
//! after the new page started loading counts for the new one. A sent event is not acknowledged.
//!
//! The filter keeps path-shaped arguments only: flags (`-psn_...`, `--background`), URLs (those go
//! through [`crate::open_url`] and deep links), empty or control-character arguments are dropped, a
//! relative path joins the working directory of the process that was given it (the second launch's
//! `cwd`, never the primary's), and what is left must be an existing regular file. The file can still
//! disappear before the grant; the grant step then skips it.
//!
//! The app installs the queue with [`install`] during plugin setup (the shell does this when
//! wired); without it every function here is a quiet no-op and the command answers `unsupported`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager, Webview, Wry};

use crate::broker::PathBroker;
use crate::error::ShellError;
use crate::{Module, ShellState};

/// File paths from launch argv, a second launch or an OS open-file event, once the renderer called
/// [`rk_shell_open_paths_ready`]. Payload `{ "paths": [granted display paths] }`.
pub const EVENT_OPEN_PATHS: &str = "rightkit-shell://open-paths";

/// Most paths held while waiting for the renderer; the oldest are kept, extra ones are dropped.
pub const MAX_QUEUED: usize = 256;
const MAX_PATH_LEN: usize = 32_768;

/// True when `arg` can be a file path argument: not a flag, not a URL, no control characters.
pub fn is_path_arg(arg: &str) -> bool {
    let a = arg.trim();
    !a.is_empty()
        && a.len() <= MAX_PATH_LEN
        && !a.starts_with('-')
        && !a.chars().any(char::is_control)
        && !crate::open_url::is_url(a)
}

/// The path-shaped entries of `args` as absolute candidates, in order and without repeats. The
/// program name is the caller's to skip. A relative entry joins `base` (the working directory of the
/// launch that supplied it); with no absolute `base` a relative entry is dropped, so it can never
/// resolve against an unrelated directory. Nothing is checked on disk here.
pub fn candidate_paths<I, S>(args: I, base: Option<&Path>) -> Vec<PathBuf>
where
    I: IntoIterator<Item = S>,
    S: Into<std::ffi::OsString>,
{
    let base = base.filter(|b| b.is_absolute());
    let mut out: Vec<PathBuf> = Vec::new();
    for arg in args {
        let arg: std::ffi::OsString = arg.into();
        if !is_path_arg(&arg.to_string_lossy()) {
            continue;
        }
        let path = PathBuf::from(arg);
        let path = if path.is_absolute() {
            path
        } else if let Some(base) = base {
            base.join(path)
        } else {
            continue;
        };
        // `base.join("C:rel")` on Windows can still yield a drive-relative path.
        if path.is_absolute() && !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// Keep the entries that are existing regular files (symlinks are followed, directories dropped).
pub fn keep_regular_files(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.into_iter().filter(|p| p.is_file()).collect()
}

/// The existing regular files named by `args` (see [`candidate_paths`]).
pub fn file_paths_from_args<I, S>(args: I, base: Option<&Path>) -> Vec<PathBuf>
where
    I: IntoIterator<Item = S>,
    S: Into<std::ffi::OsString>,
{
    keep_regular_files(candidate_paths(args, base))
}

/// The existing regular files on a forwarded second-launch `argv` (`argv[0]`, the executable, is
/// skipped). A relative path joins that launch's `cwd`; an empty or relative `cwd` drops them.
pub fn file_paths_from_argv(argv: &[String], cwd: &str) -> Vec<PathBuf> {
    let base = (!cwd.is_empty()).then(|| Path::new(cwd));
    file_paths_from_args(argv.iter().skip(1).map(String::as_str), base)
}

/// The existing regular files on this process's own command line.
pub fn file_paths_from_launch() -> Vec<PathBuf> {
    let base = std::env::current_dir().ok();
    file_paths_from_args(std::env::args_os().skip(1), base.as_deref())
}

/// `RunEvent::Opened` URLs split into local files and everything else.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenedUrls {
    /// Local paths of `file://` URLs (not yet checked on disk).
    pub files: Vec<PathBuf>,
    /// The other URLs, as text, for the open-URL hub and deep links.
    pub links: Vec<String>,
}

/// Route OS-opened URLs: a `file:` URL becomes a path for [`deliver_candidates`]; any other scheme
/// stays a link. A `file:` URL that does not name a local path (a remote host, a bad escape) is
/// dropped from both lists: it is neither a file the app can open nor a link it should receive.
pub fn split_opened_urls<'a>(urls: impl IntoIterator<Item = &'a tauri::Url>) -> OpenedUrls {
    let mut out = OpenedUrls::default();
    for url in urls {
        if url.scheme() == "file" {
            if let Ok(path) = url.to_file_path() {
                if !out.files.contains(&path) {
                    out.files.push(path);
                }
            }
        } else {
            out.links.push(url.to_string());
        }
    }
    out
}

#[derive(Default)]
struct Gate {
    paths: Vec<PathBuf>,
    renderer_ready: bool,
    /// Raised when the page that may have said it was ready is gone.
    page: u64,
}

/// Paths queued until the renderer is ready.
#[derive(Default)]
pub struct PendingOpenPaths(Mutex<Gate>);

impl PendingOpenPaths {
    /// Empty queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Seed from this process's own command line (existing regular files only).
    pub fn from_launch() -> Self {
        Self::from_paths(file_paths_from_launch())
    }

    /// Seed with `paths` as already filtered by the caller (bounded to [`MAX_QUEUED`]).
    pub fn from_paths(mut paths: Vec<PathBuf>) -> Self {
        paths.truncate(MAX_QUEUED);
        Self(Mutex::new(Gate {
            paths,
            renderer_ready: false,
            page: 0,
        }))
    }

    fn gate(&self) -> std::sync::MutexGuard<'_, Gate> {
        // The gate is a Vec and a flag: a panic elsewhere cannot leave it half-updated.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The renderer listens: take everything queued, in arrival order, and deliver later paths live.
    pub fn mark_ready_and_drain(&self) -> Vec<PathBuf> {
        let mut gate = self.gate();
        gate.renderer_ready = true;
        std::mem::take(&mut gate.paths)
    }

    /// The renderer that was listening is gone: queue again until the next one is ready.
    pub(crate) fn reset_ready(&self) {
        let mut gate = self.gate();
        gate.renderer_ready = false;
        gate.page = gate.page.wrapping_add(1);
    }

    /// Ready: hand `paths` back to deliver now, behind any that could not be sent earlier. Not
    /// ready: queue them (up to [`MAX_QUEUED`]) and return nothing. The check and the queueing share
    /// one lock, so a path is never both queued and delivered, and never lost between the two.
    pub fn queue_or_take(&self, paths: Vec<PathBuf>) -> Vec<PathBuf> {
        self.queue_or_take_for_page(paths).1
    }

    /// [`PendingOpenPaths::queue_or_take`], with the page the taken paths are for.
    fn queue_or_take_for_page(&self, paths: Vec<PathBuf>) -> (u64, Vec<PathBuf>) {
        let mut gate = self.gate();
        let page = gate.page;
        if !gate.renderer_ready {
            let room = MAX_QUEUED.saturating_sub(gate.paths.len());
            gate.paths.extend(paths.into_iter().take(room));
            return (page, Vec::new());
        }
        if gate.paths.is_empty() {
            return (page, paths);
        }
        let mut out = std::mem::take(&mut gate.paths);
        for path in paths {
            if !out.contains(&path) {
                out.push(path);
            }
        }
        (page, out)
    }

    /// The webview `caller` says it listens. Only the main one counts: it gets the queued paths and
    /// the page they are for. `None` changes nothing.
    pub(crate) fn ready_from(&self, caller: &str, main_label: &str) -> Option<(u64, Vec<PathBuf>)> {
        if caller != main_label {
            return None;
        }
        let mut gate = self.gate();
        gate.renderer_ready = true;
        Some((gate.page, std::mem::take(&mut gate.paths)))
    }

    /// Give `paths`, taken for `page`, to `send`. If that page is gone or `send` answers `false`,
    /// they go back to the front of the queue and the answer is `false`.
    pub(crate) fn hand_over(
        &self,
        page: u64,
        paths: Vec<PathBuf>,
        send: impl FnOnce() -> bool,
    ) -> bool {
        // The lock is not held while sending.
        let sent = !self.page_changed(page) && send();
        if !sent {
            let mut gate = self.gate();
            let mut kept = paths;
            for path in std::mem::take(&mut gate.paths) {
                if !kept.contains(&path) {
                    kept.push(path);
                }
            }
            kept.truncate(MAX_QUEUED);
            gate.paths = kept;
        }
        sent
    }

    fn page_changed(&self, page: u64) -> bool {
        self.gate().page != page
    }

    /// Number of paths waiting for the renderer.
    pub fn pending(&self) -> usize {
        self.gate().paths.len()
    }

    /// True once [`PendingOpenPaths::mark_ready_and_drain`] ran.
    pub fn is_ready(&self) -> bool {
        self.gate().renderer_ready
    }
}

/// Grant each path through the broker and return the granted display paths, in order. A path the
/// broker refuses (it vanished, is not a regular file, cannot be read) is skipped.
pub fn grant_paths(broker: &PathBroker, paths: Vec<PathBuf>) -> Vec<String> {
    let mut granted: Vec<String> = Vec::with_capacity(paths.len());
    for path in paths {
        if let Ok(display) = broker.grant_file(&path) {
            if !granted.contains(&display) {
                granted.push(display);
            }
        }
    }
    granted
}

/// Create the queue, seeded from this process's command line, as managed state. The shell calls
/// this once during plugin setup, before any webview exists.
pub fn install(app: &AppHandle<Wry>) {
    if app.try_state::<PendingOpenPaths>().is_none() {
        app.manage(PendingOpenPaths::from_launch());
    }
}

/// Queue or emit `paths` that are already known to be existing files (see [`PendingOpenPaths`]).
/// Before the renderer is ready they wait; afterwards they are granted and emitted to the main
/// webview at once. Does nothing when the queue is not installed or the app opted out of the broker
/// (nothing could be granted, and a raw path is never sent instead).
pub fn deliver(app: &AppHandle<Wry>, paths: Vec<PathBuf>) {
    if !paths.is_empty() {
        send_live(app, paths);
    }
}

/// Queue `paths`, or grant and emit them with any that are still waiting for a ready renderer.
fn send_live(app: &AppHandle<Wry>, paths: Vec<PathBuf>) {
    let (Some(pending), Some(state)) = (
        app.try_state::<PendingOpenPaths>(),
        app.try_state::<ShellState>(),
    ) else {
        return;
    };
    if !state.modules.contains(Module::Broker) {
        return;
    }
    let (page, now) = pending.queue_or_take_for_page(paths);
    let granted = grant_paths(&state.broker, now.clone());
    if granted.is_empty() {
        return;
    }
    let sent = pending.hand_over(page, now, || {
        app.emit_to(
            state.main_label.as_str(),
            EVENT_OPEN_PATHS,
            json!({ "paths": granted }),
        )
        .is_ok()
    });
    // A new page may have said it was ready before these went back in the queue.
    if !sent && pending.page_changed(page) {
        send_live(app, Vec::new());
    }
}

/// [`deliver`] for paths from a source that did not check them (macOS open-file events): only
/// existing regular files go on.
pub fn deliver_candidates(app: &AppHandle<Wry>, paths: Vec<PathBuf>) {
    deliver(app, keep_regular_files(paths));
}

/// Deliver the file paths on a forwarded second launch's `argv`. The shell calls this for every
/// second launch, including when the app replaces the default behaviour with `on_second_instance`.
pub fn deliver_argv(app: &AppHandle<Wry>, argv: &[String], cwd: &str) {
    deliver(app, file_paths_from_argv(argv, cwd));
}

/// The renderer listens for [`EVENT_OPEN_PATHS`]: hand over the files that arrived first, already
/// granted, and switch to live delivery. Answers the granted display paths (use them with the
/// `rk_shell_path_*` commands); a file that vanished since launch is skipped. Only an app webview
/// may call it ([`crate::caller_gate`]), and only the main one counts: any other gets an empty list
/// and changes nothing. The grants run off the UI thread.
#[tauri::command]
pub async fn rk_shell_open_paths_ready(
    webview: Webview<Wry>,
    app: AppHandle<Wry>,
) -> Result<Vec<String>, ShellError> {
    crate::commands::guard_command(&webview, "rk_shell_open_paths_ready")?;
    crate::caller_gate::require_app_caller(&webview)?;
    let state = app
        .try_state::<ShellState>()
        .ok_or_else(|| ShellError::Unsupported("the shell is not installed".into()))?;
    crate::commands::require(&state, Module::Broker)?;
    let pending = app
        .try_state::<PendingOpenPaths>()
        .ok_or_else(|| ShellError::Unsupported("open paths are not installed".into()))?;
    let Some((page, queued)) = pending.ready_from(webview.label(), &state.main_label) else {
        return Ok(Vec::new());
    };
    let handle = app.clone();
    let paths = queued.clone();
    let granted = tauri::async_runtime::spawn_blocking(move || {
        grant_paths(&handle.state::<ShellState>().broker, paths)
    })
    .await;
    match granted {
        Ok(granted) => {
            if pending.hand_over(page, queued, || true) {
                Ok(granted)
            } else {
                // The page that asked is gone; a newer one may already be ready.
                send_live(&app, Vec::new());
                Ok(Vec::new())
            }
        }
        Err(e) => {
            pending.hand_over(page, queued, || false);
            Err(ShellError::Other(e.to_string()))
        }
    }
}

type DropFilter = Arc<dyn Fn(&Path) -> bool + Send + Sync>;
type DropErrorSink = Arc<dyn Fn(&str) + Send + Sync>;

/// How the host takes files dropped on its window ([`crate::ShellBuilder::file_drop`]). With a
/// policy, only the main window accepts drops, only paths the filter accepts that are existing
/// regular files are granted, and the main webview receives `event` with a [`DropPayload`].
/// It replaces the shell's default handling ([`crate::EVENT_DROP`]).
#[derive(Clone)]
pub struct DropPolicy {
    event: String,
    accept: DropFilter,
    on_error: Option<DropErrorSink>,
}

impl DropPolicy {
    /// Deliver drops as `event`, accepting every file.
    pub fn new(event: &str) -> Self {
        Self {
            event: event.into(),
            accept: Arc::new(|_| true),
            on_error: None,
        }
    }

    /// Grant only the dropped paths `accept` answers `true` for. It sees the path as dropped.
    pub fn accepting(mut self, accept: impl Fn(&Path) -> bool + Send + Sync + 'static) -> Self {
        self.accept = Arc::new(accept);
        self
    }

    /// Called when the event cannot be sent to the webview.
    pub fn on_error(mut self, sink: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.on_error = Some(Arc::new(sink));
        self
    }
}

/// Where a drop landed, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct DropPosition {
    pub x: f64,
    pub y: f64,
}

/// What the webview receives: granted display paths, in drop order and without repeats.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DropPayload {
    pub paths: Vec<String>,
    pub position: DropPosition,
}

/// Filter and grant `paths`, and turn the physical position into a logical one. A scale factor that
/// is not a positive finite number counts as 1.
pub fn drop_payload(
    broker: &PathBroker,
    policy: &DropPolicy,
    paths: &[PathBuf],
    (x, y): (f64, f64),
    scale_factor: f64,
) -> DropPayload {
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    DropPayload {
        paths: grant_paths(
            broker,
            paths
                .iter()
                .filter(|path| (policy.accept)(path))
                .cloned()
                .collect(),
        ),
        position: DropPosition {
            x: x / scale,
            y: y / scale,
        },
    }
}

/// One drop under a [`DropPolicy`]. Nothing is granted for a window other than the main one, or when
/// the app opted out of the broker.
pub(crate) fn deliver_drop(
    app: &AppHandle<Wry>,
    state: &ShellState,
    policy: &DropPolicy,
    label: &str,
    paths: &[PathBuf],
    position: (f64, f64),
) {
    if label != state.main_label || !state.modules.contains(Module::Broker) {
        return;
    }
    let scale = app
        .get_webview_window(label)
        .and_then(|w| w.scale_factor().ok())
        .unwrap_or(1.0);
    let payload = drop_payload(&state.broker, policy, paths, position, scale);
    let target = tauri::EventTarget::webview_window(label);
    if let Err(error) = app.emit_to(target, &policy.event, payload) {
        if let Some(sink) = &policy.on_error {
            sink(&error.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use crate::broker::PathBroker;

    fn touch(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, b"x").unwrap();
        path
    }

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| (*s).to_owned()).collect()
    }

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn path_args_exclude_flags_urls_and_junk() {
        for ok in [
            "a.md",
            "a b.txt",
            "rel/c.txt",
            "/tmp/a.md",
            r"C:\docs\b.docx",
        ] {
            assert!(is_path_arg(ok), "{ok:?}");
        }
        for bad in [
            "-psn_0_12345",
            "--background",
            "-x",
            "",
            "   ",
            "bad\0path",
            "line\nbreak",
            "https://example.com/x",
            "myapp://open/1",
            "mailto:a@b.c",
        ] {
            assert!(!is_path_arg(bad), "{bad:?}");
        }
    }

    #[test]
    fn candidates_join_relative_paths_to_the_base_and_never_to_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let abs = base.join("abs.md");
        let args = [
            "--flag".to_owned(),
            "doc.md".to_owned(),
            abs.to_string_lossy().into_owned(),
            "https://example.com/".to_owned(),
            "doc.md".to_owned(),
        ];
        // Relative joins the base; a repeat is dropped; flags and URLs are gone.
        assert_eq!(
            candidate_paths(args.iter().map(String::as_str), Some(base)),
            [base.join("doc.md"), abs.clone()]
        );
        // No usable base: a relative path is dropped rather than resolved against some other directory.
        assert_eq!(
            candidate_paths(args.iter().map(String::as_str), None),
            std::slice::from_ref(&abs)
        );
        assert_eq!(
            candidate_paths(
                args.iter().map(String::as_str),
                Some(Path::new("relative/base"))
            ),
            [abs]
        );
    }

    #[test]
    fn argv_skips_the_program_and_keeps_only_existing_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap().to_owned();
        let here = touch(dir.path(), "here.md");
        let absolute = touch(dir.path(), "absolute.md");
        std::fs::create_dir(dir.path().join("folder")).unwrap();
        let argv = argv(&[
            // argv[0] is the executable, even when it exists and looks like a file.
            absolute.to_str().unwrap(),
            "--background",
            "here.md",
            "missing.md",
            "folder",
            absolute.to_str().unwrap(),
            "mailto:a@b.c",
        ]);
        assert_eq!(
            file_paths_from_argv(&argv, &cwd),
            [dir.path().join("here.md"), absolute.clone()]
        );
        assert!(here.is_file());
        // The second launch's cwd decides relative paths; without one they are dropped.
        assert_eq!(
            file_paths_from_argv(&argv, ""),
            std::slice::from_ref(&absolute)
        );
        assert_eq!(file_paths_from_argv(&argv, "not/absolute"), [absolute]);
    }

    #[test]
    fn paths_wait_for_the_renderer_then_deliver_live() {
        let q = PendingOpenPaths::from_paths(vec![p("/launch/one.md")]);
        assert_eq!(q.pending(), 1);
        assert!(!q.is_ready());
        // Not ready: queued behind the launch path, nothing delivered now.
        assert!(q
            .queue_or_take(vec![p("/two.md"), p("/three.md")])
            .is_empty());
        assert_eq!(q.pending(), 3);
        // Ready: everything, in arrival order, exactly once.
        assert_eq!(
            q.mark_ready_and_drain(),
            [p("/launch/one.md"), p("/two.md"), p("/three.md")]
        );
        assert!(q.is_ready());
        assert_eq!(q.pending(), 0);
        assert!(q.mark_ready_and_drain().is_empty());
        // After ready: handed straight back, never queued.
        assert_eq!(q.queue_or_take(vec![p("/four.md")]), [p("/four.md")]);
        assert_eq!(q.pending(), 0);
    }

    #[test]
    fn ready_from_another_webview_is_ignored() {
        let q = PendingOpenPaths::from_paths(vec![p("/one.md")]);
        assert!(q.ready_from("settings", "main").is_none());
        assert!(!q.is_ready());
        assert_eq!(q.pending(), 1);
        let (_, taken) = q.ready_from("main", "main").expect("main");
        assert_eq!(taken, [p("/one.md")]);
    }

    #[test]
    fn ready_before_a_reload_does_not_count_after_it() {
        let q = PendingOpenPaths::from_paths(vec![p("/one.md")]);
        let (page, taken) = q.ready_from("main", "main").expect("main");
        q.reset_ready();
        let mut called = false;
        assert!(!q.hand_over(page, taken, || {
            called = true;
            true
        }));
        assert!(!called, "sent to a page that is gone");
        assert!(q.queue_or_take(vec![p("/two.md")]).is_empty());
        let (_, again) = q.ready_from("main", "main").expect("main");
        assert_eq!(again, [p("/one.md"), p("/two.md")]);
    }

    #[test]
    fn a_failed_send_keeps_the_paths_in_order_without_repeats() {
        let q = PendingOpenPaths::from_paths(vec![p("/one.md"), p("/two.md")]);
        let (page, taken) = q.ready_from("main", "main").expect("main");
        assert!(!q.hand_over(page, taken, || false));
        assert_eq!(
            q.queue_or_take(vec![p("/two.md"), p("/three.md")]),
            [p("/one.md"), p("/two.md"), p("/three.md")]
        );
        assert_eq!(q.pending(), 0);
    }

    #[test]
    fn the_queue_is_bounded_and_keeps_the_oldest() {
        let q = PendingOpenPaths::new();
        let many: Vec<PathBuf> = (0..MAX_QUEUED + 50).map(|i| p(&format!("/f{i}"))).collect();
        assert!(q.queue_or_take(many).is_empty());
        assert_eq!(q.pending(), MAX_QUEUED);
        assert!(q.queue_or_take(vec![p("/extra")]).is_empty());
        assert_eq!(q.pending(), MAX_QUEUED);
        let first = q.mark_ready_and_drain();
        assert_eq!(first.len(), MAX_QUEUED);
        assert_eq!(first[0], p("/f0"));
        assert_eq!(first[MAX_QUEUED - 1], p(&format!("/f{}", MAX_QUEUED - 1)));
        let seeded = PendingOpenPaths::from_paths(
            (0..MAX_QUEUED + 5).map(|i| p(&format!("/s{i}"))).collect(),
        );
        assert_eq!(seeded.pending(), MAX_QUEUED);
    }

    #[test]
    fn every_path_is_delivered_exactly_once_whenever_ready_arrives() {
        for round in 0..20 {
            let q = Arc::new(PendingOpenPaths::new());
            let senders: Vec<_> = (0..4)
                .map(|t| {
                    let q = Arc::clone(&q);
                    std::thread::spawn(move || {
                        let mut live = Vec::new();
                        for i in 0..25 {
                            live.extend(q.queue_or_take(vec![p(&format!("/t{t}-{i}"))]));
                        }
                        live
                    })
                })
                .collect();
            let drained = if round % 2 == 0 {
                std::thread::yield_now();
                q.mark_ready_and_drain()
            } else {
                q.mark_ready_and_drain()
            };
            let mut seen = drained;
            for sender in senders {
                seen.extend(sender.join().unwrap());
            }
            seen.sort();
            let mut expected: Vec<PathBuf> = (0..4)
                .flat_map(|t| (0..25).map(move |i| p(&format!("/t{t}-{i}"))))
                .collect();
            expected.sort();
            assert_eq!(
                seen, expected,
                "round {round}: a path was lost or delivered twice"
            );
        }
    }

    #[test]
    fn the_renderer_only_receives_broker_granted_paths() {
        let dir = tempfile::tempdir().unwrap();
        let real = touch(dir.path(), "real.md");
        let other = touch(dir.path(), "other.md");
        let broker = PathBroker::new();
        let granted = grant_paths(
            &broker,
            vec![
                real.clone(),
                dir.path().join("vanished.md"),
                dir.path().to_path_buf(),
                real.clone(),
            ],
        );
        // The vanished file, the directory and the repeat are skipped.
        assert_eq!(granted.len(), 1);
        // The renderer-visible string is a real grant ...
        assert!(broker.require_file(&granted[0]).is_ok());
        // ... and a file nobody granted stays denied.
        assert!(broker.require_file(other.to_str().unwrap()).is_err());
    }

    #[test]
    fn opened_urls_split_into_documents_and_links() {
        let dir = tempfile::tempdir().unwrap();
        let doc = touch(dir.path(), "doc.md");
        let file_url = tauri::Url::from_file_path(&doc).unwrap();
        let https = tauri::Url::parse("https://example.com/a").unwrap();
        let custom = tauri::Url::parse("myapp://open/1").unwrap();
        let opened = split_opened_urls([&file_url, &https, &file_url, &custom]);
        assert_eq!(opened.files, [doc]);
        assert_eq!(opened.links, ["https://example.com/a", "myapp://open/1"]);
    }

    // A `file:` URL with a remote host is a UNC path on Windows and nothing a Mac or Linux can open.
    #[cfg(not(windows))]
    #[test]
    fn a_remote_file_url_is_neither_a_document_nor_a_link() {
        let remote = tauri::Url::parse("file://fileserver/share/doc.md").unwrap();
        let opened = split_opened_urls([&remote]);
        assert!(opened.files.is_empty());
        assert!(opened.links.is_empty());
    }
}

#[cfg(test)]
mod drop_grant_tests {
    use super::*;

    #[test]
    fn a_drop_grants_only_accepted_existing_files() {
        let dir = tempfile::tempdir().expect("folder");
        let good = dir.path().join("a.md");
        let refused = dir.path().join("b.key");
        let missing = dir.path().join("gone.md");
        let folder = dir.path().join("sub.md");
        std::fs::write(&good, "a").expect("write");
        std::fs::write(&refused, "b").expect("write");
        std::fs::create_dir(&folder).expect("folder");

        let broker = PathBroker::with_app_name("Example");
        let policy =
            DropPolicy::new("drop").accepting(|p| p.extension().is_some_and(|e| e == "md"));
        let payload = drop_payload(
            &broker,
            &policy,
            &[refused.clone(), good.clone(), good.clone(), missing, folder],
            (100.0, 50.0),
            2.0,
        );

        assert_eq!(payload.paths.len(), 1);
        assert!(broker.require_file(&payload.paths[0]).is_ok());
        assert!(broker.require_file(&refused.to_string_lossy()).is_err());
        assert_eq!(payload.position, DropPosition { x: 50.0, y: 25.0 });
    }

    #[test]
    fn a_bad_scale_factor_counts_as_one() {
        let broker = PathBroker::with_app_name("Example");
        let policy = DropPolicy::new("drop");
        for scale in [0.0, -2.0, f64::NAN, f64::INFINITY] {
            let payload = drop_payload(&broker, &policy, &[], (3.0, 4.0), scale);
            assert_eq!(payload.position, DropPosition { x: 3.0, y: 4.0 });
        }
    }
}
