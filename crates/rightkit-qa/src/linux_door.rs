//! The Linux backend of the owner door.
//!
//! `rightkit-control` opens its owner door on Windows and macOS only, and a shipped app removes
//! WebDriver automation, so on Linux the app is driven the way a person with assistive technology
//! drives it: controls are found by role and name in the accessibility tree (AT-SPI), input is real
//! X input (`xdotool`), and every assertion reads what the tree shows. [`LinuxDoor::order`](crate::linux_door::LinuxDoor::order) answers
//! the owner door's own orders (`health`, `dom`, `wait`, `click`, `key`, `type`, `move`, `wheel`,
//! `focus`, `ax`, `screenshot`, `set_viewport`) with the owner door's reply shapes, so
//! [`crate::owner::OwnerApp`], [`crate::owner_launch::RunningApp`] and the `ui_*` scenario steps
//! work unchanged.
//!
//! What it cannot answer, it refuses by name: a CSS selector (the tree has roles and names, not
//! selectors; `body`, `html` and `#root` mean the page, `body *` and `#root *` its content),
//! computed style, page timings, DOM attributes other than role, name and the checked, pressed,
//! selected and expanded states, masked or element screenshots, and the native-window orders.
//!
//! [`Session`](crate::linux_door::Session) is the display and session bus a run uses: the caller's own when `DISPLAY` and
//! `DBUS_SESSION_BUS_ADDRESS` are both set, otherwise a private `Xvfb` and `dbus-daemon` that live
//! as long as the run. Host packages: `xvfb`, `dbus`, `at-spi2-core`, `xdotool`, `imagemagick`.

use crate::linux_atspi::{
    Bus, Node, STATE_CHECKED, STATE_ENABLED, STATE_EXPANDED, STATE_FOCUSED, STATE_PRESSED,
    STATE_SELECTED, STATE_SENSITIVE,
};
use crate::process::output_bounded;
use crate::util::{err, sleep_ms, Error, Result};
use serde_json::{json, Value};
use std::io::BufRead;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const POLL_MS: u64 = 150;
const TOOL_TIMEOUT: Duration = Duration::from_secs(20);
const HELPER_START: Duration = Duration::from_secs(20);
const SCREEN: &str = "1600x1000x24";
const BUS_LAUNCHERS: &[&str] = &[
    "/usr/libexec/at-spi-bus-launcher",
    "/usr/lib/at-spi2-core/at-spi-bus-launcher",
    "/usr/lib/at-spi2/at-spi-bus-launcher",
];

/// Variables a launch removes: each one opens a second way into the page.
pub const REMOVED_ENV: &[&str] = &[
    "TAURI_AUTOMATION",
    "TAURI_WEBVIEW_AUTOMATION",
    "WEBKIT_INSPECTOR_SERVER",
    "NO_AT_BRIDGE",
];

fn text_err<T>(result: std::result::Result<T, String>) -> Result<T> {
    result.map_err(Error)
}

fn first_line(child: &mut Child, what: &str) -> Result<String> {
    let out = child
        .stdout
        .take()
        .ok_or_else(|| Error(format!("{what} has no output to read")))?;
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::BufReader::new(out).read_line(&mut line);
        let _ = send.send(line);
    });
    match receive.recv_timeout(HELPER_START) {
        Ok(line) if !line.trim().is_empty() => Ok(line.trim().to_string()),
        _ => err(format!(
            "{what} did not report within {}s",
            HELPER_START.as_secs()
        )),
    }
}

fn start_helper(program: &str, args: &[&str], env: &[(&str, &str)], what: &str) -> Result<Child> {
    use std::os::unix::process::CommandExt;
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    for (key, value) in env {
        command.env(key, value);
    }
    command.spawn().map_err(|e| {
        Error(format!(
            "cannot start {program} ({what}): {e}. Linux journeys need the packages xvfb, dbus, at-spi2-core, xdotool and imagemagick"
        ))
    })
}

/// The display and session bus of one run.
pub struct Session {
    display: String,
    bus_address: String,
    private: bool,
    helpers: std::sync::Mutex<Vec<Child>>,
}

impl Session {
    /// The caller's own display and session bus when both are set, otherwise a private pair.
    pub fn open() -> Result<Session> {
        let ambient = |key: &str| std::env::var(key).ok().filter(|v| !v.trim().is_empty());
        if let (Some(display), Some(bus_address)) =
            (ambient("DISPLAY"), ambient("DBUS_SESSION_BUS_ADDRESS"))
        {
            return Ok(Session {
                display,
                bus_address,
                private: false,
                helpers: std::sync::Mutex::new(Vec::new()),
            });
        }
        let mut helpers = Vec::new();
        let made = Session::start_private(&mut helpers);
        match made {
            Ok((display, bus_address)) => Ok(Session {
                display,
                bus_address,
                private: true,
                helpers: std::sync::Mutex::new(helpers),
            }),
            Err(e) => {
                stop_helpers(&mut helpers);
                Err(e)
            }
        }
    }

