//! Device enumeration and default-device resolution.
//!
//! Identification model: we expose an `id` that is the *index* into the
//! current `host.input_devices()` enumeration. This is intentionally simple —
//! callers should re-run `list_devices()` before each `start()` if the device
//! set may have changed (hot-swap).

use super::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{DeviceDescription, DeviceType, InterfaceType};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureTransport {
    BuiltIn,
    Bluetooth,
    Usb,
    Wired,
    Virtual,
    Aggregate,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureFormFactor {
    Headset,
    Microphone,
    Other,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub id: usize,
    pub name: String,
    pub native_rate: u32,
    pub channels: u16,
    pub sample_format: String,
    pub is_default: bool,
    pub transport: CaptureTransport,
    pub form_factor: CaptureFormFactor,
    pub platform_id: Option<String>,
}

fn classify_description(description: &DeviceDescription) -> (CaptureTransport, CaptureFormFactor) {
    let transport = match description.interface_type() {
        InterfaceType::BuiltIn => CaptureTransport::BuiltIn,
        InterfaceType::Bluetooth => CaptureTransport::Bluetooth,
        InterfaceType::Usb => CaptureTransport::Usb,
        InterfaceType::Line => CaptureTransport::Wired,
        InterfaceType::Virtual => CaptureTransport::Virtual,
        InterfaceType::Aggregate => CaptureTransport::Aggregate,
        _ => CaptureTransport::Unknown,
    };
    let form_factor = match description.device_type() {
        DeviceType::Headset | DeviceType::Headphones | DeviceType::HearingAid => {
            CaptureFormFactor::Headset
        }
        DeviceType::Microphone => CaptureFormFactor::Microphone,
        DeviceType::Unknown => CaptureFormFactor::Unknown,
        _ => CaptureFormFactor::Other,
    };
    (transport, form_factor)
}

/// One `u32` property of a CoreAudio device; `None` when it cannot be read.
#[cfg(target_os = "macos")]
fn macos_device_u32(platform_id: &str, selector: u32, scope: u32) -> Option<u32> {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::{null, NonNull};

    use objc2_core_audio::{
        kAudioHardwarePropertyTranslateUIDToDevice, kAudioObjectPropertyElementMain,
        kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject, AudioObjectGetPropertyData,
        AudioObjectID, AudioObjectPropertyAddress,
    };
    use objc2_core_foundation::CFString;

    let uid = CFString::from_str(platform_id);
    let uid_ref: *const CFString = &*uid;
    let mut device_id: AudioObjectID = 0;
    let mut device_size = size_of::<AudioObjectID>() as u32;
    let translate = AudioObjectPropertyAddress {
        mSelector: kAudioHardwarePropertyTranslateUIDToDevice,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let status = unsafe {
        AudioObjectGetPropertyData(
            kAudioObjectSystemObject as AudioObjectID,
            NonNull::from(&translate),
            size_of::<*const CFString>() as u32,
            &uid_ref as *const *const CFString as *const c_void,
            NonNull::from(&mut device_size),
            NonNull::from(&mut device_id).cast(),
        )
    };
    if status != 0 || device_id == 0 {
        return None;
    }

    let address = AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut value = 0u32;
    let mut value_size = size_of::<u32>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            device_id,
            NonNull::from(&address),
            0,
            null(),
            NonNull::from(&mut value_size),
            NonNull::from(&mut value).cast(),
        )
    };
    if status != 0 {
        return None;
    }
    Some(value)
}

/// The input data source of a CoreAudio device (`'imic'`, `'emic'`, `'line'`, ...).
pub(super) fn input_data_source(platform_id: &str) -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        use objc2_core_audio::{kAudioDevicePropertyDataSource, kAudioObjectPropertyScopeInput};
        macos_device_u32(
            platform_id,
            kAudioDevicePropertyDataSource,
            kAudioObjectPropertyScopeInput,
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = platform_id;
        None
    }
}

