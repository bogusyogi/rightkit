//! A live read-only view of another program's flat settings file, with typed reads.

use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::Value;

use crate::{open_published_state, Store};

/// Reads `settings.<key>` of the file `path` names, under schema `schema`. The file is opened on
/// first use and again while opening fails.
pub struct SettingsView {
    schema: &'static str,
    path: fn() -> PathBuf,
    default_off: &'static [&'static str],
    view: Mutex<Option<Store<Value>>>,
}

impl SettingsView {
    /// `default_off` names the switches that are off while unset; every other switch is on.
    pub const fn new(
        schema: &'static str,
        path: fn() -> PathBuf,
        default_off: &'static [&'static str],
    ) -> Self {
        Self {
            schema,
            path,
            default_off,
            view: Mutex::new(None),
        }
    }

    /// The setting, or `None` when it is unset, null or the file cannot be read.
    pub fn value(&self, key: &str) -> Option<Value> {
        let mut view = self.view.lock().unwrap_or_else(|e| e.into_inner());
        if view.is_none() {
            *view = open_published_state(&(self.path)(), self.schema)
                .ok()
                .flatten();
        }
        let value = view.as_ref()?.get()["settings"][key].clone();
        (!value.is_null()).then_some(value)
    }

    pub fn flag(&self, key: &str) -> bool {
        self.value(key)
            .and_then(|value| value.as_bool())
            .unwrap_or_else(|| !self.default_off.contains(&key))
    }

    /// A switch that is off until it is set to true, whatever `default_off` names.
    pub fn opted_in(&self, key: &str) -> bool {
        self.value(key)
            .and_then(|value| value.as_bool())
            .unwrap_or(false)
    }

    /// A finite number above zero, else `default`.
    pub fn number(&self, key: &str, default: f64) -> f64 {
        self.value(key)
            .and_then(|value| value.as_f64())
            .filter(|n| n.is_finite() && *n > 0.0)
            .unwrap_or(default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unread_setting_is_on_as_a_flag_but_not_opted_in() {
        let view = SettingsView::new("test-view", || PathBuf::from("no-such-settings.json"), &[]);
        assert!(view.flag("a"));
        assert!(!view.opted_in("a"));
    }
}
