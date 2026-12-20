use rightkit_automation::{native, Limits, Node, Policy, Target, WindowInfo};
#[cfg(target_os = "macos")]
use rightkit_automation::{AppInfo, Automation, NativePlatform};
use rightkit_daemon::ServiceError;
use serde_json::{json, Value};
use std::path::Path;

#[derive(Clone, Copy)]
pub enum Finder {
    #[cfg(windows)]
    Own(fn() -> Option<isize>),
    Other(fn() -> Option<(u32, isize)>),
    /// A child process of the same signed app that reads its own offscreen, read-only view
    /// (`Control::native_child_window`). Only the owner door's `ax` and `screenshot` reach it.
    #[cfg(target_os = "macos")]
    Child(ChildReaders),
}

/// The finder and the two readers the child process registered. The readers are called with
/// the pinned `(pid, CGWindowID)`, only after the window was proven to be the child's own and
/// only in a hidden owner session.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy)]
pub struct ChildReaders {
    pub find: fn() -> Option<(u32, isize)>,
    pub read_ax: fn(u32, u32) -> Option<Value>,
    pub read_png: fn(u32, u32) -> Option<Vec<u8>>,
}

#[derive(Clone, Copy)]
pub struct NativeTarget {
    pub label: &'static str,
    pub find: Finder,
}

// Boxed: ServiceError is large (clippy result_large_err).
fn failed(message: impl Into<String>) -> Box<ServiceError> {
    Box::new(ServiceError::new("control_error", message))
}

fn not_found(t: &NativeTarget) -> Box<ServiceError> {
    Box::new(ServiceError::retryable(
        "window_not_found",
        format!("native window '{}' not found", t.label),
    ))
}

pub fn lookup<'a>(
    targets: &'a [NativeTarget],
    label: &str,
) -> Result<&'a NativeTarget, Box<ServiceError>> {
    targets.iter().find(|t| t.label == label).ok_or_else(|| {
        Box::new(ServiceError::new(
            "no_such_target",
            format!("no native window '{label}'"),
        ))
    })
}

fn node_json(n: &Node) -> Value {
    let mut v = json!({
        "id": n.id,
        "role": n.role,
        "nativeRole": n.native_role,
        "name": n.name,
        "description": n.description,
        "identifier": n.identifier,
        "enabled": n.enabled,
        "secure": n.secure,
        "caps": n.caps,
        "children": n.children.iter().map(node_json).collect::<Vec<_>>(),
    });
    if !n.secure {
        v["value"] = json!(n.value);
    }
    if let Some(f) = &n.frame {
        v["frame"] = json!({"x": f.x, "y": f.y, "width": f.w, "height": f.h});
    }
    v
}

pub(super) struct Opened {
    pub(super) automation: rightkit_automation::Automation<rightkit_automation::NativePlatform>,
    pub(super) target: Target,
    pub(super) window: u64,
    pub(super) pid: i32,
    /// The application as it was when the window was first proven to be its own.
    #[cfg(target_os = "macos")]
    app: AppInfo,
}

/// The `(pid, window)` the application's finder names now.
#[cfg(windows)]
fn locate(t: &NativeTarget) -> Result<(i32, u64), Box<ServiceError>> {
    let (pid, hwnd) = match t.find {
        Finder::Own(find) => (
            std::process::id() as i32,
            find().ok_or_else(|| not_found(t))?,
        ),
        Finder::Other(find) => {
            let (pid, hwnd) = find().ok_or_else(|| not_found(t))?;
            (pid as i32, hwnd)
        }
    };
    Ok((pid, hwnd as u64))
}

/// The `(pid, window)` the application's finder names now. macOS accepts only a positive
/// process id and a positive `CGWindowID`; anything else is refused, never coerced.
#[cfg(target_os = "macos")]
fn locate(t: &NativeTarget) -> Result<(i32, u64), Box<ServiceError>> {
    let find = match t.find {
        Finder::Other(find) => find,
        Finder::Child(readers) => readers.find,
    };
    let (pid, window) = find().ok_or_else(|| not_found(t))?;
    let pid = i32::try_from(pid)
        .ok()
        .filter(|pid| *pid > 0)
        .ok_or_else(|| {
            failed(format!(
                "native window '{}': the finder named an invalid process id",
                t.label
            ))
        })?;
    let window = u32::try_from(window)
        .ok()
        .filter(|window| *window > 0)
        .ok_or_else(|| {
            failed(format!(
                "native window '{}': the finder named an invalid window id",
                t.label
            ))
        })?;
    Ok((pid, u64::from(window)))
}

