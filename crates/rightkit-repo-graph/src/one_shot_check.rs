//! One-shot checks used when neither Pulse nor CodeRight is open: graph, syntax and lint tiers only.

use serde::Serialize;

use crate::sensor_key::SensorTier;

pub const ONE_SHOT_LABEL: &str =
    "one-shot check: graph, syntax and lint only; live analysis unavailable, nothing left running";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OneShotPlan {
    pub tiers: Vec<SensorTier>,
    pub label: &'static str,
    pub live_analysis_available: bool,
    pub leaves_process_running: bool,
}

pub fn one_shot_plan(resident_available: bool) -> OneShotPlan {
    let mut tiers = vec![SensorTier::Syntax, SensorTier::FastLocal];
    if resident_available {
        tiers.push(SensorTier::LiveSemantic);
    }
    OneShotPlan {
        tiers,
        label: ONE_SHOT_LABEL,
        live_analysis_available: resident_available,
        leaves_process_running: false,
    }
}

pub fn tier_allowed_one_shot(tier: SensorTier) -> bool {
    !tier.needs_resident()
}
