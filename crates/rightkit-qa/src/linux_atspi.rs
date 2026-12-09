//! The AT-SPI accessibility bus, read over D-Bus: the tree of one process with role, name, text,
//! states and screen extents. Linux only; [`crate::linux_door`] is its one user.
use std::time::Duration;

use zbus::blocking::connection::Builder;
use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const TEXT: &str = "org.a11y.atspi.Text";
const COMPONENT: &str = "org.a11y.atspi.Component";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const REGISTRY: &str = "org.a11y.atspi.Registry";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_NODES: usize = 6000;
const MAX_TEXT: i32 = 20_000;

pub const STATE_CHECKED: u32 = 4;
pub const STATE_ENABLED: u32 = 8;
pub const STATE_EXPANDED: u32 = 10;
pub const STATE_FOCUSED: u32 = 12;
pub const STATE_PRESSED: u32 = 20;
pub const STATE_SELECTED: u32 = 23;
pub const STATE_SENSITIVE: u32 = 24;
pub const STATE_SHOWING: u32 = 25;

/// AT-SPI role numbers in order (`AtspiRole`); a web page answers `GetRole` and not `GetRoleName`.
const ROLE_NAMES: &[&str] = &[
    "invalid",
    "accelerator label",
    "alert",
    "animation",
    "arrow",
    "calendar",
    "canvas",
    "check box",
    "check menu item",
    "color chooser",
    "column header",
    "combo box",
    "date editor",
    "desktop icon",
    "desktop frame",
    "dial",
    "dialog",
    "directory pane",
    "drawing area",
    "file chooser",
    "filler",
    "focus traversable",
    "font chooser",
    "frame",
    "glass pane",
    "html container",
    "icon",
    "image",
    "internal frame",
    "label",
    "layered pane",
    "list",
    "list item",
    "menu",
    "menu bar",
    "menu item",
    "option pane",
    "page tab",
    "page tab list",
    "panel",
    "password text",
    "popup menu",
    "progress bar",
    "push button",
    "radio button",
    "radio menu item",
    "root pane",
    "row header",
    "scroll bar",
    "scroll pane",
    "separator",
    "slider",
    "spin button",
    "split pane",
    "status bar",
    "table",
    "table cell",
    "table column header",
    "table row header",
    "tearoff menu item",
    "terminal",
    "text",
    "toggle button",
    "tool bar",
    "tool tip",
    "tree",
    "tree table",
    "unknown",
    "viewport",
    "window",
    "extended",
    "header",
    "footer",
    "paragraph",
    "ruler",
    "application",
    "autocomplete",
    "edit bar",
    "embedded",
    "entry",
    "chart",
    "caption",
    "document frame",
    "heading",
    "page",
    "section",
    "redundant object",
    "form",
    "link",
    "input method window",
    "table row",
    "tree item",
    "document spreadsheet",
    "document presentation",
    "document text",
    "document web",
    "document email",
    "comment",
    "list box",
    "grouping",
    "image map",
    "notification",
    "info bar",
    "level bar",
    "title bar",
    "block quote",
    "audio",
    "video",
    "definition",
    "article",
    "landmark",
    "log",
    "marquee",
    "math",
    "rating",
    "timer",
    "static",
    "math fraction",
    "math root",
    "subscript",
    "superscript",
    "description list",
    "description term",
    "description value",
    "footnote",
    "content deletion",
    "content insertion",
    "mark",
    "suggestion",
    "push button menu",
];

#[derive(Debug, Clone)]
pub struct Node {
    pub dest: String,
    pub path: String,
    pub role: String,
    pub name: String,
    pub text: String,
    pub states: u64,
    pub depth: usize,
    pub parent: Option<usize>,
}

impl Node {
    pub fn has(&self, state: u32) -> bool {
        self.states & (1u64 << state) != 0
    }

    pub fn showing(&self) -> bool {
        self.has(STATE_SHOWING)
    }

