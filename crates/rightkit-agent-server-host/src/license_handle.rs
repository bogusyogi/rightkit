//! The licence queries a route handler holds in place of the whole daemon state.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, MutexGuard},
};

use axum::http::StatusCode;

use crate::license::LicenseGate;

#[derive(Clone)]
pub struct License {
    licensed_features: Arc<Mutex<HashSet<String>>>,
    license_gate: Option<Arc<LicenseGate>>,
    license_enforced: bool,
}

impl License {
    pub fn new(
        licensed_features: Arc<Mutex<HashSet<String>>>,
        license_gate: Option<Arc<LicenseGate>>,
        license_enforced: bool,
    ) -> Self {
        Self {
            licensed_features,
            license_gate,
            license_enforced,
        }
    }

    fn fixed_features(&self) -> MutexGuard<'_, HashSet<String>> {
        self.licensed_features.lock().unwrap_or_else(|poisoned| {
            tracing::error!(
                mutex = "licensed_features",
                "recovering from poisoned daemon mutex"
            );
            poisoned.into_inner()
        })
    }

    /// The Pro features in force right now.
    pub fn current_license_features(&self) -> HashSet<String> {
        match &self.license_gate {
            Some(gate) => gate.features(),
            None => self.fixed_features().clone(),
        }
    }

    pub fn has_license_feature(&self, feature: &str) -> bool {
        if !self.license_enforced {
            return true;
        }
        let feature = feature.trim().to_ascii_lowercase();
        match &self.license_gate {
            Some(gate) => gate.has_feature(&feature),
            None => self.fixed_features().contains(&feature),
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

    fn licensed(feature: &str, enforced: bool) -> License {
        let features = HashSet::from([feature.to_string()]);
        License::new(Arc::new(Mutex::new(features)), None, enforced)
    }

    #[test]
    fn a_licensed_feature_is_admitted() {
        let license = licensed("schedules", true);
        assert!(license.has_license_feature(" Schedules "));
        assert_eq!(license.require_license_feature("schedules"), Ok(()));
        assert!(license.current_license_features().contains("schedules"));
    }

    #[test]
    fn an_unlicensed_feature_needs_payment() {
        let license = licensed("schedules", true);
        assert!(!license.has_license_feature("a2a"));
        assert_eq!(
            license.require_license_feature("a2a"),
            Err(StatusCode::PAYMENT_REQUIRED)
        );
    }

    #[test]
    fn nothing_is_refused_when_enforcement_is_off() {
        let license = licensed("schedules", false);
        assert_eq!(license.require_license_feature("a2a"), Ok(()));
    }
}
