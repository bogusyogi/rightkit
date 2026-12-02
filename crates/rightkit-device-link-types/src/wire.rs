//! Canonical byte encoding for everything the device link signs or hashes.
//!
//! Signed bytes are never JSON. Each signed value starts with a domain string, so a signature
//! made for one message type cannot be replayed as another, and every field is length-prefixed
//! so two different field lists cannot encode to the same bytes.

use crate::device::{DevicePlatform, DeviceRef};

/// Length-prefixed, domain-separated byte builder.
pub struct Enc(Vec<u8>);

impl Enc {
    pub fn new(domain: &str) -> Self {
        Enc(Vec::new()).str(domain)
    }

    pub fn bytes(mut self, value: &[u8]) -> Self {
        self.0
            .extend_from_slice(&(value.len() as u32).to_be_bytes());
        self.0.extend_from_slice(value);
        self
    }

    pub fn str(self, value: &str) -> Self {
        self.bytes(value.as_bytes())
    }

    pub fn u64(mut self, value: u64) -> Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    /// The identity-relevant fields of a device reference. `display_name` is bound too, so a
    /// confirmed pairing also confirms the label the user saw.
    pub fn device(self, device: &DeviceRef) -> Self {
        let this = self
            .u64(u64::from(device.schema_version))
            .str(&device.device_id)
            .str(platform_tag(device.platform));
        match &device.display_name {
            Some(name) => this.u64(1).str(name),
            None => this.u64(0),
        }
    }

    pub fn finish(self) -> Vec<u8> {
        self.0
    }
}

/// The wire word of a platform.
pub fn platform_tag(platform: DevicePlatform) -> &'static str {
    match platform {
        DevicePlatform::Mac => "mac",
        DevicePlatform::Windows => "windows",
        DevicePlatform::Linux => "linux",
        DevicePlatform::Ios => "ios",
        DevicePlatform::Android => "android",
    }
}
