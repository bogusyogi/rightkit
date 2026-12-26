//! Live microphone capture: cpal stream -> lock-free ring -> adaptive mono downmix ->
//! rubato resample -> staged f32 reads.
//!
//! Supports stable platform IDs, transport classification, adaptive downmix for
//! echo-cancellation reference channels, a prewarmed ring, pause and resume
//! without teardown, and typed terminal and advisory stream errors.
//!
//! Threading: cpal owns an OS audio thread that calls the data callback, which only
//! converts samples to mono f32, pushes into the SPSC ring and bumps atomics (no
//! allocation, no logging). The consumer pops, resamples and reads.

use std::fmt;

#[cfg(target_os = "android")]
pub mod android;
mod choice;
mod device;
mod downmix;
mod metrics;
mod precise;
mod resample;
mod route;
mod session;
mod staging;

pub use choice::{
    choose_default_input, default_input, default_input_replacement, give_up_input_replacement,
    is_silent_recording, open_or_fall_back, use_system_default_input, DefaultInputReason,
};
pub use device::{
    endpoint_bus, list_input_devices, resolve_device, CaptureFormFactor, CaptureTransport,
    DeviceInfo,
};
pub use downmix::MonoDownmix;
pub use metrics::{CaptureErrorKind, MetricsSnapshot};
pub use precise::{
    capture_edge_now, CaptureClock, CaptureCutError, CaptureCutHandle, CaptureCutToken, CaptureEdge,
};
pub use resample::StreamResampler;
pub use route::{
    capture_open_error, capture_route_changed, current_capture_route, open_capture_paused,
    resolve_capture_route, CaptureRouteSignature,
};
pub use session::{CaptureFirstBuffer, CaptureSession, OutDType, SessionConfig};

/// Capture failure with the OS/cpal detail text. Terminal stream errors are
/// additionally exposed as [`CaptureErrorKind`] through [`MetricsSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureError(pub String);

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CaptureError {}

pub type Result<T> = std::result::Result<T, CaptureError>;

macro_rules! anyhow {
    ($($arg:tt)*) => {
        $crate::capture::CaptureError(format!($($arg)*))
    };
}
pub(crate) use anyhow;
