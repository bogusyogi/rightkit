//! The temporal crop track. It lives in `rightkit_video_project::reframe_track`; this path stays for
//! this crate and its hosts.
//!
//! Only [`SmoothingParams`] is this crate's own: its default keeps a 0.02 dead zone, where the
//! video-project default has none.

use rightkit_video_project::reframe_track as shared;
use serde::{Deserialize, Serialize};

pub use rightkit_video_project::reframe_track::*;

/// Smoothing bounds for [`build_temporal_track`]; fields as in
/// `rightkit_video_project::reframe_track::SmoothingParams`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SmoothingParams {
    pub max_velocity: f64,
    pub max_acceleration: f64,
    pub spring_stiffness: f64,
    pub spring_damping: f64,
    pub gap_velocity_damping: f64,
    pub dead_zone: f64,
}

impl Default for SmoothingParams {
    fn default() -> Self {
        let base = shared::SmoothingParams::default();
        Self {
            max_velocity: base.max_velocity,
            max_acceleration: base.max_acceleration,
            spring_stiffness: base.spring_stiffness,
            spring_damping: base.spring_damping,
            gap_velocity_damping: base.gap_velocity_damping,
            dead_zone: 0.02,
        }
    }
}

impl From<SmoothingParams> for shared::SmoothingParams {
    fn from(params: SmoothingParams) -> Self {
        Self {
            max_velocity: params.max_velocity,
            max_acceleration: params.max_acceleration,
            spring_stiffness: params.spring_stiffness,
            spring_damping: params.spring_damping,
            gap_velocity_damping: params.gap_velocity_damping,
            dead_zone: params.dead_zone,
        }
    }
}

/// `rightkit_video_project::reframe_track::build_temporal_track` with this crate's parameters.
pub fn build_temporal_track(
    samples: &[TrackSample],
    params: &SmoothingParams,
    crop_half_w: f64,
    crop_half_h: f64,
) -> Vec<TrackPoint> {
    shared::build_temporal_track(samples, &(*params).into(), crop_half_w, crop_half_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_crate_keeps_its_dead_zone_by_default() {
        assert_eq!(SmoothingParams::default().dead_zone, 0.02);
        assert_eq!(shared::SmoothingParams::default().dead_zone, 0.0);
        let passed: shared::SmoothingParams = SmoothingParams::default().into();
        assert_eq!(passed.dead_zone, 0.02);
    }
}