    fn start_private(helpers: &mut Vec<Child>) -> Result<(String, String)> {
        let mut xvfb = start_helper(
            "Xvfb",
            &[
                "-displayfd",
                "1",
                "-screen",
                "0",
                SCREEN,
                "-nolisten",
                "tcp",
            ],
            &[],
            "the virtual display",
        )?;
        let number = first_line(&mut xvfb, "Xvfb");
        helpers.push(xvfb);
        let display = format!(":{}", number?);
        let mut bus = start_helper(
            "dbus-daemon",
            &["--session", "--nofork", "--print-address=1"],
            &[("DISPLAY", &display)],
            "the session bus",
        )?;
        let bus_address = first_line(&mut bus, "dbus-daemon");
        helpers.push(bus);
        let bus_address = bus_address?;
        if let Some(launcher) = BUS_LAUNCHERS.iter().find(|p| Path::new(p).is_file()) {
            helpers.push(start_helper(
                launcher,
                &["--launch-immediately"],
                &[
                    ("DISPLAY", &display),
                    ("DBUS_SESSION_BUS_ADDRESS", &bus_address),
                ],
                "the accessibility bus",
            )?);
        }
        Ok((display, bus_address))
    }

    pub fn display(&self) -> &str {
        &self.display
    }

    pub fn bus_address(&self) -> &str {
        &self.bus_address
    }

    /// Whether this run started its own display and bus.
    pub fn is_private(&self) -> bool {
        self.private
    }

    /// Points a command at this session and turns the toolkit's accessibility bridge on.
    pub fn apply(&self, command: &mut Command) {
        command
            .env("DISPLAY", &self.display)
            .env("DBUS_SESSION_BUS_ADDRESS", &self.bus_address)
            .env("GDK_BACKEND", "x11")
            .env("GTK_MODULES", "gail:atk-bridge")
            .env("QT_ACCESSIBILITY", "1")
            .env("QT_LINUX_ACCESSIBILITY_ALWAYS_ON", "1")
            .env_remove("WAYLAND_DISPLAY");
        for name in REMOVED_ENV {
            command.env_remove(name);
        }
    }

