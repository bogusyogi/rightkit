//! Which microphone the "system default" setting records from. One owner for every opener.
//!
//! A Bluetooth input endpoint runs the hands-free/call profile, which records far worse than a
//! built-in or wired microphone. So when the system default input is Bluetooth and a better
//! microphone is present, that one is used. A microphone the user picked by name never comes
//! here. A replacement that does not open, errors or gives no frames, or whose finished recording
//! is nothing but exact zeros, is dropped
//! ([`give_up_input_replacement`]) until the default changes, a device comes or goes, or
//! [`GIVEN_UP_FOR`] has passed. While a Mac laptop's lid is closed, its internal microphone is
//! switched off, so it is never a replacement; one in the headphone jack still is.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::device::{
    input_data_source, lid_closed, CaptureFormFactor, CaptureTransport, DeviceInfo,
};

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

/// How long a failed replacement stays unused when nothing else changes.
const GIVEN_UP_FOR: Duration = Duration::from_secs(5 * 60);
/// A shorter recording of exact zeros proves nothing.
const SILENT_SECS: usize = 2;

/// Whether a finished recording held nothing but exact zeros (a closed lid, a muted microphone).
/// Judge only a finished one: zeros are frames, and never a reason to switch during use.
pub fn is_silent_recording(samples: &[f32], rate: u32) -> bool {
    samples.len() >= rate as usize * SILENT_SECS && samples.iter().all(|sample| *sample == 0.0)
}

/// Open the chosen input; a replacement that does not open gives way to the default in this call.
/// `open` is told whether to open the system default itself; it then records the give-up
/// ([`give_up_input_replacement`]).
pub fn open_or_fall_back<T, E>(
    replaced: bool,
    mut open: impl FnMut(bool) -> Result<T, E>,
) -> Result<T, E> {
    match open(false) {
        Err(_) if replaced => open(true),
        opened => opened,
    }
}

/// Lower is better; `None` is never chosen in place of the default.
fn replacement_rank(device: &DeviceInfo) -> Option<(u8, u8)> {
    let class = match device.transport {
        // A headset on a built-in bus may be a wireless one routed through the audio chip.
        CaptureTransport::BuiltIn if device.form_factor != CaptureFormFactor::Headset => 0,
        // A cabled headset on the audio codec comes last.
        CaptureTransport::Wired if device.form_factor == CaptureFormFactor::Headset => 2,
        CaptureTransport::Usb | CaptureTransport::Wired => 1,
        _ => return None,
    };
    let usable = device.platform_id.is_some()
        && device.native_rate > 0
        && device.form_factor != CaptureFormFactor::Other;
    let kind = u8::from(device.form_factor != CaptureFormFactor::Microphone);
    usable.then_some((class, kind))
}

/// Whether a built-in input is the headphone jack rather than the laptop's own microphone: Apple
/// silicon names it in the UID, older Macs in the input data source.
fn on_headphone_jack(device: &DeviceInfo, data_source: impl Fn(&str) -> Option<u32>) -> bool {
    device.platform_id.as_deref().is_some_and(|uid| {
        uid.contains("HeadphoneInput")
            || data_source(uid).is_some_and(|source| {
                [u32::from_be_bytes(*b"emic"), u32::from_be_bytes(*b"line")].contains(&source)
            })
    })
}

/// The input the default setting records from. `kept_default` is the platform id of a default
/// headset whose replacement failed: while it is still the default it is used as it is.
pub fn choose_default_input<'a>(
    devices: &'a [DeviceInfo],
    kept_default: Option<&str>,
) -> Option<(&'a DeviceInfo, DefaultInputReason)> {
    if FOLLOW_SYSTEM.load(std::sync::atomic::Ordering::Acquire) {
        return system_input(devices);
    }
    choose(devices, kept_default, lid_closed(), input_data_source)
}

