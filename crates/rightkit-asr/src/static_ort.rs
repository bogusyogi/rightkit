//! The ONNX Runtime linked statically into the process (iOS). Installing its API table in ort
//! happens once per process and cannot be undone; every C surface that binds it comes here.

use std::sync::{Mutex, PoisonError};

pub mod ios;

/// Records whether the static API table was installed by this crate.
pub struct ApiSlot(Mutex<bool>);

/// The process's one slot.
pub static STATIC_API: ApiSlot = ApiSlot::new();

impl ApiSlot {
    pub const fn new() -> Self {
        Self(Mutex::new(false))
    }

    /// Run `install` (ort's `set_api`) once. Its refusal is an error: ort then holds a table
    /// this crate did not install, which may belong to another runtime. A later call after a
    /// success is accepted without installing again, so a failed environment can be retried.
    pub fn claim(&self, install: impl FnOnce() -> bool) -> Result<(), String> {
        let mut installed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !*installed {
            if !install() {
                return Err(
                    "ONNX Runtime already holds an API binding not installed by rightkit_asr; refusing the static binding"
                        .into(),
                );
            }
            *installed = true;
        }
        Ok(())
    }

    pub fn installed(&self) -> bool {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Default for ApiSlot {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::ApiSlot;

    #[test]
    fn a_refused_binding_is_an_error_and_is_not_recorded() {
        let slot = ApiSlot::new();
        assert!(slot.claim(|| false).is_err());
        assert!(!slot.installed());
    }

    #[test]
    fn an_installed_binding_is_not_installed_again() {
        let slot = ApiSlot::new();
        assert!(slot.claim(|| true).is_ok());
        assert!(slot.claim(|| false).is_ok());
        assert!(slot.installed());
    }
}