    pub fn label(&self) -> &str {
        if self.name.is_empty() {
            &self.text
        } else {
            &self.name
        }
    }
}

pub struct Bus {
    bus: Connection,
}

const BUS_WAIT: Duration = Duration::from_secs(20);

fn fail<E: std::fmt::Display>(what: &str) -> impl FnOnce(E) -> String + '_ {
    move |error| format!("{what}: {error}")
}

impl Bus {
    /// Opens the accessibility bus that the session bus at `session_address` names. The
    /// accessibility bus is started on demand, so the first answer may take a moment.
    pub fn connect(session_address: &str) -> Result<Bus, String> {
        let session = Builder::address(session_address)
            .map_err(fail("parse the session bus address"))?
            .method_timeout(CALL_TIMEOUT)
            .build()
            .map_err(fail("open the session bus"))?;
        let started = std::time::Instant::now();
        let address: String = loop {
            let asked = session
                .call_method(
                    Some("org.a11y.Bus"),
                    "/org/a11y/bus",
                    Some("org.a11y.Bus"),
                    "GetAddress",
                    &(),
                )
                .map_err(|e| e.to_string())
                .and_then(|reply| {
                    reply
                        .body()
                        .deserialize::<String>()
                        .map_err(|e| e.to_string())
                });
            match asked {
                Ok(address) if !address.is_empty() => break address,
                Ok(_) | Err(_) if started.elapsed() < BUS_WAIT => {
                    std::thread::sleep(Duration::from_millis(200));
                }
                Ok(_) => return Err("the session bus named an empty accessibility bus address".into()),
                Err(e) => {
                    return Err(format!(
                        "the session bus has no accessibility bus (org.a11y.Bus, package at-spi2-core): {e}"
                    ))
                }
            }
        };
        let bus = Builder::address(address.as_str())
            .map_err(fail("parse the accessibility bus address"))?
            .method_timeout(CALL_TIMEOUT)
            .build()
            .map_err(fail("open the accessibility bus"))?;
        Ok(Bus { bus })
    }

    fn children(&self, dest: &str, path: &str) -> Result<Vec<(String, String)>, String> {
        let reply = self
            .bus
            .call_method(Some(dest), path, Some(ACCESSIBLE), "GetChildren", &())
            .map_err(fail("GetChildren"))?;
        let found: Vec<(String, OwnedObjectPath)> = reply
            .body()
            .deserialize()
            .map_err(fail("GetChildren reply"))?;
        Ok(found
            .into_iter()
            .map(|(dest, path)| (dest, path.as_str().to_owned()))
            .collect())
    }

    fn property(&self, dest: &str, path: &str, interface: &str, name: &str) -> Option<OwnedValue> {
        let reply = self
            .bus
            .call_method(
                Some(dest),
                path,
                Some(PROPERTIES),
                "Get",
                &(interface, name),
            )
            .ok()?;
        reply.body().deserialize::<OwnedValue>().ok()
    }

    fn role(&self, dest: &str, path: &str) -> String {
        let number = self
            .bus
            .call_method(Some(dest), path, Some(ACCESSIBLE), "GetRole", &())
            .ok()
            .and_then(|reply| reply.body().deserialize::<u32>().ok());
        if let Some(name) = number.and_then(|n| ROLE_NAMES.get(n as usize)) {
            return (*name).to_string();
        }
        self.bus
            .call_method(Some(dest), path, Some(ACCESSIBLE), "GetRoleName", &())
            .ok()
            .and_then(|reply| reply.body().deserialize::<String>().ok())
            .unwrap_or_default()
    }

    fn has_text(&self, dest: &str, path: &str) -> bool {
        self.bus
            .call_method(Some(dest), path, Some(ACCESSIBLE), "GetInterfaces", &())
            .ok()
            .and_then(|reply| reply.body().deserialize::<Vec<String>>().ok())
            .is_some_and(|interfaces| interfaces.iter().any(|name| name == TEXT))
    }

