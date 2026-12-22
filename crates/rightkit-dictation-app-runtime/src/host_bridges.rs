//! The process-wide hooks a dictation app installs before anything records or logs: media control
//! reporting into the shared telemetry log, and the telemetry settings the host provides.

use rightkit_dictation_telemetry::{telemetry, TelemetrySettings};

/// Give media control its event sink (and, on macOS, the embedded backend) and telemetry its
/// settings provider. Call once, at process start; a hook that was already set is logged.
pub fn install_media_and_telemetry_bridges(settings: fn() -> TelemetrySettings) {
    note_already_installed(
        "media_control_event_sink",
        rightkit_media_control::set_event_sink(telemetry::log_message),
    );
    #[cfg(target_os = "macos")]
    note_already_installed(
        "media_control_backend",
        rightkit_media_control::install_backend(rightkit_media_control::mac::MacBackend::embedded()),
    );
    note_already_installed(
        "telemetry_settings_provider",
        rightkit_dictation_telemetry::install_settings_provider(settings),
    );
}

/// Log `host_install_already_set` for the hook `what` when `installed` is false.
pub fn note_already_installed(what: &str, installed: bool) {
    note(what, installed, telemetry::log_message);
}

fn note(what: &str, installed: bool, sink: fn(&str, &str)) {
    if !installed {
        sink("host_install_already_set", what);
    }
}

#[cfg(test)]
mod tests {
    use super::note;
    use std::sync::Mutex;

    static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn sink(event: &str, detail: &str) {
        LOG.lock().unwrap().push(format!("{event} {detail}"));
    }

    #[test]
    fn only_a_hook_that_was_already_set_is_logged() {
        note("first", true, sink);
        note("second", false, sink);
        assert_eq!(
            LOG.lock().unwrap().as_slice(),
            ["host_install_already_set second"]
        );
    }
}
