//! `screen.observe` and `screen.act`: a remote caller sees and drives the windows of any app on
//! this computer except the blocked ones, through RightKit's `rightkit-automation` (macOS Accessibility, Windows
//! UI Automation). the host app does no capture and no input of its own. Design ruling: D3 (every
//! family stays gateway-reachable; reachability is never activation).
//!
//! **`screen.observe`** (tier 2, `remoteScreenObserve`, off) needs `remoteTools`, the user's
//! disclosure grant (`remoteScreenDisclosure`). There is no allowlist of windows: the scope is
//! every app except the owner's blocklist (`remoteBlockedApps`, empty by default) and a hard floor
//! that is never configurable (the host app itself, System Settings, security and permission prompts;
//! `settings::hard_floor`). the owner, 2026-10-17: "we should have a block list, the opposite of an
//! allow list". With no `window` it lists the on-screen windows outside that floor and the
//! blocklist; with a `window` it returns that window's accessibility tree (ids that stay stable
//! while the structure does) and, with `screenshot`, a PNG of it. A blocked or unknown window is
//! `window_not_approved`, never read. Secure fields, fields labelled
//! as credentials, text that looks like a key and every common token are withheld or masked in the
//! tree, and the capture is redacted by the crate (secure and credential fields painted black).
//! The OS permission is only checked by a remote call, never asked for: a missing Accessibility
//! (or, for a screenshot, Screen Recording) grant is `permission_missing`. The grants belong to
//! the process that acts, the resident engine (`pulse-engine`, a LaunchAgent), not to owner app.
//! The engine asks for them itself, and only for the owner: `permissions_request` calls
//! `AXIsProcessTrustedWithOptions` with the prompt option and `CGRequestScreenCaptureAccess`
//! (Apple documents both as the way for the calling process to ask), and `permissions_status`
//! reads them back for the hub's Permissions view. Windows UI Automation needs no OS grant.
//!
//! **`screen.act`** (tier 3, `remoteScreenAct`, off, its own switch) needs the same grants and
//! acts on a snapshot `screen.observe` returned to the same door. Approvals depend on the door
//! (the owner, 2026-10-17): the local agent and the owner (`Origin::Local`) are asked only for what
//! sends, buys or publishes (rule 3 below) and for a control labelled as a delete; ordinary
//! clicks, typing and menu presses on a non-blocked app run without a question. The ChatGPT
//! gateway (`Origin::Gateway`, a remote door) keeps the stricter rule: every action needs a local
//! approval bound to the target (app id, process id and start time, window and its title, element
//! id, role and name) and the action (kind and full payload); the first call answers
//! `approval_required`, the user approves in the host app, and the caller repeats the call with
//! `approval`. A target that changed since the snapshot (the process was replaced, the window is
//! gone or retitled) is `target_changed`; a window that exists but that `screen.observe` would not
//! list (off screen, a utility window, a blocked app) is `window_not_approved`, so act reaches only
//! what observe can show. Three more refusals say what to do next, each before anything was done: a
//! snapshot no longer held is `snapshot_expired`, an element id the snapshot no longer holds (the
//! structure moved) is `stale_ref`, and a click point two controls claim equally is
//! `ambiguous_target`. An approval given for another target or action is `approval_invalid`.
//! Actions run with the crate's
//! allowlist, kill switch, secure-field and credential gates, freshness guard (`Guard::Structure`)
//! and strict focus guard, and never above the targeted tier: foreground input (which would take
//! the user's focus and pointer) is not allowed, and launching, terminating or delivering text to
//! another app is refused. A label that reads as delete, send, purchase or close is named in the
//! approval summary and is confirmed by that approval. For the gateway every action is asked, with
//! one exception (below).
//!
//! **Form fill** (Orthic-Labs/an upstream issue, defaults the RK3 Mac lead set; the owner can change them).
//! Three rules, checked on every `set_value`, `type_text` and `keys` call whatever the switches say
//! and for every door (rules 1 and 3 are the approvals that stay for the local agent too):
//! (1) the agent never types a password, card number, bank detail or government ID itself: a value
//! that is one (`sensitive::sensitive_value`: Luhn, IBAN, SSN, routing number and other national
//! IDs), a field labelled as one (`sensitive_label`, plus the crate's credential labels and secure
//! fields) is refused with `sensitive_input`, and the user types it or lets their password manager
//! or the system's autofill do it; (2) with `remoteFormFill` on, the user's own non-sensitive
//! details (`remoteFormFillProfile`: name, email, phone, address, typed by the user in settings and
//! never read from anywhere else) may be typed (`action.profile`, or `text` equal to a profile
//! value) after a standing grant for that app: the gateway's grant is keyed on the app id, is
//! listed in `remoteFormFillStanding` (an app id, or `app::title fragment`) or given once in the host app
//! (family `fill:<app>`, ended after 30 days without use), and replaces only the per-action
//! question for that typing; the local agent needs no grant; (3) pressing, clicking
//! or choosing a control that sends, buys, pays, publishes or confirms (`submit_label`), or typing
//! a newline or Return, is never covered by a grant: it asks every time, and the approval says so.
//!
//! **Spot takeover** (Orthic-Labs/an upstream issue, docs/agent-credentials-payments.md "Additions"): for a
//! step the agent must not do (the pay button, a sign-in, a CAPTCHA) it calls `screen.act` with
//! `{type: "handover"}` and an element. The call is asked every time, for every door, through the
//! same approval as a submit; once approved, the owner's owner app shows only that element's region,
//! dims the rest of the screen and offers Done and Cancel (`screen.spot.current`,
//! `screen.spot.end`, owner-only). The call waits for the answer and returns `handed_back`. While
//! it waits every screen tool answers `user_in_control`: nothing is observed, captured or acted on.
//!
//! After an action the window is read again (`Automation::act_verified`): the answer carries
//! `verdict` (`effect`, `no_effect` or `unmeasured`), `verified`, and `seconds`. A control that
//! ignored the action is `done: false`, `result: "no_effect"`, never done. `unmeasured` (a window
//! that could not be read twice, or a tree cut by its node limit) is neither: `done` stays true and
//! `verified` is false.
//!
//! Receipts: each call is one line in the Activity log (`audit`): the tool, the action kind, the
//! tier that ran, the verdict, the outcome (`no_effect` for an act that changed nothing), the
//! seconds and counts; never an app, a window title, element text or a typed value.
//!
//! Threading (macOS): the crate reads the app list through NSWorkspace, which publishes through
//! the main run loop. A host without a running main loop may see a stale app list; that is
//! untested here (see docs/chatgpt-gateway.md).