/// Proves that the running application with `pid` is the one looked up, that it can be told
/// apart from a later process with the same id (bundle path, bundle identity and start
/// time), and that exactly one window has `window` and is owned by that process. The
/// application is looked up by process id, not listed, so an accessory application
/// (activation policy 1), which `apps()` leaves out, is found too. It must have a real
/// bundle identifier; the localized-name fallback of `Platform::app` is not accepted.
#[cfg(target_os = "macos")]
fn prove(
    automation: &Automation<NativePlatform>,
    pid: i32,
    window: u64,
) -> Result<(AppInfo, WindowInfo), Box<ServiceError>> {
    let app = automation.platform().bundle_app(pid).ok_or_else(|| {
        failed("this process is not a running application with a bundle identifier")
    })?;
    if app.pid != pid {
        return Err(failed("the lookup returned a different process"));
    }
    if app.app_id.is_empty()
        || app.started.is_none_or(|started| started == 0)
        || app.path.as_deref().is_none_or(str::is_empty)
    {
        return Err(failed(
            "the application has no bundle path, identity or start time to pin the window to",
        ));
    }
    let mut windows = automation
        .windows(false)
        .into_iter()
        .filter(|w| w.window_id == window);
    let info = windows.next().ok_or_else(|| {
        Box::new(ServiceError::retryable(
            "window_not_found",
            "the window is not in the window list",
        ))
    })?;
    if windows.next().is_some() {
        return Err(failed("the window id names more than one window"));
    }
    if info.pid != pid {
        return Err(failed(
            "the window is not owned by the process the finder named",
        ));
    }
    Ok((app, info))
}

pub(super) fn open(t: &NativeTarget) -> Result<Opened, Box<ServiceError>> {
    let (pid, window) = locate(t)?;
    let automation = native(Policy::new(Vec::<String>::new()));
    #[cfg(windows)]
    let app = automation
        .apps()
        .into_iter()
        .find(|a| a.pid == pid)
        .ok_or_else(|| failed("this process is not visible to the accessibility backend"))?;
    #[cfg(target_os = "macos")]
    let (app, _) = prove(&automation, pid, window)?;
    automation.policy().allow(&app.app_id);
    Ok(Opened {
        automation,
        target: Target::window(pid, window),
        window,
        pid,
        #[cfg(target_os = "macos")]
        app,
    })
}

impl Opened {
    /// The window's current entry in the window list. Windows reads it as it always has.
    #[cfg(windows)]
    fn finish(&self, _: &NativeTarget) -> Result<Option<WindowInfo>, Box<ServiceError>> {
        Ok(self
            .automation
            .windows(false)
            .into_iter()
            .find(|w| w.window_id == self.window))
    }

    /// Asks the finder again after the reads and proves the same application still owns the
    /// same window, so a swapped window or a reused process id yields an error, not evidence.
    #[cfg(target_os = "macos")]
    fn finish(&self, t: &NativeTarget) -> Result<Option<WindowInfo>, Box<ServiceError>> {
        let changed = || failed("the native window changed while it was read; nothing returned");
        let (pid, window) = locate(t)?;
        if pid != self.pid || window != self.window {
            return Err(changed());
        }
        let (app, info) = prove(&self.automation, pid, window)?;
        if app.app_id != self.app.app_id
            || app.started != self.app.started
            || app.path != self.app.path
        {
            return Err(changed());
        }
        Ok(Some(info))
    }
}

/// The reply of `ax`: visibility and frame come from the window list entry, never from the
/// application's own report.
fn ax_reply(t: &NativeTarget, info: Option<WindowInfo>, truncated: bool, tree: Value) -> Value {
    let visible = info.as_ref().map(|w| w.on_screen).unwrap_or(false);
    let frame = info
        .map(|w| json!({"x": w.bounds.x, "y": w.bounds.y, "width": w.bounds.w, "height": w.bounds.h}))
        .unwrap_or(Value::Null);
    json!({
        "ok": true,
        "target": t.label,
        "visible": visible,
        "frame": frame,
        "truncated": truncated,
        "tree": tree,
    })
}

