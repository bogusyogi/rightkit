//! The refusal of a paid command. Which commands are Pro, and the words, stay the application's.

use super::license_access::LicenseAccess;

impl LicenseAccess {
    /// `Err(refusal)` unless [`LicenseAccess::has_pro`] answers yes.
    pub fn require_pro(self, refusal: &str) -> Result<(), String> {
        if self.has_pro() {
            Ok(())
        } else {
            Err(refusal.to_string())
        }
    }
}
