//! The state a notch process publishes for its settings window: the document's shape, member order
//! and JSON writing. The setting names, values, limits and words are the host's.

use std::fmt::Display;

use crate::{push_json_named, push_json_string, push_json_strings};

/// Starts the last member, which changes on its own: the marker for a [`crate::StatePublisher`].
pub const NOTCH_STATE_LIVE_MARKER: &str = ",\"system\":";

/// The members of one JSON object, in the order they are written.
pub struct Members<'a> {
    out: &'a mut String,
    first: bool,
}

impl<'a> Members<'a> {
    fn open(out: &'a mut String) -> Self {
        out.push('{');
        Self { out, first: true }
    }

    fn name(&mut self, name: &str) {
        if !self.first {
            self.out.push(',');
        }
        self.first = false;
        push_json_string(self.out, name);
        self.out.push(':');
    }

    fn close(self) {
        self.out.push('}');
    }

    /// A number or a switch, as it displays.
    pub fn value(&mut self, name: &str, value: impl Display) {
        self.name(name);
        self.out.push_str(&value.to_string());
    }

    pub fn text(&mut self, name: &str, text: &str) {
        self.name(name);
        push_json_string(self.out, text);
    }

    /// The text, or `null`.
    pub fn optional(&mut self, name: &str, text: Option<&str>) {
        match text {
            Some(text) => self.text(name, text),
            None => self.raw(name, "null"),
        }
    }

    /// The text, or `unset` when there is none.
    pub fn text_or(&mut self, name: &str, text: Option<&str>, unset: &str) {
        self.text(name, text.unwrap_or(unset));
    }

    /// The stored word, or `default` when it is stored as empty.
    pub fn word_or(&mut self, name: &str, stored: &str, default: &str) {
        self.text(name, if stored.is_empty() { default } else { stored });
    }

    /// The text, or `null` when it is empty.
    pub fn nullable(&mut self, name: &str, text: &str) {
        self.optional(name, Some(text).filter(|text| !text.is_empty()));
    }

    pub fn list<S: AsRef<str>>(&mut self, name: &str, items: impl IntoIterator<Item = S>) {
        self.name(name);
        push_json_strings(self.out, items);
    }

    /// A value held in thousandths, as a fraction.
    pub fn per_mille(&mut self, name: &str, value: u16) {
        self.value(name, f64::from(value) / 1000.0);
    }

    /// JSON the host already holds.
    pub fn raw(&mut self, name: &str, json: &str) {
        self.name(name);
        self.out.push_str(json);
    }

    pub fn object(&mut self, name: &str, members: impl FnOnce(&mut Members<'_>)) {
        self.name(name);
        let mut object = Members::open(self.out);
        members(&mut object);
        object.close();
    }
}

/// A ring the notch can show, in the order it is shown.
#[derive(Clone, Debug)]
pub struct GaugeRow {
    pub id: String,
    pub name: String,
    pub glyph: String,
    pub connected: bool,
}

/// One OS permission and what the app needs it for now; none is required.
#[derive(Clone, Copy, Debug)]
pub struct PermissionRow<'a> {
    pub id: &'a str,
    pub status: &'a str,
    pub need: Option<&'a str>,
}

/// Everything the document holds beside its `settings` and `options`.
#[derive(Clone, Debug)]
pub struct NotchState<'a> {
    pub product: &'a str,
    pub platform: &'a str,
    pub version: &'a str,
    /// `(id, name)`.
    pub displays: Vec<(String, String)>,
    /// One JSON object per account.
    pub accounts: Vec<String>,
    pub gauges: Vec<GaugeRow>,
    pub provider_order: Vec<String>,
    pub permissions: Vec<PermissionRow<'a>>,
    pub launcher_status: Option<&'a str>,
    pub launcher_status_problem: bool,
    pub clipboard_count: usize,
    pub clipboard_bytes: u64,
    pub clipboard_status: &'a str,
    pub screenshot_status: &'a str,
    pub membrane: &'a str,
    /// `None` when the helper is not installed.
    pub membrane_binary: Option<String>,
    pub engine_service: &'a str,
    pub hub_process: &'a str,
    pub drive_alert_id: Option<&'a str>,
    /// JSON.
    pub window_management: &'a str,
    /// `(id, name)`.
    pub auto_quit_apps: Vec<(String, String)>,
    pub running_apps: Vec<(String, String)>,
    /// JSON.
    pub settings_hotkey: &'a str,
    /// JSON.
    pub updates: &'a str,
    /// JSON.
    pub system: &'a str,
}

impl NotchState<'_> {
    /// The document, ending with a newline.
    pub fn to_json(
        &self,
        settings: impl FnOnce(&mut Members<'_>),
        options: impl FnOnce(&mut Members<'_>),
    ) -> String {
        let mut out = String::with_capacity(4096);
        let mut root = Members::open(&mut out);
        root.value("schema", 1);
        root.text("product", self.product);
        root.text("platform", self.platform);
        root.text("version", self.version);
        root.object("settings", settings);
        root.object("options", options);
        root.name("displays");
        push_json_named(root.out, &self.displays);
        root.raw("accounts", &format!("[{}]", self.accounts.join(",")));
        let gauges: Vec<String> = self
            .gauges
            .iter()
            .enumerate()
            .map(|(order, gauge)| {
                let mut row = String::new();
                let mut members = Members::open(&mut row);
                members.text("id", &gauge.id);
                members.text("name", &gauge.name);
                members.text("glyph", &gauge.glyph);
                members.value("connected", gauge.connected);
                members.value("order", order);
                members.close();
                row
            })
            .collect();
        root.raw("gauges", &format!("[{}]", gauges.join(",")));
        root.list("providerOrder", &self.provider_order);
        let permissions: Vec<String> = self
            .permissions
            .iter()
            .map(|permission| {
                let mut row = String::new();
                let mut members = Members::open(&mut row);
                members.text("id", permission.id);
                members.text("status", permission.status);
                members.value("required", false);
                members.list("needs", permission.need);
                members.close();
                row
            })
            .collect();
        root.raw("permissions", &format!("[{}]", permissions.join(",")));
        root.raw("permissionErrors", "{}");
        root.optional("launcherStatus", self.launcher_status);
        root.value("launcherStatusProblem", self.launcher_status_problem);
        root.value("clipboardCount", self.clipboard_count);
        root.value("clipboardBytes", self.clipboard_bytes);
        root.nullable("clipboardStatus", self.clipboard_status);
        root.nullable("screenshotStatus", self.screenshot_status);
        root.text("membrane", self.membrane);
        root.object("membraneBinary", |binary| match &self.membrane_binary {
            Some(path) => binary.text("path", path),
            None => {
                binary.raw("path", "null");
                binary.text("reason", "not installed");
            }
        });
        root.text("engineService", self.engine_service);
        root.text("hubProcess", self.hub_process);
        root.optional("driveAlertID", self.drive_alert_id);
        root.raw("windowManagement", self.window_management);
        root.object("autoQuit", |auto_quit| {
            auto_quit.name("autoQuitApps");
            push_json_named(auto_quit.out, &self.auto_quit_apps);
            auto_quit.name("runningApps");
            push_json_named(auto_quit.out, &self.running_apps);
        });
        root.raw("settingsHotkey", self.settings_hotkey);
        root.raw("updates", self.updates);
        root.raw("system", self.system);
        root.close();
        out.push('\n');
        out
    }
}
