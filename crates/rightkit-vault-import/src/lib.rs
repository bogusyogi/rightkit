//! Import into and export from the RightPass vault (work order W3-05, used by the NordPass migration W3-10).
//!
//! * [`import`] reads one export (NordPass CSV, 1Password CSV and 1PUX, Bitwarden CSV and unencrypted JSON, KeePass 2.x
//!   XML, FIDO Credential Exchange JSON, Chrome, Edge, Brave and Opera CSV, Firefox, Apple, LastPass, Dashlane, Keeper
//!   and RoboForm CSV, Proton Pass JSON) into an [`ImportBatch`]: [`ImportedItem`]s in the vault's own item shape
//!   (`ImportedItem::into_draft` gives the `ItemDraft` for `vault.save`) and an [`ImportReport`]. A password-protected
//!   Bitwarden JSON export and a KeePass KDBX database need a password or key file: use [`import_with_password`].
//! * The report accounts for every source row. A field with no place in the vault item is named under `unmapped` with the
//!   item it came from; a row that cannot be imported is under `rejected` with a reason; a passkey the source cannot
//!   export is under `must_register_again`; a URL that is not an exact https origin is flagged and kept as text, never
//!   guessed into an origin. The report holds names, counts, record references and booleans and no secret value.
//! * Input is bounded by [`Limits`]. Errors name a line (CSV, XML, JSON) or a record, never source content.
//! * Secrets live in [`SecretString`]s (zeroed on drop) and CSV cells in zeroizing strings. Parser intermediates (the JSON
//!   tree, the zip buffer) are overwritten when they drop; strings the standard library or `serde_json` copied while
//!   parsing are freed, not overwritten. The input file is itself plaintext and is the owner's to destroy.
//! * [`export_encrypted`] seals the vault's items under a passphrase. [`plaintext_csv_for_migration`] is the only plaintext
//!   path and is named for what it is.

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod apple;
mod assemble;
mod bitwarden;
mod bitwarden_encrypted;
mod chrome;
pub mod commit;
mod cxf;
mod dashlane;
mod enpass;
mod error;
mod export;
mod firefox;
mod kdbx;
mod keepass_xml;
mod keeper;
mod lastpass;
mod model;
mod nordpass;
mod onepassword;
mod onepux;
mod passkey;
mod proton;
mod roboform;
mod ssh;
mod table;
mod walk;

use std::io::Read;
use std::path::Path;

use zeroize::Zeroizing;

pub use cxf::to_cxf;
pub use error::{Error, Result};
pub use export::{
    collect_from_vault, export_encrypted, export_encrypted_reported, import_encrypted_export,
    plaintext_csv_for_migration, ExportItem, ExportReport, NotCarried, PlaintextAck, EXPORT_FORMAT,
};
pub use model::{
    DuplicateGroup, Flagged, ImportBatch, ImportReport, ImportedAttachment, ImportedItem, Limits,
    PasswordFlag, RegisterAgain, Rejected, SourceFormat, SourceRef, TypeCount, Unmapped,
};
pub use rightkit_password_vault::{ItemDraft, ItemKind, ItemMeta, SecretString};

/// Read a file whole, refusing one larger than `limits.max_bytes` before and while reading. The buffer is zeroed on drop.
pub fn read_input_file(path: &Path, limits: &Limits) -> Result<Zeroizing<Vec<u8>>> {
    let mut file = std::fs::File::open(path).map_err(|e| Error::Io(e.kind().to_string()))?;
    let size = file
        .metadata()
        .map_err(|e| Error::Io(e.kind().to_string()))?
        .len();
    if size > limits.max_bytes as u64 {
        return Err(Error::TooLarge {
            limit: limits.max_bytes,
        });
    }
    let mut buf = Zeroizing::new(Vec::<u8>::with_capacity(size as usize));
    (&mut file)
        .take(limits.max_bytes as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| Error::Io(e.kind().to_string()))?;
    if buf.len() > limits.max_bytes {
        return Err(Error::TooLarge {
            limit: limits.max_bytes,
        });
    }
    Ok(buf)
}

