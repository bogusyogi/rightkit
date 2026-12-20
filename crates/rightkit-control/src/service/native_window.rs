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
    let Finder::Other(find) = t.find;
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

pub fn ax(t: &NativeTarget) -> Result<Value, Box<ServiceError>> {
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
    let visible = info.as_ref().map(|w| w.on_screen).unwrap_or(false);
    let frame = info
        .map(|w| json!({"x": w.bounds.x, "y": w.bounds.y, "width": w.bounds.w, "height": w.bounds.h}))
        .unwrap_or(Value::Null);
    Ok(json!({
        "ok": true,
        "target": t.label,
        "visible": visible,
        "frame": frame,
        "truncated": snap.truncated,
        "tree": node_json(&snap.root),
    }))
}

pub fn screenshot(t: &NativeTarget, scratch: &Path) -> Result<(Vec<u8>, u64), Box<ServiceError>> {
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
