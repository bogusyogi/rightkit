//! Window-host crash capture and the native renderer-error sink. Reports stay local; no uploader is
//! installed. Caller policy runs before the owner's redaction/rate gate.
//!
//! The command itself is [`crate::crash_commands::rightkit_crash_window_error`], which takes this
//! service's path while one is registered ([`crate::crash_commands::crash_route`]).
use std::path::Path;
use std::sync::Arc;

use rightkit_app_settings::{Error as SettingsError, Schema, Store, StoreOptions};
use rightkit_crash::{
    install_process_hook, set_recording_enabled, CrashConfig, ProcessKind, WindowErrorGate,
    WindowErrorReport,
};
use serde::{Deserialize, Serialize};
use tauri::{Manager, Webview, Wry};

use super::{managed, HostError, ServiceId};
use crate::caller_gate;
use crate::crash_commands::CrashSink;

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
struct CrashSettings {
    enabled: bool,
}

impl Default for CrashSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// Installs the window process's crash hook under the on/off choice stored at `settings_path` (a
/// settings document of namespace `namespace`; recording is on until it says otherwise) and returns
/// `config` for [`CrashHostService::new`]. A document that cannot be opened installs nothing.
pub fn install_window_crash_capture(
    settings_path: &Path,
    namespace: &str,
    config: CrashConfig,
) -> Result<CrashConfig, SettingsError> {
    set_recording_enabled(open_settings(settings_path, namespace)?.get().enabled);
    install_process_hook(ProcessKind::Window, config.clone());
    Ok(config)
}

fn open_settings(path: &Path, namespace: &str) -> Result<Store<CrashSettings>, SettingsError> {
    Store::open_path(path, StoreOptions::new(Schema::new(namespace, 1)))
}

pub struct CrashHostService {
    sink: CrashSink,
}

impl CrashHostService {
    pub fn new(config: CrashConfig) -> Self {
        Self {
            sink: CrashSink::new(config, WindowErrorGate::default()),
        }
    }

    pub fn with_gate(self, gate: WindowErrorGate) -> Self {
        Self {
            sink: self.sink.with_gate(gate),
        }
    }

    /// No path or recording-consent state is returned to the renderer.
    pub fn record(&self, report: WindowErrorReport) {
        self.sink.record(report);
    }
}

/// Resolve native caller policy before returning the recording service.
pub(crate) fn crash_service(
    webview: &Webview<Wry>,
    action: &str,
) -> Result<Arc<CrashHostService>, HostError> {
    let host = managed(webview.app_handle())?;
    let caller = caller_gate::gather(webview)?;
    host.service_for(ServiceId::CRASH, action, &caller.facts())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_recording_is_on_until_the_stored_choice_says_off() -> Result<(), String> {
        let root = tempfile::tempdir().map_err(|e| e.to_string())?;
        let path = root.path().join("crash-settings.json");
        let open = || open_settings(&path, "sample-crash").map_err(|e| e.to_string());
        assert!(open()?.get().enabled);
        open()?
            .update(|settings| {
                settings.enabled = false;
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        assert!(!open()?.get().enabled);
        Ok(())
    }
}