#[cfg(target_os = "macos")]
const CHILD_MAX_DEPTH: usize = 40;
#[cfg(target_os = "macos")]
const CHILD_MAX_NODES: usize = 6000;
#[cfg(target_os = "macos")]
const CHILD_MAX_TEXT: usize = 4096;
#[cfg(target_os = "macos")]
const CHILD_MAX_TOTAL_TEXT: usize = 4 * 1024 * 1024;
#[cfg(target_os = "macos")]
const CHILD_MAX_CAPS: usize = 16;
#[cfg(target_os = "macos")]
const CHILD_MAX_PNG: usize = 8 * 1024 * 1024;
#[cfg(target_os = "macos")]
const NODE_KEYS: [&str; 12] = [
    "id",
    "role",
    "nativeRole",
    "name",
    "description",
    "identifier",
    "enabled",
    "secure",
    "caps",
    "children",
    "value",
    "frame",
];

/// What a child's tree has used so far.
#[cfg(target_os = "macos")]
#[derive(Default)]
struct Budget {
    nodes: usize,
    text: usize,
}

#[cfg(target_os = "macos")]
impl Budget {
    fn spend(&mut self, s: &str) -> Result<(), &'static str> {
        self.text += s.len();
        if s.len() > CHILD_MAX_TEXT || self.text > CHILD_MAX_TOTAL_TEXT {
            return Err("a text field is too large");
        }
        Ok(())
    }
}

/// A string, or null where the schema allows an absent value.
#[cfg(target_os = "macos")]
fn check_text(v: Option<&Value>, budget: &mut Budget, required: bool) -> Result<(), &'static str> {
    match v {
        Some(Value::String(s)) if !required || !s.is_empty() => budget.spend(s),
        Some(Value::Null) if !required => Ok(()),
        _ => Err("a text field is malformed"),
    }
}

/// Checks one node of a child's tree against the `node_json` schema. A secure node, an
/// editable node (`set_value` or `insert_text`), an unknown field (such as `truncated`), a
/// wrong type, or a tree beyond the same bounds `ax` reads with is refused. The reason is a
/// fixed string: nothing the child sent is repeated.
#[cfg(target_os = "macos")]
fn check_node(v: &Value, depth: usize, budget: &mut Budget) -> Result<(), &'static str> {
    if depth > CHILD_MAX_DEPTH {
        return Err("the tree is too deep");
    }
    budget.nodes += 1;
    if budget.nodes > CHILD_MAX_NODES {
        return Err("the tree has too many nodes");
    }
    let node = v.as_object().ok_or("a node is not an object")?;
    if node.keys().any(|k| !NODE_KEYS.contains(&k.as_str())) {
        return Err("a node has an unknown field");
    }
    check_text(node.get("id"), budget, true)?;
    check_text(node.get("role"), budget, true)?;
    check_text(node.get("nativeRole"), budget, true)?;
    check_text(node.get("name"), budget, false)?;
    check_text(node.get("description"), budget, false)?;
    check_text(node.get("identifier"), budget, false)?;
    if let Some(value) = node.get("value") {
        check_text(Some(value), budget, false)?;
    }
    match node.get("secure") {
        Some(Value::Bool(false)) => {}
        Some(Value::Bool(true)) => return Err("a node is secure"),
        _ => return Err("a node has no secure flag"),
    }
    if !matches!(node.get("enabled"), Some(Value::Bool(_) | Value::Null)) {
        return Err("a node has no enabled flag");
    }
    let caps = node
        .get("caps")
        .and_then(Value::as_array)
        .ok_or("a node has no caps list")?;
    if caps.len() > CHILD_MAX_CAPS {
        return Err("a node has too many caps");
    }
    for cap in caps {
        match cap.as_str() {
            Some("set_value" | "insert_text") => return Err("a node is editable"),
            Some(cap) if cap.len() <= 64 => {}
            _ => return Err("a cap is malformed"),
        }
    }
    if let Some(frame) = node.get("frame") {
        let frame = frame.as_object().ok_or("a frame is malformed")?;
        let numbers = ["x", "y", "width", "height"]
            .iter()
            .all(|k| frame.get(*k).is_some_and(Value::is_number));
        if frame.len() != 4 || !numbers {
            return Err("a frame is malformed");
        }
    }
    let children = node
        .get("children")
        .and_then(Value::as_array)
        .ok_or("a node has no children list")?;
    for child in children {
        check_node(child, depth + 1, budget)?;
    }
    Ok(())
}