// The spot runner and the argument helpers serve the macOS and Windows drivers; other hosts refuse.
#![cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]

use super::settings::Settings;
#[cfg_attr(not(any(target_os = "macos", windows)), allow(unused_imports))]
use super::settings::hard_floor;
use super::{Origin, Refusal, Requester, Result};
use rightkit_owner_approvals::PhoneError;
use serde_json::{Value, json};

const TEXT_MAX: usize = 4096;
const PATH_ITEMS_MAX: usize = 8;
const DEFAULT_NODES: u64 = 300;
const HARD_NODES: u64 = 600;
const DEFAULT_DEPTH: u64 = 12;
const HARD_DEPTH: u64 = 20;
/// Longest element value or name returned, in characters.
const VALUE_MAX: usize = 500;

fn invalid(why: impl Into<String>) -> Refusal {
    Refusal::new("invalid_request", why)
}

/// `screen.observe`. `args`: `window` (a window id from the list), `screenshot` (bool),
/// `maxNodes` (1 to 600, default 300), `maxDepth` (1 to 20, default 12).
pub fn observe(settings: &Settings, origin: Origin, args: &Value) -> Result<Value> {
    settings.require_screen_observe()?;
    let _running = crate::take_over::enter()?;
    user_in_control()?;
    let seen = imp::observe(settings, origin, args)?;
    crate::take_over::observed();
    Ok(seen)
}

/// `screen.act`. `args`: `snapshot` (from `screen.observe`), `element` (an id in it), `action`
/// (`{type, ...}`: press, set_value, type_text, keys, click, scroll, focus, menu_press; `profile`
/// in place of `text` for set_value and type_text; `handover` with an `element` and optional
/// `seconds`, 10 to 600, default 180, gives that region to the user: see `Spot`), `approval`.
pub fn act(
    settings: &Settings,
    origin: Origin,
    requester: &Requester,
    args: &Value,
) -> Result<Value> {
    settings.require_screen_act()?;
    let _running = crate::take_over::enter()?;
    user_in_control()?;
    crate::take_over::check_act()?;
    // `wait` (Zenon's `computer` wait, tools-desktop.ts:384) touches nothing: it only pauses, up to
    // 10 seconds, between two actions, so it needs no snapshot and no approval.
    if args["action"]["type"].as_str() == Some("wait") {
        let ms = count_arg(&args["action"], "ms", 1000, 10_000)?;
        std::thread::sleep(std::time::Duration::from_millis(ms));
        return Ok(json!({"done": true, "result": "waited", "waitedMs": ms}));
    }
    imp::act(settings, origin, requester, args)
}

/// The foreground lease on screen now, for the owner app: `{active: false}` or `{active: true, state
/// (warning or held), app, secondsLeft}`. Owner-only (`screen.lease.current`).
pub fn lease_current() -> Value {
    imp::lease_current()
}

/// The owner cancels the lease's warning or ends the lease (`screen.lease.end`, owner-only).
pub fn lease_end() -> Value {
    imp::lease_end()
}