/// Parse one export that needs no password. `RightPassExport` needs a passphrase: use [`import_encrypted_export`].
/// A password-protected Bitwarden export and a KDBX database are refused here: use [`import_with_password`].
pub fn import(format: SourceFormat, bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    match format {
        SourceFormat::NordPassCsv => nordpass::import(bytes, limits),
        SourceFormat::OnePasswordCsv => onepassword::import(bytes, limits),
        SourceFormat::OnePasswordPux => onepux::import(bytes, limits),
        SourceFormat::BitwardenCsv => bitwarden::import_csv(bytes, limits),
        SourceFormat::BitwardenJson => bitwarden::import_json(bytes, limits),
        SourceFormat::KeePassXml => keepass_xml::import(bytes, limits),
        SourceFormat::CredentialExchangeJson => cxf::import(bytes, limits),
        SourceFormat::ChromeCsv
        | SourceFormat::EdgeCsv
        | SourceFormat::BraveCsv
        | SourceFormat::OperaCsv => chrome::import(format, bytes, limits),
        SourceFormat::FirefoxCsv => firefox::import(bytes, limits),
        SourceFormat::AppleCsv => apple::import(bytes, limits),
        SourceFormat::LastpassCsv => lastpass::import(bytes, limits),
        SourceFormat::DashlaneCsv => dashlane::import(bytes, limits),
        SourceFormat::KeeperCsv => keeper::import(bytes, limits),
        SourceFormat::RoboformCsv => roboform::import(bytes, limits),
        SourceFormat::ProtonPassJson => proton::import(bytes, limits),
        SourceFormat::EnpassJson => enpass::import(bytes, limits),
        SourceFormat::BitwardenEncryptedJson | SourceFormat::KeepassKdbx => Err(Error::Invalid {
            what: "password",
            reason: "this export is protected: use import_with_password",
        }),
        SourceFormat::RightPassExport => Err(Error::Invalid {
            what: "format",
            reason: "a RightPass export needs a passphrase: use import_encrypted_export",
        }),
    }
}

/// Parse an export that needs a password, a key file, or both: a KDBX database (`KeepassKdbx`) or a password-protected
/// Bitwarden JSON export (`BitwardenEncryptedJson`). Any other format refuses a password or key file rather than ignore it.
pub fn import_with_password(
    format: SourceFormat,
    bytes: &[u8],
    password: Option<&SecretString>,
    key_file: Option<&[u8]>,
    limits: &Limits,
) -> Result<ImportBatch> {
    match format {
        SourceFormat::KeepassKdbx => kdbx::import(bytes, password, key_file, limits),
        SourceFormat::BitwardenEncryptedJson => {
            if key_file.is_some() {
                return Err(Error::Invalid {
                    what: "key file",
                    reason: "a Bitwarden export takes a password, not a key file",
                });
            }
            bitwarden_encrypted::import(bytes, password, limits)
        }
        _ => {
            if password.is_some() || key_file.is_some() {
                return Err(Error::Invalid {
                    what: "password",
                    reason: "this format takes no password or key file",
                });
            }
            import(format, bytes, limits)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_protected_format_is_refused_by_import_and_a_plain_one_refuses_a_password() -> Result<()> {
        let limits = Limits::default();
        let by_plain = import(SourceFormat::KeepassKdbx, b"", &limits);
        assert!(matches!(by_plain, Err(Error::Invalid { .. })));
        let password = SecretString::new("correct horse".to_string());
        let refused = import_with_password(
            SourceFormat::ChromeCsv,
            b"name,url,username,password\n",
            Some(&password),
            None,
            &limits,
        );
        assert!(matches!(refused, Err(Error::Invalid { .. })));
        let plain = import_with_password(
            SourceFormat::ChromeCsv,
            b"name,url,username,password\n",
            None,
            None,
            &limits,
        )?;
        assert!(plain.items.is_empty());
        Ok(())
    }

    #[test]
    fn a_bitwarden_export_refuses_a_key_file_and_a_kdbx_needs_one_of_password_or_key() -> Result<()>
    {
        let limits = Limits::default();
        let password = SecretString::new("correct horse".to_string());
        let key: &[u8] = b"key";
        let refused = import_with_password(
            SourceFormat::BitwardenEncryptedJson,
            b"{}",
            Some(&password),
            Some(key),
            &limits,
        );
        assert!(matches!(refused, Err(Error::Invalid { .. })));
        let mut kdbx = vec![
            0x03, 0xD9, 0xA2, 0x9A, 0x67, 0xFB, 0x4B, 0xB5, 0x01, 0x00, 0x04, 0x00,
        ];
        kdbx.extend_from_slice(&[0u8; 64]);
        let refused = import_with_password(SourceFormat::KeepassKdbx, &kdbx, None, None, &limits);
        assert!(matches!(refused, Err(Error::Invalid { .. })));
        Ok(())
    }
}
