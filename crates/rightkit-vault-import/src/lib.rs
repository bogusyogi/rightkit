//! Import into and export from the RightPass vault (work order W3-05, used by the NordPass migration W3-10).
//!
//! * [`import`] reads one export (NordPass CSV, 1Password CSV and 1PUX, Bitwarden CSV and unencrypted JSON, KeePass 2.x
//!   XML, FIDO Credential Exchange JSON) into an [`ImportBatch`]: [`ImportedItem`]s in the vault's own item shape
//!   (`ImportedItem::into_draft` gives the `ItemDraft` for `vault.save`) and an [`ImportReport`].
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

mod assemble;
mod bitwarden;
mod cxf;
mod error;
mod export;
mod keepass_xml;
mod model;
mod nordpass;
mod onepassword;
mod onepux;
mod table;
mod walk;

use std::io::Read;
use std::path::Path;

use zeroize::Zeroizing;

pub use error::{Error, Result};
pub use export::{
    collect_from_vault, export_encrypted, import_encrypted_export, plaintext_csv_for_migration,
    ExportItem, PlaintextAck, EXPORT_FORMAT,
};
pub use model::{
    DuplicateGroup, Flagged, ImportBatch, ImportReport, ImportedItem, Limits, PasswordFlag,
    RegisterAgain, Rejected, SourceFormat, SourceRef, TypeCount, Unmapped,
};
pub use rightkit_password_vault::{ItemDraft, ItemKind, SecretString};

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

/// Parse one export. `RightPassExport` needs a passphrase: use [`import_encrypted_export`].
pub fn import(format: SourceFormat, bytes: &[u8], limits: &Limits) -> Result<ImportBatch> {
    match format {
        SourceFormat::NordPassCsv => nordpass::import(bytes, limits),
        SourceFormat::OnePasswordCsv => onepassword::import(bytes, limits),
        SourceFormat::OnePasswordPux => onepux::import(bytes, limits),
        SourceFormat::BitwardenCsv => bitwarden::import_csv(bytes, limits),
        SourceFormat::BitwardenJson => bitwarden::import_json(bytes, limits),
        SourceFormat::KeePassXml => keepass_xml::import(bytes, limits),
        SourceFormat::CredentialExchangeJson => cxf::import(bytes, limits),
        SourceFormat::RightPassExport => Err(Error::Invalid {
            what: "format",
            reason: "a RightPass export needs a passphrase: use import_encrypted_export",
        }),
    }
}
