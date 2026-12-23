//! Which microphone the "system default" setting records from. One owner for every opener.
//!
//! A Bluetooth input endpoint runs the hands-free/call profile, which records far worse than a
//! built-in or wired microphone. So when the system default input is Bluetooth and a better
//! microphone is present, that one is used. A microphone the user picked by name never comes
//! here. A replacement that does not open or gives no frames is dropped
//! ([`give_up_input_replacement`]) until the system default is no longer that headset.

use std::sync::{Mutex, PoisonError};

use super::device::{CaptureFormFactor, CaptureTransport, DeviceInfo};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DefaultInputReason {
    SystemDefault,
    DefaultHeadsetReplaced,
}

impl DefaultInputReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SystemDefault => "system_default",
            Self::DefaultHeadsetReplaced => "default_headset_replaced",
        }
    }
}

/// Lower is better; `None` is never chosen in place of the default.
fn replacement_rank(device: &DeviceInfo) -> Option<(u8, u8)> {
    let class = match device.transport {
        // A headset on a built-in bus may be a wireless one routed through the audio chip.
        CaptureTransport::BuiltIn if device.form_factor != CaptureFormFactor::Headset => 0,
        CaptureTransport::Usb | CaptureTransport::Wired => 1,
        _ => return None,
    };
    let usable = device.platform_id.is_some()
        && device.native_rate > 0
        && device.form_factor != CaptureFormFactor::Other;
    let kind = u8::from(device.form_factor != CaptureFormFactor::Microphone);
    usable.then_some((class, kind))
}

/// The input the default setting records from. `kept_default` is the platform id of a default
/// headset whose replacement failed: while it is still the default it is used as it is.
pub fn choose_default_input<'a>(
    devices: &'a [DeviceInfo],
    kept_default: Option<&str>,
) -> Option<(&'a DeviceInfo, DefaultInputReason)> {
    let default = devices.iter().find(|device| device.is_default)?;
    let kept = kept_default.is_some() && default.platform_id.as_deref() == kept_default;
    if default.transport == CaptureTransport::Bluetooth && !kept {
        let better = devices
            .iter()
            .filter_map(|device| replacement_rank(device).map(|rank| (rank, device)))
            .min_by_key(|(rank, _)| *rank);
        if let Some((_, device)) = better {
            return Some((device, DefaultInputReason::DefaultHeadsetReplaced));
        }
    }
    Some((default, DefaultInputReason::SystemDefault))
}

struct Replacement {
    /// The default headset the latest choice replaced.
    replaced: Option<String>,
    /// The default headset whose replacement failed.
    kept: Option<String>,
}

static REPLACEMENT: Mutex<Replacement> = Mutex::new(Replacement {
    replaced: None,
    kept: None,
});

/// [`choose_default_input`] with this process's record of failed replacements.
pub fn default_input(devices: &[DeviceInfo]) -> Option<(&DeviceInfo, DefaultInputReason)> {
    let mut state = REPLACEMENT.lock().unwrap_or_else(PoisonError::into_inner);
    let default = devices.iter().find(|device| device.is_default)?;
    if default.transport != CaptureTransport::Bluetooth {
        state.kept = None;
    }
    let choice = choose_default_input(devices, state.kept.as_deref())?;
    state.replaced = (choice.1 == DefaultInputReason::DefaultHeadsetReplaced)
        .then(|| default.platform_id.clone())
        .flatten();
    Some(choice)
}

/// The device id to open instead of the system default, when the default is replaced.
pub fn default_input_replacement(devices: &[DeviceInfo]) -> Option<usize> {
    default_input(devices)
        .filter(|(_, reason)| *reason == DefaultInputReason::DefaultHeadsetReplaced)
        .map(|(device, _)| device.id)
}

/// The replacement did not open or gave no audio: use the system default itself again.
/// Returns whether there was a replacement to give up, so a retry is worthwhile.
pub fn give_up_input_replacement() -> bool {
    let mut state = REPLACEMENT.lock().unwrap_or_else(PoisonError::into_inner);
    let headset = state.replaced.take();
    let gave_up = headset.is_some();
    if gave_up {
        state.kept = headset;
    }
    gave_up
}