/// Whether a Mac laptop's lid is closed, which switches its internal microphone off in hardware
/// while leaving it listed. A Mac without a lid, another system or an unreadable state is open.
pub(super) fn lid_closed() -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::{c_char, c_void};
        use std::ptr::{null, NonNull};

        use objc2_core_foundation::{CFBoolean, CFRetained, CFString, CFType};

        #[link(name = "IOKit", kind = "framework")]
        unsafe extern "C" {
            fn IOServiceMatching(name: *const c_char) -> *mut c_void;
            fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> u32;
            fn IORegistryEntryCreateCFProperty(
                entry: u32,
                key: *const CFString,
                allocator: *const c_void,
                options: u32,
            ) -> *mut CFType;
            fn IOObjectRelease(object: u32) -> i32;
        }

        let key = CFString::from_str("AppleClamshellState");
        // SAFETY: the class name is a C string; the dictionary made from it, null or not, is
        // consumed by IOServiceGetMatchingService. Port 0 is kIOMainPortDefault.
        let root = unsafe {
            IOServiceGetMatchingService(0, IOServiceMatching(c"IOPMrootDomain".as_ptr()))
        };
        if root == 0 {
            return false;
        }
        // SAFETY: `root` is a live registry entry and `key` outlives the call; a null allocator
        // is the default one.
        let value = unsafe { IORegistryEntryCreateCFProperty(root, &*key, null(), 0) };
        // SAFETY: `root` is the reference obtained above, released once.
        unsafe { IOObjectRelease(root) };
        NonNull::new(value).is_some_and(|value| {
            // SAFETY: a non-null result follows the Create rule: this owns its one reference.
            let value = unsafe { CFRetained::from_raw(value) };
            value
                .downcast_ref::<CFBoolean>()
                .is_some_and(CFBoolean::as_bool)
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

#[cfg(target_os = "macos")]
#[allow(non_upper_case_globals)]
fn macos_transport(platform_id: &str) -> CaptureTransport {
    use objc2_core_audio::{
        kAudioDevicePropertyTransportType, kAudioDeviceTransportTypeAggregate,
        kAudioDeviceTransportTypeBluetooth, kAudioDeviceTransportTypeBluetoothLE,
        kAudioDeviceTransportTypeBuiltIn, kAudioDeviceTransportTypeFireWire,
        kAudioDeviceTransportTypePCI, kAudioDeviceTransportTypeThunderbolt,
        kAudioDeviceTransportTypeUSB, kAudioDeviceTransportTypeVirtual,
        kAudioObjectPropertyScopeGlobal,
    };

    let Some(transport) = macos_device_u32(
        platform_id,
        kAudioDevicePropertyTransportType,
        kAudioObjectPropertyScopeGlobal,
    ) else {
        return CaptureTransport::Unknown;
    };
    match transport {
        kAudioDeviceTransportTypeBluetooth | kAudioDeviceTransportTypeBluetoothLE => {
            CaptureTransport::Bluetooth
        }
        kAudioDeviceTransportTypeBuiltIn | kAudioDeviceTransportTypePCI => {
            CaptureTransport::BuiltIn
        }
        kAudioDeviceTransportTypeUSB => CaptureTransport::Usb,
        // A Continuity (phone) microphone stays `Unknown`, wired or not.
        kAudioDeviceTransportTypeFireWire | kAudioDeviceTransportTypeThunderbolt => {
            CaptureTransport::Wired
        }
        kAudioDeviceTransportTypeVirtual => CaptureTransport::Virtual,
        kAudioDeviceTransportTypeAggregate => CaptureTransport::Aggregate,
        _ => CaptureTransport::Unknown,
    }
}

/// The transport of the bus a Windows endpoint's adapter enumerates on. cpal knows `BTHENUM`
/// only; a hands-free microphone is `BTHHFENUM`, and many laptop microphones are `INTELAUDIO`.
///
/// A headset on `HDAUDIO` is on the codec's jack. On `INTELAUDIO` it may be an offloaded Bluetooth
/// one and no property read here tells the two apart, so it stays `BuiltIn`, which is neither
/// replaced as a default nor chosen as a replacement.
#[cfg(any(target_os = "windows", test))]
fn enumerator_transport(
    enumerator: &str,
    form_factor: CaptureFormFactor,
) -> Option<CaptureTransport> {
    let enumerator = enumerator.to_ascii_uppercase();
    if enumerator.starts_with("BTH") {
        Some(CaptureTransport::Bluetooth)
    } else if enumerator == "HDAUDIO" && form_factor == CaptureFormFactor::Headset {
        Some(CaptureTransport::Wired)
    } else if enumerator == "HDAUDIO" || enumerator == "INTELAUDIO" {
        Some(CaptureTransport::BuiltIn)
    } else {
        None
    }
}

/// The endpoint's `DEVPKEY_Device_EnumeratorName`. Call on a thread cpal has initialised COM on.
#[cfg(target_os = "windows")]
fn windows_enumerator(platform_id: &str) -> Option<String> {
    use windows::core::{GUID, HSTRING};
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL, STGM_READ};

    let key = PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 24,
    };
    // SAFETY: COM is initialised on this thread; the id string & key outlive the calls, and the
    // returned value owns & frees its own memory.
    let value = unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDevice(&HSTRING::from(platform_id)).ok()?;
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        store.GetValue(&key).ok()?
    };
    let name = value.to_string();
    (!name.is_empty()).then_some(name)
}

/// The Windows bus enumerator of an input endpoint, for diagnostics; `None` elsewhere. Call after
/// [`list_input_devices`] on the same thread.
pub fn endpoint_bus(platform_id: &str) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        windows_enumerator(platform_id)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = platform_id;
        None
    }
}