    fn states(&self, dest: &str, path: &str) -> u64 {
        let words = self
            .bus
            .call_method(Some(dest), path, Some(ACCESSIBLE), "GetState", &())
            .ok()
            .and_then(|reply| reply.body().deserialize::<Vec<u32>>().ok())
            .unwrap_or_default();
        let low = u64::from(words.first().copied().unwrap_or(0));
        let high = u64::from(words.get(1).copied().unwrap_or(0));
        low | (high << 32)
    }

    fn text(&self, dest: &str, path: &str) -> String {
        if !self.has_text(dest, path) {
            return String::new();
        }
        let count = self
            .property(dest, path, TEXT, "CharacterCount")
            .and_then(|value| i32::try_from(value).ok())
            .unwrap_or(0);
        if count <= 0 {
            return String::new();
        }
        self.bus
            .call_method(
                Some(dest),
                path,
                Some(TEXT),
                "GetText",
                &(0i32, count.min(MAX_TEXT)),
            )
            .ok()
            .and_then(|reply| reply.body().deserialize::<String>().ok())
            .unwrap_or_default()
    }

    pub fn process_of(&self, dest: &str) -> Option<u32> {
        self.bus
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetConnectionUnixProcessID",
                &(dest,),
            )
            .ok()
            .and_then(|reply| reply.body().deserialize::<u32>().ok())
    }

    pub fn application(&self, pid: u32) -> Result<Option<(String, String)>, String> {
        let apps = self.children(REGISTRY, ROOT)?;
        Ok(apps
            .into_iter()
            .find(|(dest, _)| self.process_of(dest) == Some(pid)))
    }

    pub fn snapshot(&self, pid: u32) -> Result<Vec<Node>, String> {
        let Some((dest, path)) = self.application(pid)? else {
            return Ok(Vec::new());
        };
        let mut nodes: Vec<Node> = Vec::new();
        let mut stack: Vec<(String, String, usize, Option<usize>)> = vec![(dest, path, 0, None)];
        while let Some((dest, path, depth, parent)) = stack.pop() {
            if nodes.len() >= MAX_NODES {
                return Err(format!(
                    "the accessibility tree has more than {MAX_NODES} nodes, so it cannot be read whole"
                ));
            }
            let name = self
                .property(&dest, &path, ACCESSIBLE, "Name")
                .and_then(|value| String::try_from(value).ok())
                .unwrap_or_default();
            let node = Node {
                role: self.role(&dest, &path),
                name,
                text: self.text(&dest, &path),
                states: self.states(&dest, &path),
                depth,
                parent,
                dest: dest.clone(),
                path: path.clone(),
            };
            let index = nodes.len();
            nodes.push(node);
            let mut kids = self.children(&dest, &path).unwrap_or_default();
            kids.reverse();
            for (kid_dest, kid_path) in kids {
                stack.push((kid_dest, kid_path, depth + 1, Some(index)));
            }
        }
        Ok(nodes)
    }

    pub fn extents(&self, node: &Node) -> Result<(i32, i32, i32, i32), String> {
        let reply = self
            .bus
            .call_method(
                Some(node.dest.as_str()),
                node.path.as_str(),
                Some(COMPONENT),
                "GetExtents",
                &(0u32,),
            )
            .map_err(fail("GetExtents"))?;
        reply
            .body()
            .deserialize::<(i32, i32, i32, i32)>()
            .map_err(fail("GetExtents reply"))
    }

    pub fn scroll_into_view(&self, node: &Node) -> bool {
        self.bus
            .call_method(
                Some(node.dest.as_str()),
                node.path.as_str(),
                Some(COMPONENT),
                "ScrollTo",
                &(6u32,),
            )
            .ok()
            .and_then(|reply| reply.body().deserialize::<bool>().ok())
            .unwrap_or(false)
    }
}