/// The clipboard's text and whether the clipboard holds nothing else (`clipboard.read`), through
/// the crate's platform clipboard snapshot. `None` text: no text on it.
pub fn clipboard_text() -> Result<(Option<String>, bool)> {
    imp::clipboard_text()
}

/// The OS grants of the process that runs the screen tools, as the Permissions view shows them:
/// `{ platform, process, grants: [{ id, title, status, why }] }`, with `status` one of `granted`,
/// `needsApproval` or `notNeeded` (Windows). Reading never prompts.
pub fn permissions_status() -> Value {
    imp::permissions_status()
}

/// Asks the OS for one grant of this process (`grant`: `accessibility` or `screenRecording`),
/// which shows the system prompt, and answers the status as `permissions_status` does. Owner-only
/// (the engine's `screen.permissions.request`); a remote call never reaches it.
pub fn permissions_request(grant: &str) -> Result<Value> {
    imp::permissions_request(grant)
}

/// A spot takeover in progress (Orthic-Labs/an upstream issue): the agent handed one region of one window
/// to the user (`screen.act` with `{type: "handover"}`, approved like any other act). While it
/// runs the owner's owner app shows only that region, dims the rest and offers Done and Cancel; the
/// agent's call waits here for the answer.
///
/// The screen tools run in more than one process on this computer (the engine for the local door,
/// `the gateway` for ChatGPT) while owner app reads the state from the engine, so the takeover
/// lives in one owner-only file, `screen-spot.json` in the host app's state folder, not in process memory.
/// The process that starts the handover creates it (exclusively) and polls it; `screen.spot.end`
/// (engine, owner-only) writes the answer into it; `user_in_control` and `screen.spot.current`
/// read it in every process. Format (JSON, one object): `v` (1), `id`, `label`, `app`, `rect`
/// (x, y, width, height in the screen coordinates the crate reports: points with the origin at the
/// top left of the main display on macOS, physical pixels of the virtual desktop on Windows),
/// `pid` and `pidStart` (the starting process and its start time, seconds), `expires` (unix
/// seconds), `end` (`done` or `cancelled` once the user answered, else null).
///
/// A takeover counts as in progress while its file exists, `expires` has not passed and the owning
/// process (pid and start time) is still running; a dead or expired owner's file is stale and
/// counts as none. Failure choice (fail closed while it can be bounded): a file that cannot be
/// read or parsed counts as a takeover in progress until its modification time plus the longest
/// takeover and a minute has passed, then as none; a file whose modification time cannot be read
/// either counts as a takeover. A missing file, or no state folder, is no takeover.
struct Spot {
    id: String,
    label: String,
    app: String,
    rect: [f64; 4],
    /// The target window (its id in this crate's words) and the program that owns it: the handover
    /// is bound to them, and the watch in `spot_run` ends it when that window moves or goes. Empty
    /// in a file an older build wrote.
    window: String,
    target_pid: u32,
    pid: u32,
    pid_start: u64,
    expires: u64,
    /// `done` or `cancelled` once the user answered; `None` while waiting.
    end: Option<&'static str>,
}

/// What the state file says right now.
enum Slot {
    /// No takeover (no file, or a stale one).
    Free,
    /// A takeover; `None` when the file cannot be read or parsed but is not yet old enough to ignore.
    Taken(Option<Spot>),
}

/// The longest takeover (`seconds` is at most 600) plus a minute: how long an unreadable file is
/// trusted to mean a takeover.
const SPOT_UNREADABLE_SECS: u64 = 660;

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn spot_path() -> Option<std::path::PathBuf> {
    rightkit_app_host::state_root().map(|root| root.join("screen-spot.json"))
}

/// The start time (seconds) of process `pid`, or `None` when it is not running.
fn process_start(pid: u32) -> Option<u64> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let pid = Pid::from_u32(pid);
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::everything(),
    );
    system.process(pid).map(|p| p.start_time())
}

fn spot_parse(text: &str) -> Option<Spot> {
    let v: Value = serde_json::from_str(text).ok()?;
    let rect = v["rect"].as_array().filter(|r| r.len() == 4)?;
    let mut r = [0.0; 4];
    for (slot, value) in r.iter_mut().zip(rect) {
        *slot = value.as_f64()?;
    }
    Some(Spot {
        id: v["id"].as_str()?.to_string(),
        label: v["label"].as_str()?.to_string(),
        app: v["app"].as_str()?.to_string(),
        rect: r,
        window: v["window"].as_str().unwrap_or_default().to_string(),
        target_pid: v["targetPid"]
            .as_u64()
            .and_then(|p| u32::try_from(p).ok())
            .unwrap_or(0),
        pid: u32::try_from(v["pid"].as_u64()?).ok()?,
        pid_start: v["pidStart"].as_u64()?,
        expires: v["expires"].as_u64()?,
        end: match v["end"].as_str() {
            None => None,
            Some("done") => Some("done"),
            Some("cancelled") => Some("cancelled"),
            Some(_) => return None,
        },
    })
}