pub fn list_input_devices() -> Result<Vec<DeviceInfo>> {
    let host = cpal::default_host();
    // CPAL Device implements logical equality using platform device identity.
    // Never infer default status from names: duplicate USB/headset names are
    // common & previously marked every collision as default.
    let default_device = host.default_input_device();
    let default_platform_id = default_device
        .as_ref()
        .and_then(|device| device.id().ok())
        .map(|id| id.id().to_string());

    let mut out = Vec::new();
    let devices = host
        .input_devices()
        .map_err(|e| anyhow!("cpal input_devices() failed: {e}"))?;

    for (idx, device) in devices.enumerate() {
        let description = device.description().ok();
        let name = description
            .as_ref()
            .map(|description| description.name().to_string())
            .unwrap_or_else(|| format!("device-{idx}"));
        let platform_id = device.id().ok().map(|id| id.id().to_string());
        let (transport, form_factor) = description
            .as_ref()
            .map(classify_description)
            .unwrap_or((CaptureTransport::Unknown, CaptureFormFactor::Unknown));
        #[cfg(target_os = "macos")]
        let transport = platform_id
            .as_deref()
            .map(macos_transport)
            .unwrap_or(transport);
        #[cfg(target_os = "windows")]
        let transport = platform_id
            .as_deref()
            .and_then(windows_enumerator)
            .and_then(|enumerator| enumerator_transport(&enumerator, form_factor))
            .unwrap_or(transport);
        // Line-level, loopback & unnamed Windows endpoints are not microphones.
        #[cfg(target_os = "windows")]
        let form_factor = match form_factor {
            CaptureFormFactor::Unknown => CaptureFormFactor::Other,
            known => known,
        };
        let (native_rate, channels, sample_format) = match device.default_input_config() {
            Ok(cfg) => (
                cfg.sample_rate(),
                cfg.channels(),
                format!("{:?}", cfg.sample_format()),
            ),
            Err(_) => (0u32, 0u16, "Unknown".to_string()),
        };
        let handles_equal = default_device
            .as_ref()
            .is_some_and(|default| default == &device);
        let is_default = default_device_matches(
            default_platform_id.as_deref(),
            platform_id.as_deref(),
            handles_equal,
        );
        out.push(DeviceInfo {
            id: idx,
            name,
            native_rate,
            channels,
            sample_format,
            is_default,
            transport,
            form_factor,
            platform_id,
        });
    }
    Ok(out)
}

fn default_device_matches(
    default_platform_id: Option<&str>,
    candidate_platform_id: Option<&str>,
    handles_equal: bool,
) -> bool {
    match (default_platform_id, candidate_platform_id) {
        (Some(default_id), Some(candidate_id)) => default_id == candidate_id,
        _ => handles_equal,
    }
}

/// Resolve a cpal Device by stable platform id when available, otherwise by
/// legacy enumeration id (None = default). Re-enumerates each call so we
/// always pick up hot-swap state.
///
/// A supplied platform id is authoritative: if it is no longer present, this
/// returns an error instead of silently switching to another microphone.
pub fn resolve_device(id: Option<usize>, platform_id: Option<&str>) -> Result<cpal::Device> {
    let host = cpal::default_host();
    if let Some(platform_id) = platform_id {
        let devices = host
            .input_devices()
            .map_err(|e| anyhow!("cpal input_devices() failed: {e}"))?;
        return devices
            .filter_map(|device| {
                let candidate_id = device.id().ok().map(|id| id.id().to_string());
                platform_id_matches(candidate_id.as_deref(), platform_id).then_some(device)
            })
            .next()
            .ok_or_else(|| anyhow!("input device platform id '{platform_id}' is unavailable"));
    }

    match id {
        None => host
            .default_input_device()
            .ok_or_else(|| anyhow!("no default input device available")),
        Some(idx) => {
            let mut devices = host
                .input_devices()
                .map_err(|e| anyhow!("cpal input_devices() failed: {e}"))?;
            devices
                .nth(idx)
                .ok_or_else(|| anyhow!("input device index {idx} out of range"))
        }
    }
}

fn platform_id_matches(candidate_platform_id: Option<&str>, requested_platform_id: &str) -> bool {
    candidate_platform_id == Some(requested_platform_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_bus_names_give_the_transport() {
        use CaptureFormFactor::{Headset, Microphone};
        use CaptureTransport::{Bluetooth, BuiltIn, Wired};
        for bluetooth in ["BTHHFENUM", "BTHENUM", "BthLEDevice"] {
            assert_eq!(enumerator_transport(bluetooth, Headset), Some(Bluetooth));
        }
        for built_in in ["HDAUDIO", "INTELAUDIO"] {
            assert_eq!(enumerator_transport(built_in, Microphone), Some(BuiltIn));
        }
        assert_eq!(enumerator_transport("HDAUDIO", Headset), Some(Wired));
        assert_eq!(enumerator_transport("INTELAUDIO", Headset), Some(BuiltIn));
        assert_eq!(enumerator_transport("USB", Microphone), None);
        assert_eq!(enumerator_transport("ROOT", Microphone), None);
    }
}
