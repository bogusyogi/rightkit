use rightkit_automation::{native, Limits, Node, Policy, Target};
use rightkit_daemon::ServiceError;
use serde_json::{json, Value};
use std::path::Path;

#[derive(Clone, Copy)]
pub enum Finder {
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
}

pub(super) fn open(t: &NativeTarget) -> Result<Opened, Box<ServiceError>> {
    let not_found = || {
        Box::new(ServiceError::retryable(
            "window_not_found",
            format!("native window '{}' not found", t.label),
        ))
    };
    let (pid, hwnd) = match t.find {
        Finder::Own(find) => (std::process::id() as i32, find().ok_or_else(not_found)?),
        Finder::Other(find) => {
            let (pid, hwnd) = find().ok_or_else(not_found)?;
            (pid as i32, hwnd)
        }
    };
    let automation = native(Policy::new(Vec::<String>::new()));
    let app = automation
        .apps()
        .into_iter()
        .find(|a| a.pid == pid)
        .ok_or_else(|| failed("this process is not visible to the accessibility backend"))?;
    automation.policy().allow(&app.app_id);
    let window = hwnd as u64;
    Ok(Opened {
        automation,
        target: Target::window(pid, window),
        window,
        pid,
    })
}

pub fn ax(t: &NativeTarget) -> Result<Value, Box<ServiceError>> {
    let o = open(t)?;
    let snap = o
        .automation
        .snapshot(
            o.target.clone(),
            Limits {
                max_depth: 40,
                max_nodes: 6000,
            },
        )
        .map_err(|e| failed(e.to_string()))?;
    let info = o
        .automation
        .windows(false)
        .into_iter()
        .find(|w| w.window_id == o.window);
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
    let report = o
        .automation
        .screenshot_report(&o.target, scratch)
        .map_err(|e| {
            let _ = std::fs::remove_file(scratch);
            failed(e.to_string())
        })?;
    let bytes = std::fs::read(scratch).map_err(|e| failed(e.to_string()));
    let _ = std::fs::remove_file(scratch);
    Ok((bytes?, report.masked as u64))
}