#[cfg(test)]
mod tests {
    use super::DefaultInputReason::{DefaultHeadsetReplaced, SystemDefault};
    use super::*;
    use crate::capture::resolve_capture_route;
    use CaptureFormFactor::{Headset, Microphone, Other};
    use CaptureTransport::{Aggregate, Bluetooth, BuiltIn, Unknown, Usb, Virtual, Wired};

    fn device(
        id: usize,
        transport: CaptureTransport,
        form_factor: CaptureFormFactor,
        is_default: bool,
    ) -> DeviceInfo {
        DeviceInfo {
            id,
            name: format!("input {id}"),
            native_rate: 48_000,
            channels: 1,
            sample_format: "F32".into(),
            is_default,
            transport,
            form_factor,
            platform_id: Some(format!("id-{id}")),
        }
    }

    fn headset() -> DeviceInfo {
        device(0, Bluetooth, Headset, true)
    }

    fn chosen(devices: &[DeviceInfo]) -> (usize, DefaultInputReason) {
        let (device, reason) = choose_default_input(devices, None).expect("a default");
        (device.id, reason)
    }

    #[test]
    fn a_default_headset_gives_way_to_built_in_before_usb_and_wired() {
        let devices = [
            headset(),
            device(1, Usb, Microphone, false),
            device(2, BuiltIn, Microphone, false),
        ];
        assert_eq!(chosen(&devices), (2, DefaultHeadsetReplaced));
        assert_eq!(chosen(&devices[..2]), (1, DefaultHeadsetReplaced));
        let wired = [headset(), device(3, Wired, Headset, false)];
        assert_eq!(chosen(&wired), (3, DefaultHeadsetReplaced));
    }

    #[test]
    fn a_headset_with_nothing_better_is_used() {
        assert_eq!(chosen(&[headset()]), (0, SystemDefault));
        let poor = [
            headset(),
            device(1, Virtual, Microphone, false),
            device(2, Aggregate, Microphone, false),
            device(3, Unknown, Microphone, false),
            device(4, Bluetooth, Headset, false),
            device(5, BuiltIn, Other, false),
            device(6, BuiltIn, Headset, false),
        ];
        assert_eq!(chosen(&poor), (0, SystemDefault));
    }

    #[test]
    fn a_default_that_is_not_bluetooth_is_left_alone() {
        let devices = [
            device(0, Usb, Microphone, true),
            device(1, BuiltIn, Microphone, false),
        ];
        assert_eq!(chosen(&devices), (0, SystemDefault));
    }

    #[test]
    fn a_failed_replacement_keeps_the_headset_until_the_default_changes() {
        let devices = [headset(), device(1, BuiltIn, Microphone, false)];
        let (kept, reason) = choose_default_input(&devices, Some("id-0")).expect("a default");
        assert_eq!((kept.id, reason), (0, SystemDefault));
        let other = choose_default_input(&devices, Some("id-9")).expect("a default");
        assert_eq!(other.1, DefaultHeadsetReplaced);
    }

    #[test]
    fn a_microphone_picked_by_name_is_never_replaced() {
        let devices = [headset(), device(1, BuiltIn, Microphone, false)];
        let route = resolve_capture_route(Some("id-0"), &devices)
            .expect("present")
            .expect("a route");
        assert_eq!(route.platform_id.as_deref(), Some("id-0"));
    }

    #[test]
    fn a_headset_connecting_later_leaves_the_route_unchanged_after_one_choice() {
        let mut devices = [
            device(0, Bluetooth, Headset, false),
            device(1, BuiltIn, Microphone, true),
        ];
        assert_eq!(chosen(&devices), (1, SystemDefault));
        devices[0].is_default = true;
        devices[1].is_default = false;
        let first = resolve_capture_route(None, &devices).expect("default");
        let again = resolve_capture_route(None, &devices).expect("default");
        assert_eq!(first, again);
        let route = first.expect("a route");
        assert_eq!(route.platform_id.as_deref(), Some("id-1"));
        assert!(!route.uses_system_default);
    }
}
