//! The level meter of a setup microphone step: the saved-microphone rule over the capture device
//! list, the meter's events as renderer events, and the host's wording for a start refusal.
//!
//! The application keeps the command entry points, the [`MicMeter`] owner, the event names and
//! every word the user reads.

use std::sync::Arc;

use rightkit_audio::capture::DeviceInfo;
use rightkit_audio::setup::mic_devices::{resolve_saved_device, SavedDeviceChoice};
use rightkit_audio::setup::mic_meter::{
    MeterConfig, MeterEvent, MeterStartError, MeterStatus, MicMeter,
};
use rightkit_dictation_core::mic_selection::{resolve_mic_selection, MicDeviceSnapshot};
use serde_json::{json, Value};

/// The renderer event names of the meter.
#[derive(Clone, Copy)]
pub struct MeterEventNames {
    pub level: &'static str,
    pub status: &'static str,
    pub error: &'static str,
}

/// The words of the meter.
#[derive(Clone, Copy)]
pub struct MeterLabels {
    /// Capture failed for good; a failing outcome is appended in parentheses.
    pub capture_unavailable: &'static str,
    /// Prefix of the refusal of a saved microphone that is not present.
    pub saved_unavailable: &'static str,
    pub closed: &'static str,
    pub reentrant_start: &'static str,
    pub enumerate_failed: &'static str,
    pub open_failed: &'static str,
    /// Prefix of the refusal when the capture thread could not be spawned.
    pub spawn_failed: &'static str,
}

/// The device id of the saved microphone setting; `None` selects the default device. A saved
/// microphone that is not present is refused with `"{unavailable_prefix}: {name}"`.
pub fn resolve_device(
    saved: Option<&str>,
    devices: &[DeviceInfo],
    unavailable_prefix: &str,
) -> Result<Option<usize>, String> {
    resolve_saved_device(
        saved,
        devices,
        |device| MicDeviceSnapshot {
            id: device.id,
            name: device.name.clone(),
            is_default: device.is_default,
            platform_id: device.platform_id.clone(),
        },
        |saved, snapshots| {
            let selection = resolve_mic_selection(saved, snapshots);
            SavedDeviceChoice {
                device_id: selection.device_id,
                fallback: selection.fallback,
                label: selection.label,
            }
        },
        unavailable_prefix,
    )
}

/// The renderer event of a meter event.
pub fn event_payload(
    event: MeterEvent,
    names: &MeterEventNames,
    labels: &MeterLabels,
) -> (&'static str, Value) {
    match event {
        MeterEvent::Level(level) => (names.level, json!({ "level": level })),
        MeterEvent::Status(status) => (names.status, json!({ "status": status.as_str() })),
        MeterEvent::Error { detail } => {
            let message = match detail {
                Some(outcome) => format!("{} ({outcome})", labels.capture_unavailable),
                None => labels.capture_unavailable.to_string(),
            };
            (names.error, json!({ "message": message }))
        }
    }
}

/// The payload for a renderer that reads levels and states only: an error event is reported to
/// `sink` and becomes the `unavailable` status, every other payload is unchanged.
pub fn channel_payload(
    name: &str,
    payload: &Value,
    names: &MeterEventNames,
    sink: fn(&str, &str),
) -> Value {
    if name != names.error {
        return payload.clone();
    }
    sink("onboarding_mic_meter_failed", &payload.to_string());
    json!({ "status": MeterStatus::Unavailable.as_str() })
}

/// The error text of a meter that did not start.
pub fn start_error_text(error: MeterStartError, labels: &MeterLabels) -> String {
    match error {
        MeterStartError::Closed => labels.closed.to_string(),
        MeterStartError::ReentrantStart => labels.reentrant_start.to_string(),
        MeterStartError::EnumerateDevices => labels.enumerate_failed.to_string(),
        MeterStartError::DeviceUnavailable(message) => message,
        MeterStartError::OpenFailed => labels.open_failed.to_string(),
        MeterStartError::SpawnFailed(error) => format!("{}: {error}", labels.spawn_failed),
    }
}

/// Start `meter` for `epoch` (from [`MicMeter::begin`]) on the saved microphone. `emit` sends one
/// renderer event; a failed send is reported to `sink`. Blocking: run it off the async runtime.
pub fn start(
    meter: &MicMeter,
    epoch: u64,
    config: MeterConfig,
    saved: Option<&str>,
    names: MeterEventNames,
    labels: MeterLabels,
    emit: impl Fn(&str, &Value) -> Result<(), String> + Send + Sync + 'static,
    sink: fn(&str, &str),
) -> Result<(), String> {
    meter
        .start(
            epoch,
            config,
            |devices| resolve_device(saved, devices, labels.saved_unavailable),
            Arc::new(move |event| {
                let (name, payload) = event_payload(event, &names, &labels);
                if let Err(error) = emit(name, &payload) {
                    sink("onboarding_mic_emit_failed", &format!("{name}: {error}"));
                }
            }),
        )
        .map_err(|error| start_error_text(error, &labels))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: MeterEventNames = MeterEventNames {
        level: "level",
        status: "status",
        error: "error",
    };
    const LABELS: MeterLabels = MeterLabels {
        capture_unavailable: "no capture",
        saved_unavailable: "saved gone",
        closed: "closed",
        reentrant_start: "reentrant",
        enumerate_failed: "enumerate",
        open_failed: "open",
        spawn_failed: "spawn",
    };

    #[test]
    fn events_carry_the_hosts_names_and_words() {
        assert_eq!(
            event_payload(MeterEvent::Level(0.5), &NAMES, &LABELS),
            ("level", json!({ "level": 0.5 }))
        );
        assert_eq!(
            event_payload(MeterEvent::Status(MeterStatus::NoSignal), &NAMES, &LABELS),
            ("status", json!({ "status": "no_signal" }))
        );
        let failed = MeterEvent::Error {
            detail: Some("stream_error".to_string()),
        };
        assert_eq!(
            event_payload(failed, &NAMES, &LABELS),
            ("error", json!({ "message": "no capture (stream_error)" }))
        );
        assert_eq!(
            event_payload(MeterEvent::Error { detail: None }, &NAMES, &LABELS),
            ("error", json!({ "message": "no capture" }))
        );
    }

    #[test]
    fn a_channel_reads_an_error_as_the_unavailable_status() {
        let sink = |_: &str, _: &str| {};
        assert_eq!(
            channel_payload("level", &json!({ "level": 0.5 }), &NAMES, sink),
            json!({ "level": 0.5 })
        );
        assert_eq!(
            channel_payload("error", &json!({ "message": "gone" }), &NAMES, sink),
            json!({ "status": "unavailable" })
        );
    }

    #[test]
    fn start_refusals_are_worded_by_the_host() {
        assert_eq!(start_error_text(MeterStartError::Closed, &LABELS), "closed");
        assert_eq!(
            start_error_text(MeterStartError::SpawnFailed("os".into()), &LABELS),
            "spawn: os"
        );
        assert_eq!(
            start_error_text(MeterStartError::DeviceUnavailable("x".into()), &LABELS),
            "x"
        );
    }

    #[test]
    fn a_missing_saved_microphone_is_refused_and_no_setting_is_the_default() {
        let refused = resolve_device(Some("Desk mic"), &[], "saved gone");
        assert!(refused.is_err_and(|error| error.starts_with("saved gone: ")));
        assert_eq!(resolve_device(None, &[], "saved gone"), Ok(None));
    }
}
