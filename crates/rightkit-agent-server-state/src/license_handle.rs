//! The licence queries a route handler holds in place of the whole daemon state.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

use axum::http::StatusCode;

use crate::{
    api::{lock_recover, DaemonState},
    license::LicenseGate,
};

#[derive(Clone)]
pub struct License {
    licensed_features: Arc<Mutex<HashSet<String>>>,
    license_gate: Option<Arc<LicenseGate>>,
    license_enforced: bool,
}

impl DaemonState {
    pub fn license(&self) -> License {
        License {
            licensed_features: self.licensed_features.clone(),
            license_gate: self.license_gate.clone(),
            license_enforced: self.license_enforced,
        }
    }
}

impl License {
    /// The Pro features in force right now.
    pub fn current_license_features(&self) -> HashSet<String> {
        match &self.license_gate {
            Some(gate) => gate.features(),
            None => lock_recover(&self.licensed_features, "licensed_features").clone(),
        }
    }

    pub fn has_license_feature(&self, feature: &str) -> bool {
        if !self.license_enforced {
            return true;
        }
        let feature = feature.trim().to_ascii_lowercase();
        match &self.license_gate {
            Some(gate) => gate.has_feature(&feature),
            None => lock_recover(&self.licensed_features, "licensed_features").contains(&feature),
        }
    }

    pub fn require_license_feature(&self, feature: &str) -> Result<(), StatusCode> {
        if self.has_license_feature(feature) {
            Ok(())
        } else {
            Err(StatusCode::PAYMENT_REQUIRED)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch_state::scratch_daemon;

    fn enforced_with(feature: &str) -> License {
        let mut state = scratch_daemon();
        state.license_enforced = true;
        lock_recover(&state.licensed_features, "licensed_features").insert(feature.into());
        state.license()
    }

    #[test]
    fn a_licensed_feature_is_admitted() {
        let license = enforced_with("schedules");
        assert!(license.has_license_feature(" Schedules "));
        assert_eq!(license.require_license_feature("schedules"), Ok(()));
        assert!(license.current_license_features().contains("schedules"));
    }

    #[test]
    fn an_unlicensed_feature_needs_payment() {
        let license = enforced_with("schedules");
        assert!(!license.has_license_feature("a2a"));
        assert_eq!(
            license.require_license_feature("a2a"),
            Err(StatusCode::PAYMENT_REQUIRED)
        );
    }

    #[test]
    fn nothing_is_refused_when_enforcement_is_off() {
        let mut state = scratch_daemon();
        state.license_enforced = false;
        let license = state.license();
        assert_eq!(license.require_license_feature("a2a"), Ok(()));
        assert!(license.current_license_features().is_empty());
    }
}