fn spot_json(s: &Spot) -> String {
    json!({
        "v": 1, "id": s.id, "label": s.label, "app": s.app, "rect": s.rect,
        "window": s.window, "targetPid": s.target_pid, "pid": s.pid, "pidStart": s.pid_start, "expires": s.expires, "end": s.end,
    })
    .to_string()
}

/// Reads the state file (see `Spot` for what counts as a takeover).
fn read_slot() -> Slot {
    use std::io::Read;
    let Some(path) = spot_path() else {
        return Slot::Free;
    };
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Slot::Free,
        Err(_) => return unreadable_slot(&path),
    };
    let mut text = String::new();
    if file.take(16 * 1024).read_to_string(&mut text).is_err() {
        return unreadable_slot(&path);
    }
    let Some(spot) = spot_parse(&text) else {
        return unreadable_slot(&path);
    };
    if unix_now() >= spot.expires || process_start(spot.pid) != Some(spot.pid_start) {
        return Slot::Free;
    }
    Slot::Taken(Some(spot))
}

fn unreadable_slot(path: &std::path::Path) -> Slot {
    let modified = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    match modified {
        Some(at) if unix_now() >= at.saturating_add(SPOT_UNREADABLE_SECS) => Slot::Free,
        // Not old enough to ignore, or its age cannot be told: fail closed.
        _ => Slot::Taken(None),
    }
}

fn spot_write(path: &std::path::Path, spot: &Spot) -> std::io::Result<()> {
    rightkit_fs::atomic_write_with_options(
        path,
        rightkit_fs::AtomicWriteOptions {
            durable: false,
            privacy: rightkit_fs::Privacy::OwnerOnlyUnixInheritWindows,
            ..Default::default()
        },
        |file| std::io::Write::write_all(file, spot_json(spot).as_bytes()),
    )
    .map_err(std::io::Error::from)
}

/// While the user is in control the agent sees nothing and does nothing: no screen tool runs, so
/// nothing the user types or sees in the region is read, captured or acted on (the design's rule
/// "no screenshots during takeover"). The check reads the shared state file, so it holds in every
/// process that runs a screen tool, and for `clipboard.read`.
pub fn user_in_control() -> Result<()> {
    crate::take_over::check_observe()?;
    if matches!(read_slot(), Slot::Taken(_)) {
        return Err(Refusal::new(
            "user_in_control",
            "the user has taken over part of the screen; wait for the hand back, then call screen.observe again",
        ));
    }
    // A foreground lease ends, and this answers `user_in_control` once, when the person used the
    // keyboard or the pointer since the agent's last action (`foreground.rs`).
    imp::lease_user_check()
}

/// A paired phone's `spot.*` request.
pub fn spot_call(method: &str, params: &Value) -> std::result::Result<Value, PhoneError> {
    use rightkit_device_link_core::phone_service::str_param;
    let refused = |r: Refusal| PhoneError::new(r.code, r.message);
    match method {
        "spot.current" => Ok(spot_current()),
        "spot.frame" => spot_frame(&Settings::load(), str_param(params, "id")?).map_err(refused),
        "spot.input" => spot_input(
            &Settings::load(),
            str_param(params, "id")?,
            params.get("events").unwrap_or(&Value::Null),
        )
        .map_err(refused),
        "spot.end" => {
            spot_end(str_param(params, "id")?, str_param(params, "outcome")?).map_err(refused)
        }
        _ => Err(PhoneError::new("unknown_method", "unknown spot method")),
    }
}

/// The takeover on screen now, for owner app: `{active: false}` or `{active: true, id, label,
/// app, x, y, w, h, secondsLeft}`. Owner-only (`screen.spot.current`).
pub fn spot_current() -> Value {
    match read_slot() {
        Slot::Taken(Some(s)) if s.end.is_none() => json!({
            "active": true,
            "id": s.id,
            "label": s.label,
            "app": s.app,
            "x": s.rect[0],
            "y": s.rect[1],
            "w": s.rect[2],
            "h": s.rect[3],
            "secondsLeft": s.expires.saturating_sub(unix_now()),
            // The shape the surfaces read (`{active, id, label, region, targetWindow, expires}`);
            // the flat fields above stay for owner app that already reads them.
            "region": {"x": s.rect[0], "y": s.rect[1], "w": s.rect[2], "h": s.rect[3]},
            "targetWindow": {"app": s.app, "window": s.window, "pid": s.target_pid},
            "expires": s.expires,
        }),
        _ => json!({"active": false}),
    }
}