fn choose<'a>(
    devices: &'a [DeviceInfo],
    kept_default: Option<&str>,
    lid_closed: bool,
    data_source: impl Fn(&str) -> Option<u32>,
) -> Option<(&'a DeviceInfo, DefaultInputReason)> {
    let default = devices.iter().find(|device| device.is_default)?;
    let kept = kept_default.is_some() && default.platform_id.as_deref() == kept_default;
    if default.transport == CaptureTransport::Bluetooth && !kept {
        let better = devices
            .iter()
            .filter(|device| {
                !lid_closed
                    || device.transport != CaptureTransport::BuiltIn
                    || on_headphone_jack(device, &data_source)
            })
            .filter_map(|device| replacement_rank(device).map(|rank| (rank, device)))
            .min_by_key(|(rank, _)| *rank);
        if let Some((_, device)) = better {
            return Some((device, DefaultInputReason::DefaultHeadsetReplaced));
        }
    }
    Some((default, DefaultInputReason::SystemDefault))
}

struct GivenUp {
    headset: String,
    present: Vec<String>,
    at: Instant,
}

struct Replacement {
    /// The default headset the latest choice replaced, with the devices present then.
    replaced: Option<(String, Vec<String>)>,
    given_up: Option<GivenUp>,
}

fn present_devices(devices: &[DeviceInfo]) -> Vec<String> {
    let mut present: Vec<String> = devices
        .iter()
        .filter_map(|device| device.platform_id.clone())
        .collect();
    present.sort();
    present
}

impl Replacement {
    const fn new() -> Self {
        Self {
            replaced: None,
            given_up: None,
        }
    }

    fn choose<'a>(
        &mut self,
        devices: &'a [DeviceInfo],
        now: Instant,
        lid_closed: bool,
    ) -> Option<(&'a DeviceInfo, DefaultInputReason)> {
        let default = devices.iter().find(|device| device.is_default)?;
        let present = present_devices(devices);
        if self.given_up.as_ref().is_some_and(|given_up| {
            default.platform_id.as_deref() != Some(given_up.headset.as_str())
                || present != given_up.present
                || now.saturating_duration_since(given_up.at) >= GIVEN_UP_FOR
        }) {
            self.given_up = None;
        }
        let kept = self
            .given_up
            .as_ref()
            .map(|given_up| given_up.headset.as_str());
        let choice = choose(devices, kept, lid_closed, input_data_source)?;
        self.replaced = default
            .platform_id
            .clone()
            .filter(|_| choice.1 == DefaultInputReason::DefaultHeadsetReplaced)
            .map(|headset| (headset, present));
        Some(choice)
    }

    fn give_up(&mut self, now: Instant) -> bool {
        let Some((headset, present)) = self.replaced.take() else {
            return false;
        };
        self.given_up = Some(GivenUp {
            headset,
            present,
            at: now,
        });
        true
    }
}

static REPLACEMENT: Mutex<Replacement> = Mutex::new(Replacement::new());

/// A host may elect to follow the OS input exactly. Set this once at process startup,
/// before opening the picker, setup meter, calibration or a recording.
static FOLLOW_SYSTEM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn use_system_default_input() {
    FOLLOW_SYSTEM.store(true, std::sync::atomic::Ordering::Release);
}

fn system_input(devices: &[DeviceInfo]) -> Option<(&DeviceInfo, DefaultInputReason)> {
    devices
        .iter()
        .find(|device| device.is_default)
        .map(|device| (device, DefaultInputReason::SystemDefault))
}

