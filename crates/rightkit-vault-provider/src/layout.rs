//! Where the vault file is, and the names an app gives its items' fields. The library takes these from its host; it names
//! none of them itself, except the reserved agent collection, which the vault package publishes.

use std::path::{Path, PathBuf};

use crate::error::Failure;

/// The configuration a host passes in. Every name must be non-empty and at most 255 bytes; the two file names must be a
/// single path component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// The directory under the files directory that holds the vault file, e.g. `vault`.
    pub vault_dir: String,
    /// The vault file's name inside `vault_dir`, e.g. `vault.rkpv`.
    pub vault_file: String,
    /// The secret field of a passkey item that holds its credential record.
    pub passkey_record_field: String,
    /// The non-secret field of a passkey item that holds its relying party id.
    pub passkey_rp_id_field: String,
    /// The non-secret field of a passkey item that holds its credential id (base64url, no padding).
    pub passkey_credential_id_field: String,
    /// The secret field of a login that holds its password.
    pub login_password_field: String,
    /// The non-secret field of a login that lists the native apps it may be filled into, one per line.
    pub app_bindings_field: String,
}

const MAX_NAME: usize = 255;

fn is_plain_component(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
}

impl Layout {
    /// The names an installed vault is written with (`rightkit_password_vault::names`), the same as the desktop engine's.
    pub fn standard() -> Self {
        use rightkit_password_vault::names;
        use rightkit_password_vault::revealable::PASSKEY_RECORD_FIELD;
        Self {
            vault_dir: names::VAULT_DIR.to_string(),
            vault_file: names::VAULT_FILE.to_string(),
            passkey_record_field: PASSKEY_RECORD_FIELD.to_string(),
            passkey_rp_id_field: names::PASSKEY_RP_ID_FIELD.to_string(),
            passkey_credential_id_field: names::PASSKEY_CREDENTIAL_ID_FIELD.to_string(),
            login_password_field: names::LOGIN_PASSWORD_FIELD.to_string(),
            app_bindings_field: names::APP_BINDINGS_FIELD.to_string(),
        }
    }

    /// Refuses a configuration that cannot name a file or a field. Called before any file is read.
    pub fn validate(&self) -> Result<(), Failure> {
        let names = [
            self.vault_dir.as_str(),
            self.vault_file.as_str(),
            self.passkey_record_field.as_str(),
            self.passkey_rp_id_field.as_str(),
            self.passkey_credential_id_field.as_str(),
            self.login_password_field.as_str(),
            self.app_bindings_field.as_str(),
        ];
        if names
            .iter()
            .any(|name| name.is_empty() || name.len() > MAX_NAME)
        {
            return Err(Failure::malformed("layout name"));
        }
        if !is_plain_component(&self.vault_dir) || !is_plain_component(&self.vault_file) {
            return Err(Failure::malformed("layout file name"));
        }
        Ok(())
    }

    /// The vault file under a files directory: `<files_dir>/<vault_dir>/<vault_file>`.
    pub fn vault_path(&self, files_dir: &Path) -> PathBuf {
        files_dir.join(&self.vault_dir).join(&self.vault_file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_support::synthetic;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_vault_file_is_under_the_files_dir() -> TestResult {
        let path = synthetic().vault_path(Path::new("/data/files"));
        assert!(path.ends_with(Path::new("vault").join("vault.rkpv")));
        assert_eq!(
            path.parent().and_then(|p| p.file_name()),
            Some(std::ffi::OsStr::new("vault"))
        );
        Ok(())
    }

    #[test]
    fn a_name_that_cannot_be_a_file_or_field_is_refused() {
        let mut bad = synthetic();
        bad.vault_file = "../escape".to_string();
        assert_eq!(bad.validate().err().map(|f| f.code), Some("malformed"));
        let mut empty = synthetic();
        empty.login_password_field = String::new();
        assert_eq!(empty.validate().err().map(|f| f.code), Some("malformed"));
        assert!(synthetic().validate().is_ok());
    }
}