    fn tool(&self, program: &str, args: &[String]) -> Result<Vec<u8>> {
        let mut command = Command::new(program);
        command.args(args).env("DISPLAY", &self.display);
        let output = output_bounded(&mut command, TOOL_TIMEOUT)
            .map_err(|e| {
                Error(format!(
                    "cannot run {program}: {e}. Linux journeys need the packages xdotool and imagemagick"
                ))
            })?
            .ok_or_else(|| {
                Error(format!(
                    "{program} did not finish within {}s",
                    TOOL_TIMEOUT.as_secs()
                ))
            })?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            err(format!(
                "{program} {} exited with {}: {}",
                args.join(" "),
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }

    fn xdo(&self, args: &[&str]) -> Result<String> {
        let owned: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        Ok(String::from_utf8_lossy(&self.tool("xdotool", &owned)?).into_owned())
    }
}

/// Kills every process in the group `leader` leads. A helper is started as a group leader, so the
/// bus it starts and the services that bus activates go with it; so does an app started by
/// [`crate::owner_launch`], which runs in its own session, with its web and network processes.
pub fn kill_group(leader: u32) {
    if leader <= 1 {
        return;
    }
    let mut command = Command::new("kill");
    command.args(["-KILL", "--", &format!("-{leader}")]);
    let _ = output_bounded(&mut command, TOOL_TIMEOUT);
}

fn stop_helpers(helpers: &mut Vec<Child>) {
    while let Some(mut child) = helpers.pop() {
        kill_group(child.id());
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Ok(mut helpers) = self.helpers.lock() {
            stop_helpers(&mut helpers);
        }
    }
}

fn norm(text: &str) -> String {
    text.replace('\u{fffc}', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The accessibility-tree roles an ARIA role is shown as.
pub fn tree_roles(role: &str) -> Vec<&str> {
    match role {
        "button" => vec!["push button", "toggle button"],
        "switch" => vec!["toggle button", "check box"],
        "checkbox" => vec!["check box"],
        "radio" => vec!["radio button"],
        "textbox" | "searchbox" => vec!["entry", "text", "password text"],
        "combobox" => vec!["combo box"],
        "listbox" => vec!["list box"],
        "option" => vec!["list item", "menu item"],
        "listitem" => vec!["list item"],
        "tab" => vec!["page tab"],
        "tablist" => vec!["page tab list"],
        "tabpanel" => vec!["scroll pane", "panel"],
        "menuitem" => vec!["menu item"],
        "menuitemradio" => vec!["radio menu item"],
        "menuitemcheckbox" => vec!["check menu item"],
        "navigation" | "main" | "banner" | "contentinfo" | "complementary" | "region"
        | "search" | "form" => vec!["landmark"],
        "status" => vec!["status bar"],
        "alert" => vec!["notification", "alert"],
        "dialog" | "alertdialog" => vec!["dialog", "alert"],
        "img" => vec!["image"],
        "progressbar" => vec!["progress bar"],
        "group" => vec!["panel", "grouping"],
        "treeitem" => vec!["tree item"],
        "cell" | "gridcell" => vec!["table cell"],
        "row" => vec!["table row"],
        "separator" => vec!["separator"],
        "tooltip" => vec!["tool tip"],
        "document" => vec!["document web"],
        other => vec![other],
    }
}

/// The X key name of one owner-door key spec (`ctrl+shift+k`, `Enter`).
pub fn x_key(spec: &str) -> String {
    spec.split('+')
        .map(|part| {
            let part = part.trim();
            match part.to_ascii_lowercase().as_str() {
                "enter" | "return" => "Return".to_owned(),
                "escape" | "esc" => "Escape".to_owned(),
                "tab" => "Tab".to_owned(),
                "backspace" => "BackSpace".to_owned(),
                "delete" => "Delete".to_owned(),
                "end" => "End".to_owned(),
                "home" => "Home".to_owned(),
                "space" | " " => "space".to_owned(),
                "arrowup" | "up" => "Up".to_owned(),
                "arrowdown" | "down" => "Down".to_owned(),
                "arrowleft" | "left" => "Left".to_owned(),
                "arrowright" | "right" => "Right".to_owned(),
                "pageup" => "Prior".to_owned(),
                "pagedown" => "Next".to_owned(),
                "ctrl" | "control" | "cmdorctrl" | "commandorcontrol" => "ctrl".to_owned(),
                "cmd" | "command" | "meta" | "super" => "super".to_owned(),
                "alt" | "option" => "alt".to_owned(),
                "shift" => "shift".to_owned(),
                _ => part.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18u32, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(TABLE[((n >> shift) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

enum Find {
    Page,
    Content,
    Role(String, Option<String>),
    Text(String),
}

impl Find {
    fn describe(&self) -> String {
        match self {
            Find::Page => "the page".into(),
            Find::Content => "the page content".into(),
            Find::Role(role, Some(name)) => format!("role {role} named `{name}`"),
            Find::Role(role, None) => format!("role {role}"),
            Find::Text(text) => format!("text `{text}`"),
        }
    }
}

fn find_of(params: &Value) -> Result<Option<Find>> {
    if let Some(selector) = params.get("selector").and_then(Value::as_str) {
        return match selector.trim() {
            "body" | "html" | "#root" | ":root" => Ok(Some(Find::Page)),
            "body *" | "#root *" => Ok(Some(Find::Content)),
            other => err(format!(
                "css `{other}` cannot be resolved on Linux: the accessibility tree has roles and names, not selectors; locate this control by role and name (Locator::role) or by its text"
            )),
        };
    }
    if let Some(role) = params.get("role") {
        let kind = role
            .get("role")
            .and_then(Value::as_str)
            .ok_or_else(|| Error("a role locator needs a role".into()))?;
        let name = role.get("name").and_then(Value::as_str).map(norm);
        return Ok(Some(Find::Role(kind.to_string(), name)));
    }
    if let Some(text) = params.get("text").and_then(Value::as_str) {
        return Ok(Some(Find::Text(norm(text))));
    }
    Ok(None)
}

fn want_text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

/// One app on the accessibility bus.
pub struct LinuxDoor {
    app: String,
    pid: u32,
    bus: Bus,
    session: std::sync::Arc<Session>,
}

impl LinuxDoor {
    /// Attaches to the process `pid` and waits until it shows a page with content.
    pub fn attach(
        app: &str,
        pid: u32,
        session: std::sync::Arc<Session>,
        deadline: Instant,
    ) -> Result<LinuxDoor> {
        let bus = text_err(Bus::connect(session.bus_address()))?;
        let door = LinuxDoor {
            app: app.to_string(),
            pid,
            bus,
            session,
        };
        loop {
            if !crate::process::is_alive(pid) {
                return err(format!("{app} exited before it showed a page (pid {pid})"));
            }
            if door.page_ready() {
                return Ok(door);
            }
            if Instant::now() >= deadline {
                return err(format!(
                    "{app} (pid {pid}) showed no page on the accessibility bus in time. A GTK or WebKitGTK app appears there when it starts with GTK_MODULES=gail:atk-bridge on a session bus that has at-spi2-core"
                ));
            }
            sleep_ms(POLL_MS);
        }
    }

    pub fn session(&self) -> std::sync::Arc<Session> {
        self.session.clone()
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    fn page_ready(&self) -> bool {
        self.bus.snapshot(self.pid).is_ok_and(|nodes| {
            nodes.iter().enumerate().any(|(index, node)| {
                node.role == "document web"
                    && node.showing()
                    && nodes.iter().enumerate().any(|(other, inner)| {
                        inner.showing()
                            && !norm(inner.label()).is_empty()
                            && inside(&nodes, other, index)
                    })
            })
        })
    }

    fn nodes(&self) -> Result<Vec<Node>> {
        text_err(self.bus.snapshot(self.pid))
    }

    fn page(&self, nodes: &[Node], window: Option<&str>) -> Result<Option<usize>> {
        let pages: Vec<usize> = nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.role == "document web" && node.showing())
            .map(|(index, _)| index)
            .collect();
        if pages.len() > 1 {
            if let Some(label) = window {
                return err(format!(
                    "{} shows {} pages and the accessibility tree does not carry window labels, so window `{label}` cannot be told apart on Linux",
                    self.app,
                    pages.len()
                ));
            }
        }
        Ok(pages.first().copied())
    }

    fn resolve(&self, nodes: &[Node], page: Option<usize>, find: &Find) -> Vec<usize> {
        let Some(page) = page else {
            return Vec::new();
        };
        let within = |index: usize| inside(nodes, index, page);
        match find {
            Find::Page => vec![page],
            Find::Content => (0..nodes.len()).filter(|i| within(*i)).collect(),
            Find::Role(role, name) => {
                let roles = tree_roles(role);
                nodes
                    .iter()
                    .enumerate()
                    .filter(|(index, node)| {
                        within(*index)
                            && roles.contains(&node.role.as_str())
                            && name.as_ref().is_none_or(|want| &norm(node.label()) == want)
                    })
                    .map(|(index, _)| index)
                    .collect()
            }
            Find::Text(want) => {
                let hits: Vec<usize> = nodes
                    .iter()
                    .enumerate()
                    .filter(|(index, node)| {
                        within(*index) && (&norm(&node.text) == want || &norm(&node.name) == want)
                    })
                    .map(|(index, _)| index)
                    .collect();
                hits.iter()
                    .copied()
                    .filter(|index| !hits.iter().any(|other| inside(nodes, *other, *index)))
                    .collect()
            }
        }
    }

    fn origin(&self, nodes: &[Node], page: Option<usize>) -> (i32, i32) {
        page.and_then(|index| nodes.get(index))
            .and_then(|node| self.bus.extents(node).ok())
            .map_or((0, 0), |(x, y, _, _)| (x, y))
    }

    fn text_of(nodes: &[Node], index: usize) -> String {
        let Some(node) = nodes.get(index) else {
            return String::new();
        };
        if node.role != "document web" {
            let own = norm(&node.text);
            let name = norm(&node.name);
            if !own.is_empty() {
                return own;
            }
            if !name.is_empty() {
                return name;
            }
        }
        let mut seen: Vec<String> = Vec::new();
        for (other, inner) in nodes.iter().enumerate() {
            if !inner.showing() || !inside(nodes, other, index) {
                continue;
            }
            for piece in [norm(&inner.name), norm(&inner.text)] {
                if !piece.is_empty() && !seen.contains(&piece) {
                    seen.push(piece);
                }
            }
        }
        seen.join("\n")
    }

    fn enabled(node: &Node) -> bool {
        node.has(STATE_ENABLED) && node.has(STATE_SENSITIVE)
    }

    fn rect(&self, node: &Node, origin: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
        self.bus
            .extents(node)
            .ok()
            .map(|(x, y, w, h)| (x - origin.0, y - origin.1, w, h))
    }

    fn describe(&self, nodes: &[Node], index: usize, origin: (i32, i32)) -> Value {
        let Some(node) = nodes.get(index) else {
            return json!({});
        };
        let rect = self.rect(node, origin);
        let editable = matches!(node.role.as_str(), "entry" | "text" | "password text");
        let value = if editable {
            Value::String(node.text.replace('\u{fffc}', ""))
        } else {
            Value::Null
        };
        json!({
            "text": Self::text_of(nodes, index),
            "attrs": {
                "role": node.role,
                "aria-label": norm(&node.name),
                "aria-selected": node.has(STATE_SELECTED).to_string(),
                "aria-pressed": node.has(STATE_PRESSED).to_string(),
                "aria-checked": node.has(STATE_CHECKED).to_string(),
                "aria-expanded": node.has(STATE_EXPANDED).to_string(),
            },
            "visible": node.showing() && rect.is_some_and(|(_, _, w, h)| w > 0 && h > 0),
            "box": rect.map_or(Value::Null, |(x, y, w, h)| json!({"x": x, "y": y, "width": w, "height": h})),
            "state": {
                "checked": node.has(STATE_CHECKED) || node.has(STATE_PRESSED),
                "disabled": !Self::enabled(node),
                "value": value,
                "open": node.has(STATE_EXPANDED),
                "focused": node.has(STATE_FOCUSED),
            },
            "truncated": false,
        })
    }

    fn dom(&self, params: &Value, window: Option<&str>) -> Result<Value> {
        if params
            .get("styles")
            .and_then(Value::as_array)
            .is_some_and(|s| !s.is_empty())
        {
            return err(
                "computed style cannot be read on Linux: the accessibility tree carries no CSS",
            );
        }
        let find = find_of(params)?.ok_or_else(|| Error("dom needs a locator".into()))?;
        let nodes = self.nodes()?;
        let page = self.page(&nodes, window)?;
        let found = self.resolve(&nodes, page, &find);
        let origin = self.origin(&nodes, page);
        let all = params.get("all").and_then(Value::as_bool).unwrap_or(false);
        let take = if all { found.len() } else { found.len().min(1) };
        let matches: Vec<Value> = found
            .iter()
            .take(take)
            .map(|index| self.describe(&nodes, *index, origin))
            .collect();
        Ok(json!({"count": found.len(), "matches": matches}))
    }

    fn satisfied(
        &self,
        nodes: &[Node],
        page: Option<usize>,
        find: &Find,
        params: &Value,
    ) -> Result<bool> {
        let found = self.resolve(nodes, page, find);
        let first = found.first().and_then(|index| nodes.get(*index));
        let any_showing = found
            .iter()
            .any(|index| nodes.get(*index).is_some_and(Node::showing));
        let state = params
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("present");
        let compare = |have: String| match params.get("equals") {
            Some(want) => norm(&have) == norm(&want_text(want)),
            None => {
                params.get("nonEmpty").and_then(Value::as_bool) != Some(true)
                    || !norm(&have).is_empty()
            }
        };
        Ok(match state {
            "present" => !found.is_empty(),
            "absent" => found.is_empty(),
            "visible" => any_showing,
            "hidden" => !any_showing,
            "checked" => {
                let on = first.is_some_and(|n| n.has(STATE_CHECKED) || n.has(STATE_PRESSED));
                first.is_some()
                    && params
                        .get("equals")
                        .and_then(Value::as_bool)
                        .unwrap_or(true)
                        == on
            }
            "enabled" => {
                let on = first.is_some_and(Self::enabled);
                first.is_some()
                    && params
                        .get("equals")
                        .and_then(Value::as_bool)
                        .unwrap_or(true)
                        == on
            }
            "open" => {
                let on = first.is_some_and(|n| n.has(STATE_EXPANDED));
                first.is_some()
                    && params
                        .get("equals")
                        .and_then(Value::as_bool)
                        .unwrap_or(true)
                        == on
            }
            "value" => match found.first() {
                Some(index) => compare(
                    nodes
                        .get(*index)
                        .map(|n| n.text.replace('\u{fffc}', ""))
                        .unwrap_or_default(),
                ),
                None => false,
            },
            "text" => match found.first() {
                Some(index) => compare(Self::text_of(nodes, *index)),
                None => false,
            },
            "attribute" => {
                let Some(index) = found.first() else {
                    return Ok(false);
                };
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let described = self.describe(nodes, *index, (0, 0));
                let Some(have) = described["attrs"].get(name).and_then(Value::as_str) else {
                    return err(format!(
                        "attribute `{name}` cannot be read on Linux: the accessibility tree shows role, aria-label and the aria-checked, aria-pressed, aria-selected and aria-expanded states only"
                    ));
                };
                params
                    .get("equals")
                    .is_none_or(|want| want_text(want) == have)
            }
            other => return err(format!("wait state `{other}` is not known on Linux")),
        })
    }

    fn wait(&self, params: &Value, window: Option<&str>) -> Result<Value> {
        let finds: Vec<Find> = match params.get("anyOf").and_then(Value::as_array) {
            Some(list) => {
                let mut finds = Vec::new();
                for entry in list {
                    finds.push(
                        find_of(entry)?
                            .ok_or_else(|| Error("an anyOf entry needs a locator".into()))?,
                    );
                }
                finds
            }
            None => vec![find_of(params)?.ok_or_else(|| Error("wait needs a locator".into()))?],
        };
        let timeout = Duration::from_millis(
            params
                .get("timeoutMs")
                .and_then(Value::as_u64)
                .unwrap_or(10_000),
        );
        let interval = params
            .get("intervalMs")
            .and_then(Value::as_u64)
            .unwrap_or(POLL_MS)
            .clamp(20, 5_000);
        let started = Instant::now();
        let mut last = Value::Null;
        loop {
            let nodes = self.nodes()?;
            let page = self.page(&nodes, window)?;
            for (which, find) in finds.iter().enumerate() {
                match self.satisfied(&nodes, page, find, params) {
                    Ok(true) => {
                        return Ok(json!({
                            "matched": true,
                            "which": which,
                            "elapsedMs": started.elapsed().as_millis() as u64,
                        }))
                    }
                    Ok(false) => {}
                    Err(e) => last = Value::String(e.0),
                }
            }
            if started.elapsed() >= timeout {
                return Ok(json!({
                    "matched": false,
                    "which": -1,
                    "elapsedMs": started.elapsed().as_millis() as u64,
                    "error": last,
                }));
            }
            if !crate::process::is_alive(self.pid) {
                return err(format!("the app (pid {}) exited during the wait", self.pid));
            }
            sleep_ms(interval);
        }
    }

    fn point_of(&self, params: &Value, window: Option<&str>) -> Result<(i32, i32)> {
        let nodes = self.nodes()?;
        let page = self.page(&nodes, window)?;
        let Some(find) = find_of(params)? else {
            let origin = self.origin(&nodes, page);
            let read = |key: &str| {
                params
                    .get(key)
                    .and_then(Value::as_f64)
                    .ok_or_else(|| Error(format!("the order needs a locator or `{key}`")))
            };
            return Ok((
                origin.0 + read("x")?.round() as i32,
                origin.1 + read("y")?.round() as i32,
            ));
        };
        let found = self.resolve(&nodes, page, &find);
        let Some(node) = found.first().and_then(|index| nodes.get(*index)) else {
            return err(format!("{} matched no element", find.describe()));
        };
        if !node.showing() {
            if !self.bus.scroll_into_view(node) {
                return err(format!(
                    "{} is not on screen and could not be scrolled into view",
                    find.describe()
                ));
            }
            sleep_ms(POLL_MS);
        }
        let (x, y, w, h) = text_err(self.bus.extents(node))?;
        if w <= 0 || h <= 0 {
            return err(format!("{} has no size on screen", find.describe()));
        }
        Ok((x + w / 2, y + h / 2))
    }

    fn click(&self, params: &Value, window: Option<&str>) -> Result<Value> {
        let (x, y) = self.point_of(params, window)?;
        let button = match params.get("button").and_then(Value::as_str) {
            Some("right") => "3",
            Some("middle") => "2",
            _ => "1",
        };
        let count = params
            .get("count")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1);
        let held: Vec<String> = params
            .get("modifiers")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).map(x_key).collect())
            .unwrap_or_default();
        let (xs, ys, repeat) = (x.to_string(), y.to_string(), count.to_string());
        let mut args: Vec<&str> = vec!["mousemove", &xs, &ys];
        for key in &held {
            args.extend(["keydown", key.as_str()]);
        }
        args.extend(["click", "--repeat", &repeat, "--delay", "60", button]);
        for key in held.iter().rev() {
            args.extend(["keyup", key.as_str()]);
        }
        self.session.xdo(&args)?;
        Ok(json!({"ok": true, "x": x, "y": y}))
    }

    fn pointer_move(&self, params: &Value, window: Option<&str>) -> Result<Value> {
        let (x, y) = self.point_of(params, window)?;
        self.session
            .xdo(&["mousemove", &x.to_string(), &y.to_string()])?;
        Ok(json!({"ok": true}))
    }

    fn wheel(&self, params: &Value, window: Option<&str>) -> Result<Value> {
        let (x, y) = self.point_of(params, window)?;
        let dy = params.get("dy").and_then(Value::as_f64).unwrap_or(0.0);
        let dx = params.get("dx").and_then(Value::as_f64).unwrap_or(0.0);
        let (amount, button) = if dy.abs() >= dx.abs() {
            (dy, if dy >= 0.0 { "5" } else { "4" })
        } else {
            (dx, if dx >= 0.0 { "7" } else { "6" })
        };
        let clicks = ((amount.abs() / 120.0).ceil() as u32)
            .clamp(1, 60)
            .to_string();
        self.session.xdo(&[
            "mousemove",
            &x.to_string(),
            &y.to_string(),
            "click",
            "--repeat",
            &clicks,
            "--delay",
            "10",
            button,
        ])?;
        Ok(json!({"ok": true}))
    }

    fn window_id(&self) -> Result<String> {
        let listed =
            self.session
                .xdo(&["search", "--onlyvisible", "--pid", &self.pid.to_string()])?;
        let mut best: Option<(i64, String)> = None;
        for id in listed.split_whitespace() {
            let (_, _, w, h) = self.geometry(id)?;
            let area = w * h;
            if best.as_ref().is_none_or(|(largest, _)| area > *largest) {
                best = Some((area, id.to_owned()));
            }
        }
        best.map(|(_, id)| id)
            .ok_or_else(|| Error(format!("{} has no visible window", self.app)))
    }

    fn geometry(&self, id: &str) -> Result<(i64, i64, i64, i64)> {
        let shape = self.session.xdo(&["getwindowgeometry", "--shell", id])?;
        let read = |key: &str| {
            shape
                .lines()
                .find_map(|line| line.strip_prefix(key))
                .and_then(|value| value.trim().parse::<i64>().ok())
                .unwrap_or(0)
        };
        Ok((read("X="), read("Y="), read("WIDTH="), read("HEIGHT=")))
    }

    fn page_size(&self, window: Option<&str>) -> Result<(i64, i64)> {
        let nodes = self.nodes()?;
        let page = self
            .page(&nodes, window)?
            .and_then(|index| nodes.get(index))
            .ok_or_else(|| Error(format!("{} shows no page", self.app)))?;
        let (_, _, w, h) = text_err(self.bus.extents(page))?;
        Ok((i64::from(w.max(0)), i64::from(h.max(0))))
    }

    fn set_viewport(&self, params: &Value, window: Option<&str>) -> Result<Value> {
        let read = |key: &str| {
            params
                .get(key)
                .and_then(Value::as_i64)
                .filter(|n| *n > 0)
                .ok_or_else(|| Error(format!("set_viewport needs a positive {key}")))
        };
        let (width, height) = (read("width")?, read("height")?);
        let id = self.window_id()?;
        let before = self.page_size(window)?;
        let (_, _, outer_w, outer_h) = self.geometry(&id)?;
        let (chrome_w, chrome_h) = (outer_w - before.0, outer_h - before.1);
        self.session.xdo(&[
            "windowsize",
            "--sync",
            &id,
            &(width + chrome_w).to_string(),
            &(height + chrome_h).to_string(),
        ])?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut size = self.page_size(window)?;
        while size != (width, height) && Instant::now() < deadline {
            sleep_ms(POLL_MS);
            size = self.page_size(window)?;
        }
        Ok(json!({
            "settled": true,
            "placementTimedOut": false,
            "innerWidth": size.0,
            "innerHeight": size.1,
        }))
    }

    fn focus(&self) -> Result<Value> {
        let id = self.window_id()?;
        self.session.xdo(&["windowfocus", "--sync", &id])?;
        Ok(json!({"ok": true, "focused": true}))
    }

    fn ax(&self, params: &Value, window: Option<&str>) -> Result<Value> {
        if let Some(target) = params.get("target").and_then(Value::as_str) {
            return err(format!(
                "ax target `{target}` cannot be resolved on Linux: native-window labels and selectors are not in the accessibility tree"
            ));
        }
        let nodes = self.nodes()?;
        let page = self.page(&nodes, window)?;
        let origin = self.origin(&nodes, page);
        let frame = nodes.iter().find(|node| node.role == "frame");
        let listed: Vec<Value> = nodes
            .iter()
            .enumerate()
            .filter(|(index, node)| {
                node.showing() && page.is_some_and(|page| inside(&nodes, *index, page))
            })
            .map(|(_, node)| {
                json!({
                    "role": node.role,
                    "name": norm(node.label()),
                    "rect": self.rect(node, origin).map_or(Value::Null, |(x, y, w, h)| json!({"x": x, "y": y, "width": w, "height": h})),
                    "disabled": !Self::enabled(node),
                    "checked": node.has(STATE_CHECKED),
                })
            })
            .collect();
        Ok(json!({
            "nodes": listed,
            "truncated": false,
            "visible": frame.is_some_and(Node::showing),
            "frame": frame.and_then(|f| self.bus.extents(f).ok()).map_or(Value::Null, |(x, y, w, h)| json!({"x": x, "y": y, "width": w, "height": h})),
        }))
    }

    fn screenshot(&self, params: &Value) -> Result<Value> {
        if params
            .get("mask")
            .and_then(Value::as_array)
            .is_some_and(|m| !m.is_empty())
        {
            return err("a masked screenshot cannot be taken on Linux: masks are selectors, and the accessibility tree has none");
        }
        if let Some(target) = params.get("target").and_then(Value::as_str) {
            return err(format!(
                "screenshot target `{target}` cannot be resolved on Linux; capture the window"
            ));
        }
        let id = self.window_id()?;
        let png = self
            .session
            .tool("import", &["-window".to_string(), id, "png:-".to_string()])?;
        Ok(json!({"data": base64(&png), "masked": 0}))
    }

    /// Answers one owner-door order with the owner door's reply shape.
    pub fn order(&self, method: &str, params: &Value) -> Result<Value> {
        let window = params
            .get("window")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|w| !w.is_empty());
        match method {
            "health" => Ok(json!({
                "app": self.app,
                "version": "",
                "ownerSession": true,
                "protocol": rightkit_control::PROTOCOL,
                "backend": "linux-accessibility",
                "pid": self.pid,
            })),
            "dom" => self.dom(params, window),
            "wait" => self.wait(params, window),
            "click" => self.click(params, window),
            "move" => self.pointer_move(params, window),
            "wheel" => self.wheel(params, window),
            "key" => {
                let spec = params
                    .get("key")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error("key needs a key".into()))?;
                self.session.xdo(&["key", "--clearmodifiers", &x_key(spec)])?;
                Ok(json!({"ok": true}))
            }
            "type" => {
                let text = params
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error("type needs text".into()))?;
                self.session.xdo(&["type", "--delay", "8", "--", text])?;
                Ok(json!({"ok": true}))
            }
            "focus" => self.focus(),
            "ax" => self.ax(params, window),
            "screenshot" => self.screenshot(params),
            "set_viewport" => self.set_viewport(params, window),
            "timing" => err("page timings cannot be read on Linux: they come from the page, not the accessibility tree"),
            other => err(format!(
                "the order `{other}` has no Linux backend: Linux drives the page through the accessibility tree and real input only"
            )),
        }
    }
}

fn inside(nodes: &[Node], index: usize, ancestor: usize) -> bool {
    let mut cursor = nodes.get(index).and_then(|node| node.parent);
    while let Some(parent) = cursor {
        if parent == ancestor {
            return true;
        }
        cursor = nodes.get(parent).and_then(|node| node.parent);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_pads_like_the_standard_alphabet() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn a_css_selector_is_refused_by_name_and_the_page_words_are_kept() {
        let refused = find_of(&json!({"selector": ".composer button"}))
            .err()
            .map(|e| e.0);
        assert!(
            refused.is_some_and(|m| m.contains(".composer button") && m.contains("role and name"))
        );
        assert!(matches!(
            find_of(&json!({"selector": "body"})),
            Ok(Some(Find::Page))
        ));
        assert!(matches!(
            find_of(&json!({"selector": "#root *"})),
            Ok(Some(Find::Content))
        ));
    }

    #[test]
    fn a_role_locator_keeps_its_normalised_name() {
        let found = find_of(&json!({"role": {"role": "button", "name": " Agree  & continue "}}));
        assert!(
            matches!(found, Ok(Some(Find::Role(role, Some(name)))) if role == "button" && name == "Agree & continue")
        );
    }

    #[test]
    fn key_specs_become_x_key_names() {
        assert_eq!(x_key("ctrl+shift+K"), "ctrl+shift+K");
        assert_eq!(x_key("Enter"), "Return");
        assert_eq!(x_key("cmd+ArrowDown"), "super+Down");
    }

    #[test]
    fn aria_roles_map_to_tree_roles() {
        assert_eq!(tree_roles("button"), vec!["push button", "toggle button"]);
        assert_eq!(tree_roles("checkbox"), vec!["check box"]);
        assert_eq!(tree_roles("heading"), vec!["heading"]);
    }
}