/// Apply the host's input policy and its record of failed replacements.
pub fn default_input(devices: &[DeviceInfo]) -> Option<(&DeviceInfo, DefaultInputReason)> {
    if FOLLOW_SYSTEM.load(std::sync::atomic::Ordering::Acquire) {
        return system_input(devices);
    }
    REPLACEMENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .choose(devices, Instant::now(), lid_closed())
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
    REPLACEMENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .give_up(Instant::now())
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
        let (device, reason) = choose(devices, None, false, |_| None).expect("a default");
        (device.id, reason)
    }

    #[test]
    fn system_policy_keeps_the_selected_headset_even_with_a_built_in_mic() {
        let devices = [headset(), device(1, BuiltIn, Microphone, false)];
        let (input, reason) = system_input(&devices).expect("default headset");
        assert_eq!((input.id, reason), (0, SystemDefault));
        assert!(system_input(&devices[1..]).is_none());
        assert_eq!(chosen(&devices), (1, DefaultHeadsetReplaced));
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
        let last = [
            headset(),
            device(3, Wired, Headset, false),
            device(4, Usb, Headset, false),
        ];
        assert_eq!(chosen(&last), (4, DefaultHeadsetReplaced));
    }

    fn pick(state: &mut Replacement, devices: &[DeviceInfo], now: Instant) -> usize {
        state.choose(devices, now, false).expect("a default").0.id
    }

    #[test]
    fn giving_up_lasts_until_the_devices_change_or_time_passes() {
        let devices = [headset(), device(1, BuiltIn, Microphone, false)];
        let mut more = devices.to_vec();
        more.push(device(2, Usb, Microphone, false));
        let start = Instant::now();
        let mut state = Replacement::new();
        assert!(!state.give_up(start));
        assert_eq!(pick(&mut state, &devices, start), 1);
        assert!(state.give_up(start));
        assert_eq!(pick(&mut state, &devices, start), 0);
        assert!(!state.give_up(start));
        assert_eq!(pick(&mut state, &more, start), 1);
        assert!(state.give_up(start));
        assert_eq!(pick(&mut state, &more, start + GIVEN_UP_FOR / 2), 0);
        assert_eq!(pick(&mut state, &more, start + GIVEN_UP_FOR), 1);
    }

    #[test]
    fn only_a_long_enough_recording_of_nothing_but_zeros_is_silent() {
        assert!(is_silent_recording(&[0.0; 200], 100));
        assert!(!is_silent_recording(&[0.0; 199], 100));
        let mut spoke_late = [0.0; 400];
        spoke_late[399] = 1e-6;
        assert!(!is_silent_recording(&spoke_late, 100));
    }

    #[test]
    fn a_replacement_that_does_not_open_gives_way_in_the_same_call() {
        let open = |use_default: bool| {
            if use_default {
                Ok("default")
            } else {
                Err("busy")
            }
        };
        assert_eq!(open_or_fall_back(true, open), Ok("default"));
        assert_eq!(open_or_fall_back(false, open), Err("busy"));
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
    fn a_closed_lid_rules_out_the_internal_microphone_but_not_the_jack() {
        let closed = |devices: &[DeviceInfo], source: &[u8; 4]| {
            let source = u32::from_be_bytes(*source);
            let (device, reason) =
                choose(devices, None, true, |_| Some(source)).expect("a default");
            (device.id, reason)
        };
        let internal = device(1, BuiltIn, CaptureFormFactor::Unknown, false);
        let usb = device(2, Usb, CaptureFormFactor::Unknown, false);
        let with_usb = [headset(), internal.clone(), usb];
        assert_eq!(chosen(&with_usb), (1, DefaultHeadsetReplaced));
        assert_eq!(closed(&with_usb, b"imic"), (2, DefaultHeadsetReplaced));
        assert_eq!(closed(&with_usb[..2], b"imic"), (0, SystemDefault));
        // Apple silicon: the jack is a device of its own.
        let mut jack = device(3, BuiltIn, CaptureFormFactor::Unknown, false);
        jack.platform_id = Some("BuiltInHeadphoneInputDevice".into());
        let with_jack = [headset(), internal.clone(), jack];
        assert_eq!(closed(&with_jack, b"imic"), (3, DefaultHeadsetReplaced));
        // Older Macs: one built-in device whose data source says what is plugged in.
        let shared = [headset(), internal];
        assert_eq!(closed(&shared, b"emic"), (1, DefaultHeadsetReplaced));
        assert_eq!(closed(&shared, b"line"), (1, DefaultHeadsetReplaced));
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
        let open = |kept| choose(&devices, Some(kept), false, |_| None).expect("a default");
        let (kept, reason) = open("id-0");
        assert_eq!((kept.id, reason), (0, SystemDefault));
        let other = open("id-9");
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
