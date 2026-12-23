//! Which microphone the "system default" setting records from. One owner for every opener.
//!
//! A Bluetooth input endpoint runs the hands-free/call profile, which records far worse than a
//! built-in or wired microphone. So when the system default input is Bluetooth and a better
//! microphone is present, that one is used. A microphone the user picked by name never comes
//! here. A replacement that does not open or gives no frames is dropped
//! ([`give_up_input_replacement`]) until the default changes, a device comes or goes, or
//! [`GIVEN_UP_FOR`] has passed.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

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

/// How long a failed replacement stays unused when nothing else changes.
const GIVEN_UP_FOR: Duration = Duration::from_secs(5 * 60);
/// A stream polled for this long with nothing but exact zeros has failed.
const DEAD_AFTER: Duration = Duration::from_secs(3);
/// A longer pause between polls means the stream was not being listened to.
const POLL_GAP: Duration = Duration::from_secs(1);

/// Whether anything but exact digital zero arrived. Level is never judged: quiet is not failure.
pub fn has_signal(samples: &[f32]) -> bool {
    samples
        .iter()
        .any(|sample| sample.is_finite() && *sample != 0.0)
}

/// Watches a polled stream for no callbacks or exact zeros over [`DEAD_AFTER`].
#[derive(Clone, Copy, Debug)]
pub struct DeadInput {
    since: Instant,
    polled: Instant,
}

impl DeadInput {
    pub fn new(now: Instant) -> Self {
        Self {
            since: now,
            polled: now,
        }
    }

    /// One poll's samples, empty when nothing arrived. Returns whether the input has failed.
    pub fn observe(&mut self, samples: &[f32], now: Instant) -> bool {
        if has_signal(samples) || now.saturating_duration_since(self.polled) > POLL_GAP {
            self.since = now;
        }
        self.polled = now;
        now.saturating_duration_since(self.since) >= DEAD_AFTER
    }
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
        let choice = choose_default_input(devices, kept)?;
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

/// [`choose_default_input`] with this process's record of failed replacements.
pub fn default_input(devices: &[DeviceInfo]) -> Option<(&DeviceInfo, DefaultInputReason)> {
    REPLACEMENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .choose(devices, Instant::now())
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
        let last = [
            headset(),
            device(3, Wired, Headset, false),
            device(4, Usb, Headset, false),
        ];
        assert_eq!(chosen(&last), (4, DefaultHeadsetReplaced));
    }

    fn pick(state: &mut Replacement, devices: &[DeviceInfo], now: Instant) -> usize {
        state.choose(devices, now).expect("a default").0.id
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
    fn no_frames_and_all_zeros_fail_but_quiet_and_pauses_do_not() {
        let start = Instant::now();
        let step = POLL_GAP / 2;
        for (samples, fails) in [(&[][..], true), (&[0.0; 4][..], true), (&[1e-6][..], false)] {
            let mut watch = DeadInput::new(start);
            let dead = (1..=8).map(|n| watch.observe(samples, start + step * n));
            assert_eq!(dead.last(), Some(fails));
        }
        let mut paused = DeadInput::new(start);
        assert!(!paused.observe(&[], start + DEAD_AFTER * 2));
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