/// The user's answer on the takeover `id`: `outcome` is `done` or `cancelled`. Owner-only
/// (`screen.spot.end`). The agent's waiting call returns on its next check.
pub fn spot_end(id: &str, outcome: &str) -> Result<Value> {
    let outcome = match outcome {
        "done" => "done",
        "cancelled" => "cancelled",
        _ => return Err(invalid("outcome is done or cancelled")),
    };
    match (read_slot(), spot_path()) {
        (Slot::Taken(Some(mut s)), Some(path)) if s.id == id && s.end.is_none() => {
            s.end = Some(outcome);
            spot_write(&path, &s).map_err(|_| {
                Refusal::new("write_failed", "the answer could not be saved; try again")
            })?;
            Ok(json!({"ended": true, "outcome": outcome}))
        }
        _ => Err(Refusal::new(
            "no_takeover",
            "there is no such takeover waiting for an answer",
        )),
    }
}

/// The takeover `id` while it still waits for the user's answer.
#[cfg(any(target_os = "macos", windows))]
fn spot_waiting(id: &str) -> Result<Spot> {
    match read_slot() {
        Slot::Taken(Some(s)) if s.id == id && s.end.is_none() => Ok(s),
        _ => Err(Refusal::new(
            "no_takeover",
            "there is no such takeover waiting for an answer",
        )),
    }
}

/// The handed region of the takeover `id` as a picture, for the owner's paired phone:
/// `{id, mime, width, height, data}`. Only the region, with secure fields painted out. The host
/// must have checked that the caller is the owner.
pub fn spot_frame(settings: &Settings, id: &str) -> Result<Value> {
    imp::spot_frame(settings, id)
}

/// Taps and typing from the owner's paired phone into the handed region of the takeover `id`.
/// `events`: `{type: "tap", x, y}` with `x` and `y` as fractions of the region, `{type: "text",
/// text}`, or `{type: "key", key: "return"|"tab"|"backspace"}`. The host must have checked that
/// the caller is the owner.
pub fn spot_input(settings: &Settings, id: &str, events: &Value) -> Result<Value> {
    imp::spot_input(settings, id, events)
}

/// Starts a takeover and waits for the user's answer or `secs`; always clears it before returning.
/// Returns `done`, `cancelled` or `timed_out`.
#[cfg(any(target_os = "macos", windows))]
fn spot_run(
    label: String,
    app: String,
    rect: [f64; 4],
    target: (String, u32),
    secs: u64,
    moved: &dyn Fn() -> bool,
) -> Result<&'static str> {
    use std::io::Write;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    let unavailable = || {
        Refusal::new(
            "read_failed",
            format!(
                "{app}'s state folder is not available",
                app = crate::config::product()
            ),
        )
    };
    let path = spot_path().ok_or_else(unavailable)?;
    if let Some(dir) = path.parent() {
        let _ = rightkit_fs::ensure_private_dir(dir);
    }
    let in_control = || Refusal::new("user_in_control", "a takeover is already on screen");
    match read_slot() {
        Slot::Taken(_) => return Err(in_control()),
        // A stale file (dead owner, expired) is replaced. Two starters that both find the same
        // stale file can still remove each other's new file; the window is that narrow.
        Slot::Free => {
            let _ = std::fs::remove_file(&path);
        }
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let spot = Spot {
        id: format!("{nanos:x}"),
        label,
        app,
        rect,
        window: target.0,
        target_pid: target.1,
        pid,
        pid_start: process_start(pid).unwrap_or(0),
        expires: unix_now() + secs,
        end: None,
    };
    // Created exclusively and owner-only, so a second starter cannot overwrite a live takeover; a
    // reader that catches it half written finds it unreadable, which counts as a takeover.
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            in_control()
        } else {
            Refusal::new("write_failed", "the takeover could not be started")
        }
    })?;
    if file.write_all(spot_json(&spot).as_bytes()).is_err() {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return Err(Refusal::new(
            "write_failed",
            "the takeover could not be started",
        ));
    }
    drop(file);
    let mut ticks = 0u32;
    let outcome = loop {
        // About once a second: the target window must still be there, in place, with its title.
        // A takeover over a window that moved or went would show the wrong part of the screen.
        ticks += 1;
        if ticks.is_multiple_of(5) && moved() {
            break "target_moved";
        }
        match std::fs::read_to_string(&path) {
            // Only this process removes the file: gone means someone cleared it, which hands back.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break "cancelled",
            Ok(text) => match spot_parse(&text) {
                Some(s) if s.id != spot.id => break "cancelled",
                Some(Spot { end: Some(end), .. }) => break end,
                _ => {}
            },
            Err(_) => {}
        }
        if unix_now() >= spot.expires {
            break "timed_out";
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    // Cleared only if it is still ours.
    if std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| spot_parse(&t))
        .is_none_or(|s| s.id == spot.id)
    {
        let _ = std::fs::remove_file(&path);
    }
    Ok(outcome)
}

/// One `remoteFormFillStanding` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Scope {
    app: String,
    title: Option<String>,
}