/// A PNG that is whole: signature, an `IHDR` first chunk, an `IEND` last chunk, and at most
/// eight MiB.
#[cfg(target_os = "macos")]
fn check_png(png: &[u8]) -> Result<(), &'static str> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    const IEND: &[u8] = b"\0\0\0\0IEND\xaeB`\x82";
    if png.len() > CHILD_MAX_PNG {
        return Err("the image is too large");
    }
    // Signature (8), a 13-byte IHDR chunk (25), then at least the closing IEND chunk (12).
    if png.len() < 8 + 25 + IEND.len()
        || !png.starts_with(SIGNATURE)
        || png[12..16] != *b"IHDR"
        || !png.ends_with(IEND)
    {
        return Err("the image is not a whole PNG");
    }
    Ok(())
}

/// Proves the child's own window, then calls `read` with the pinned pid and window id.
/// Refuses unless the owner session is hidden, so a visible run never reads the child's
/// view. A reader that returns nothing or panics yields an error, never a partial result.
#[cfg(target_os = "macos")]
fn child_read<T>(
    t: &NativeTarget,
    read: impl FnOnce(u32, u32) -> Option<T> + std::panic::UnwindSafe,
) -> Result<(Opened, T), Box<ServiceError>> {
    if !super::session::current().is_some_and(|s| s.hidden) {
        return Err(failed(
            "a child window can be read only in a hidden owner session",
        ));
    }
    let o = open(t)?;
    let (Ok(pid), Ok(window)) = (u32::try_from(o.pid), u32::try_from(o.window)) else {
        return Err(failed("the process or window id is not positive"));
    };
    let read = std::panic::catch_unwind(move || read(pid, window))
        .ok()
        .flatten()
        .ok_or_else(|| failed("the application could not read its own view; nothing returned"))?;
    Ok((o, read))
}

#[cfg(target_os = "macos")]
fn child_ax(t: &NativeTarget, readers: ChildReaders) -> Result<Value, Box<ServiceError>> {
    let (o, tree) = child_read(t, readers.read_ax)?;
    check_node(&tree, 1, &mut Budget::default())
        .map_err(|why| failed(format!("the application's tree was refused: {why}")))?;
    let info = o.finish(t)?;
    Ok(ax_reply(t, info, false, tree))
}

#[cfg(target_os = "macos")]
fn child_screenshot(
    t: &NativeTarget,
    readers: ChildReaders,
) -> Result<(Vec<u8>, u64), Box<ServiceError>> {
    let (o, png) = child_read(t, readers.read_png)?;
    check_png(&png).map_err(|why| failed(format!("the application's image was refused: {why}")))?;
    o.finish(t)?;
    // Nothing is masked: the child renders only its own non-sensitive view.
    Ok((png, 0))
}

pub fn ax(t: &NativeTarget) -> Result<Value, Box<ServiceError>> {
    #[cfg(target_os = "macos")]
    {
        if let Finder::Child(readers) = t.find {
            return child_ax(t, readers);
        }
    }
    let o = open(t)?;
    let limits = Limits {
        max_depth: 40,
        max_nodes: 6000,
    };
    // macOS reads passively: no wake, no AXManualAccessibility, nothing changed in the app.
    #[cfg(target_os = "macos")]
    let snap = o.automation.snapshot_passive(o.target.clone(), limits);
    #[cfg(windows)]
    let snap = o.automation.snapshot(o.target.clone(), limits);
    let snap = snap.map_err(|e| failed(e.to_string()))?;
    let info = o.finish(t)?;
    Ok(ax_reply(t, info, snap.truncated, node_json(&snap.root)))
}

pub fn screenshot(t: &NativeTarget, scratch: &Path) -> Result<(Vec<u8>, u64), Box<ServiceError>> {
    #[cfg(target_os = "macos")]
    {
        if let Finder::Child(readers) = t.find {
            return child_screenshot(t, readers);
        }
    }
    let o = open(t)?;
    #[cfg(target_os = "macos")]
    let report = o.automation.screenshot_report_passive(&o.target, scratch);
    #[cfg(windows)]
    let report = o.automation.screenshot_report(&o.target, scratch);
    let report = report.map_err(|e| {
        let _ = std::fs::remove_file(scratch);
        failed(e.to_string())
    })?;
    let bytes = std::fs::read(scratch).map_err(|e| failed(e.to_string()));
    let _ = std::fs::remove_file(scratch);
    #[cfg(target_os = "macos")]
    {
        if report.window_id != o.window {
            return Err(failed("the capture is not of the window that was named"));
        }
        o.finish(t)?;
    }
    Ok((bytes?, report.masked as u64))
}