/// `app` or `app::title fragment`, lower case; an entry with no app is dropped.
fn parse_scope(entries: &[String]) -> Vec<Scope> {
    entries
        .iter()
        .filter_map(|entry| {
            let (app, title) = match entry.split_once("::") {
                Some((app, title)) => (app, Some(title)),
                None => (entry.as_str(), None),
            };
            let app = app.trim().to_lowercase();
            if app.is_empty() {
                return None;
            }
            let title = title
                .map(|t| t.trim().to_lowercase())
                .filter(|t| !t.is_empty());
            Some(Scope { app, title })
        })
        .collect()
}

fn in_scope(scope: &[Scope], app_id: &str, title: &str) -> bool {
    let app = app_id.to_lowercase();
    let title = title.to_lowercase();
    scope.iter().any(|s| {
        s.app == app
            && s.title
                .as_ref()
                .is_none_or(|fragment| title.contains(fragment.as_str()))
    })
}

fn text_arg<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match &args[key] {
        Value::Null => Ok(None),
        Value::String(text) if text.len() <= TEXT_MAX && !text.contains('\0') => {
            Ok(Some(text.as_str()))
        }
        Value::String(_) => Err(invalid(format!(
            "{key} is at most {TEXT_MAX} bytes and has no NUL"
        ))),
        _ => Err(invalid(format!("{key} must be a string"))),
    }
}

fn count_arg(args: &Value, key: &str, default: u64, hard: u64) -> Result<u64> {
    match &args[key] {
        Value::Null => Ok(default),
        value => match value.as_u64() {
            Some(n) if (1..=hard).contains(&n) => Ok(n),
            _ => Err(invalid(format!("{key} is 1 to {hard}"))),
        },
    }
}

fn bool_arg(args: &Value, key: &str) -> Result<bool> {
    match &args[key] {
        Value::Null => Ok(false),
        Value::Bool(b) => Ok(*b),
        _ => Err(invalid(format!("{key} must be true or false"))),
    }
}

/// A control as it was read: role, (redacted) name and whether text can be written into it.
#[cfg(any(target_os = "macos", windows, test))]
type Control = (String, String, bool);

/// True for a control that Space types into and does not press.
#[cfg(any(target_os = "macos", windows, test))]
fn text_control(control: Option<&Control>) -> bool {
    control.is_some_and(|(_, _, editable)| *editable)
}

/// Roles that carry text or hold other controls: pressing one with no name is not a button
/// press, so an unnamed one is not "unknown". Matched against the lower-cased role.
#[cfg(any(target_os = "macos", windows, test))]
fn inert_role(role: &str) -> bool {
    let role = role.to_lowercase();
    [
        "text", "static", "group", "scroll", "window", "web", "list", "table", "row", "cell",
        "outline", "split", "tab",
    ]
    .iter()
    .any(|r| role.contains(r))
}

/// Whether pressing this control needs the owner: a button of the kind that sends, buys or
/// deletes, or one that cannot be told apart.
#[cfg(any(target_os = "macos", windows, test))]
fn control_asks((role, name, _): &Control) -> bool {
    use rightkit_automation::{classify_risk, sensitive};
    if name.is_empty() {
        return !inert_role(role);
    }
    let role = role.to_lowercase();
    ["button", "menuitem", "link", "checkbox", "radio", "switch"]
        .iter()
        .any(|r| role.contains(r))
        && (sensitive::submit_label(name) || classify_risk(name).is_some())
}

/// The modifier shortcuts that are not asked about: moving and selecting with the arrows, Home,
/// End and paging; Control+Tab; and, with Command or Control and without Alt, select all (A), copy
/// (C), paste (V, also with Shift), find (F, G) and undo and redo (Z). Every other chord with
/// Command, Control, Alt or the Windows key can send or delete, so it is asked.
#[cfg(any(target_os = "macos", windows, test))]
fn safe_chord(chord: &rightkit_automation::keys::Chord) -> bool {
    use rightkit_automation::keys::{Key, Named};
    let mods = &chord.mods;
    if !(mods.ctrl || mods.meta || mods.alt) {
        return true;
    }
    match chord.key {
        Key::Named(
            Named::Left
            | Named::Right
            | Named::Up
            | Named::Down
            | Named::Home
            | Named::End
            | Named::PageUp
            | Named::PageDown,
        ) => true,
        Key::Named(Named::Tab) => mods.ctrl && !mods.meta && !mods.alt,
        Key::Char('a' | 'c' | 'f') => !mods.alt && !mods.shift,
        Key::Char('v' | 'g' | 'z') => !mods.alt,
        _ => false,
    }
}

/// What `act` and its key gate ask about an action that types.
#[cfg(any(target_os = "macos", windows, test))]
struct Keyed<'a> {
    /// The control the keys can press (Space, Return and their chords). `None`: nothing is
    /// pressed. `Some(None)`: it cannot be known what is (the focus was not read, or an earlier key
    /// of the same call can move it).
    pressed: Option<Option<&'a Control>>,
    /// That press, or a typed newline, needs the owner.
    press_asks: bool,
    /// A shortcut outside [`safe_chord`].
    shortcut: bool,
}

/// Judges the keys of an action on `focus`, the control that has the focus now, never the one of a
/// snapshot: keys land where the focus is, whatever element the call names. `posting` is false
/// before the act, where text for a named text field is written into it without keys and so presses
/// nothing, and true at the key gate, just before keys are posted.
#[cfg(any(target_os = "macos", windows, test))]
fn judge_keys<'a>(
    action: &rightkit_automation::Action,
    element: Option<&Control>,
    focus: Option<&'a Control>,
    posting: bool,
) -> Keyed<'a> {
    use rightkit_automation::Action;
    use rightkit_automation::keys::{Key, Named, parse_sequence};
    let mut keyed = Keyed {
        pressed: None,
        press_asks: false,
        shortcut: false,
    };
    let newline = |text: &str| text.contains(['\n', '\r']);
    // (presses the focus, can move the focus, acts outside a text field) for each key of the
    // call, in the order sent. Outside a text field a letter or digit can press any button by its
    // mnemonic, and Delete and Backspace remove what is selected.
    let keys: Vec<(bool, bool, bool)> = match action {
        // Read by the parser that sends them, so modifiers count in any order.
        Action::Keys(spec) => match parse_sequence(spec, cfg!(target_os = "macos")) {
            Ok(chords) => {
                keyed.shortcut = !chords.iter().all(safe_chord);
                chords
                    .iter()
                    .map(|chord| {
                        let returns = chord.key == Key::Named(Named::Return);
                        let space = chord.key == Key::Named(Named::Space);
                        let held = chord.mods.ctrl || chord.mods.meta || chord.mods.alt;
                        let character = matches!(chord.key, Key::Char(_));
                        let deletes =
                            matches!(chord.key, Key::Named(Named::Backspace | Named::Delete));
                        keyed.press_asks |= returns;
                        (
                            returns || space,
                            held || !(space || character || deletes),
                            !held && (character || deletes),
                        )
                    })
                    .collect()
            }
            Err(_) => {
                keyed.pressed = Some(None);
                keyed.press_asks = true;
                return keyed;
            }
        },
        Action::TypeText(text) | Action::SetValue(text) => {
            // A typed newline always asks.
            keyed.press_asks = matches!(action, Action::TypeText(_)) && newline(text);
            // Before the act `set_value` writes without keys, and so does text for a named text
            // field. Keys that are posted after all are judged at the key gate.
            if !posting && (matches!(action, Action::SetValue(_)) || text_control(element)) {
                return keyed;
            }
            text.chars()
                .map(|c| {
                    let presses = matches!(c, ' ' | '\n' | '\r');
                    let control = c.is_control();
                    (presses, !presses && control, !presses && !control)
                })
                .collect()
        }
        _ => return keyed,
    };
    let in_text = text_control(focus);
    let (mut any, mut moved, mut unseen) = (false, false, false);
    for (index, (presses, moves, acts)) in keys.into_iter().enumerate() {
        // Never on a text field, or moved off it: what such a key presses cannot be known.
        if acts && (moved || !in_text) {
            any = true;
            unseen = true;
        }
        if presses {
            any = true;
            // Outside a text field even a letter can move the focus (type-ahead, page keys).
            unseen |= moved || (index > 0 && !in_text);
        }
        moved |= moves;
    }
    if !any {
        return keyed;
    }
    let pressed = focus.filter(|_| !unseen);
    keyed.pressed = Some(pressed);
    // A newline in a value is ordinary only in a multi-line field.
    keyed.press_asks |= pressed.is_none_or(control_asks)
        || matches!(action, Action::SetValue(text)
            if newline(text) && pressed.is_some_and(|(role, _, editable)| role != "textarea" || !editable));
    keyed
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    use super::*;

    fn unsupported() -> Refusal {
        Refusal::new(
            "unsupported_platform",
            "the screen tools run on macOS and Windows only",
        )
    }

    pub fn observe(_: &Settings, _: Origin, _: &Value) -> Result<Value> {
        Err(unsupported())
    }

    pub fn act(_: &Settings, _: Origin, _: &Requester, _: &Value) -> Result<Value> {
        Err(unsupported())
    }

    pub fn lease_user_check() -> Result<()> {
        Ok(())
    }

    pub fn lease_current() -> Value {
        json!({"active": false})
    }

    pub fn lease_end() -> Value {
        json!({"ended": false})
    }

    pub fn spot_frame(_: &Settings, _: &str) -> Result<Value> {
        Err(unsupported())
    }

    pub fn spot_input(_: &Settings, _: &str, _: &Value) -> Result<Value> {
        Err(unsupported())
    }

    pub fn clipboard_text() -> Result<(Option<String>, bool)> {
        Err(unsupported())
    }

    pub fn permissions_status() -> Value {
        json!({ "platform": "other", "process": crate::config::config().engine_executable, "grants": [] })
    }

    pub fn permissions_request(_: &str) -> Result<Value> {
        Err(unsupported())
    }
}

#[cfg(any(target_os = "macos", windows))]
mod imp;

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_automation::Action;

    fn control(role: &str, name: &str) -> Control {
        (role.to_string(), name.to_string(), role == "textfield")
    }

    fn keys(spec: &str) -> Action {
        Action::Keys(spec.into())
    }

    fn text(t: &str) -> Action {
        Action::TypeText(t.into())
    }

    /// Audit 022-3: Tab moved the focus to Send, and Space was judged on the old text field.
    /// Modifiers written after the key counted as the key.
    #[test]
    fn a_pressing_key_is_judged_on_the_focus_it_lands_on() {
        let field = control("textfield", "Message");
        let send = control("button", "Send");
        for action in [
            keys("space"),
            keys("space+shift"),
            keys("return+shift"),
            keys("ctrl+Space"),
            text(" "),
        ] {
            let on_send = judge_keys(&action, None, Some(&send), false);
            assert_eq!(on_send.pressed, Some(Some(&send)));
            assert!(on_send.press_asks);
            assert!(judge_keys(&action, None, None, false).press_asks);
        }
        for action in [keys("escape space"), keys("ctrl+tab space"), text("\t ")] {
            assert!(judge_keys(&action, None, Some(&field), false).press_asks);
        }
        let set = Action::SetValue(" ".into());
        // `set_value` writes without keys; a button that gets them after all is stopped at the gate.
        assert!(!judge_keys(&set, Some(&send), Some(&field), false).press_asks);
        assert!(judge_keys(&set, Some(&send), Some(&send), true).press_asks);
        assert!(!judge_keys(&keys("tab"), None, Some(&send), false).press_asks);
    }

    /// Writing into a named text field presses nothing; the focus counts only when keys are posted.
    #[test]
    fn typing_into_a_named_text_field_is_not_asked() {
        let field = control("textfield", "Name");
        let body = control("group", "");
        let set = Action::SetValue("John Smith".into());
        for action in [set, text("John Smith")] {
            for focus in [Some(&body), None] {
                assert!(!judge_keys(&action, Some(&field), focus, false).press_asks);
                assert!(judge_keys(&action, Some(&field), focus, true).press_asks);
            }
            assert!(!judge_keys(&action, Some(&field), Some(&field), true).press_asks);
        }
        assert!(!judge_keys(&text("see you at 5"), None, Some(&field), false).press_asks);
        assert!(!judge_keys(&keys("h i space y o u"), None, Some(&field), false).press_asks);
    }

    /// A web page is a `textarea` by role on Windows but cannot be written into: `delete` and `#`
    /// there deleted mail.
    #[test]
    fn a_document_that_cannot_be_written_is_not_a_text_field() {
        let page = control("textarea", "");
        let composer = ("textarea".to_string(), "Body".to_string(), true);
        for action in [keys("delete"), text("#")] {
            assert!(judge_keys(&action, None, Some(&page), false).press_asks);
            assert!(!judge_keys(&action, None, Some(&composer), false).press_asks);
        }
    }

    /// `s` pressed a dialog's `&Send` by its mnemonic, and Delete removed the selected item.
    #[test]
    fn a_letter_or_delete_outside_a_text_field_is_asked() {
        let field = control("textfield", "Message");
        let cancel = control("button", "Cancel");
        for action in [
            keys("s"),
            keys("shift+s"),
            keys("7"),
            keys("delete"),
            keys("backspace"),
            text("s"),
        ] {
            for focus in [Some(&cancel), None] {
                assert!(judge_keys(&action, None, focus, false).press_asks);
                assert!(judge_keys(&action, None, focus, true).press_asks);
            }
            assert!(!judge_keys(&action, None, Some(&field), false).press_asks);
        }
        let edit = keys("backspace h i space y o u delete");
        assert!(!judge_keys(&edit, None, Some(&field), false).press_asks);
        assert!(judge_keys(&keys("escape s"), None, Some(&field), false).press_asks);
    }

    #[test]
    fn a_modifier_shortcut_outside_the_safe_list_is_asked() {
        for spec in [
            "cmd+shift+d",
            "d+cmd",
            "ctrl+Return",
            "cmd+Backspace",
            "ctrl+s",
            "alt+f4",
        ] {
            let keyed = judge_keys(&keys(spec), None, None, false);
            assert!(keyed.shortcut || keyed.press_asks, "{spec}");
        }
        for spec in [
            "cmd+a",
            "ctrl+c",
            "v+cmd",
            "cmd+f",
            "ctrl+z",
            "cmd+shift+z",
            "shift+alt+Left",
        ] {
            let keyed = judge_keys(&keys(spec), None, None, false);
            assert!(!keyed.shortcut && !keyed.press_asks, "{spec}");
        }
    }
}
