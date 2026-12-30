//! Import in the web vault (P1.6): `rightkit-vault-import` parses, the vault saves, and the browser gets one change set
//! to write. The file is parsed in memory; nothing of it is stored but what the vault sealed.
#![deny(unsafe_code)]

use rightkit_vault_import::commit::{commit, CommitOptions, FolderMode};
use rightkit_vault_import::{import, Limits, SourceFormat};
use serde::Serialize;

use crate::app::app;
use crate::error::{CoreError, Result};
use crate::session::{check_id, seconds, Core};
use crate::wire::DeltaWire;

/// A browser export file larger than this is refused before it is parsed.
pub const MAX_IMPORT_BYTES: usize = 32 * 1024 * 1024;

#[derive(Serialize)]
struct ImportWire {
    saved: usize,
    skipped: usize,
    /// Rows not saved: the record's place in the file and a fixed reason. No value from the file.
    failed: Vec<String>,
    /// Rows the parser could not read at all.
    rejected: usize,
    delta: DeltaWire,
}

impl Core {
    /// `source` is an alias `SourceFormat::from_alias` knows (`nordpass`, `bitwarden_json`, ...). Returns
    /// `{saved, skipped, failed, rejected, delta}` as JSON.
    pub fn import_file(
        &mut self,
        source: &str,
        bytes: &[u8],
        folder: Option<&str>,
        now_seconds: f64,
    ) -> Result<String> {
        let now = seconds(now_seconds)?;
        if bytes.len() > MAX_IMPORT_BYTES {
            return Err(CoreError::invalid("The export file is too large."));
        }
        if let Some(folder) = folder {
            check_id(folder)?;
            if !self.folder_names()?.iter().any(|(id, _)| id == folder) {
                return Err(CoreError::invalid("That folder is not in this vault."));
            }
        }
        let format = SourceFormat::from_alias(source)
            .ok_or_else(|| CoreError::invalid(app().import_unreadable))?;
        let batch = import(format, bytes, &Limits::default())
            .map_err(|_| CoreError::invalid("That file is not the export the chosen app makes."))?;
        let rejected = batch.report.rejected.len();
        // A source folder stays the item's folder; no collection (and so no new key) is made for it.
        let options = CommitOptions {
            collection: folder.map(str::to_string),
            folders: FolderMode::Folder,
            ..CommitOptions::default()
        };
        let outcome = commit(self.unlocked_vault()?, batch, &options, now)
            .map_err(|_| CoreError::invalid("Nothing was imported."))?;
        let delta = self.replace_stored()?;
        self.finish(&ImportWire {
            saved: outcome.saved,
            skipped: outcome.skipped_present,
            failed: outcome
                .failed
                .iter()
                .map(|f| format!("{:?}: {}", f.source, f.reason))
                .collect(),
            rejected,
            delta,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_password_vault::KdfParams;
    use zeroize::Zeroizing;

    const MASTER: &str = "correct horse battery staple";
    const NORDPASS: &str = "name,url,username,password,note,cardholdername,cardnumber,cvc,expirydate,zipcode,folder,full_name,phone_number,email,address1,address2,city,country,state\n\
Acme,https://acme.example,ward-dev,made-up-pw-1,,,,,,,Work,,,,,,,,\n\
Beta,https://beta.example,ward-dev,made-up-pw-2,,,,,,,,,,,,,,,\n";
    const BITWARDEN: &str = r#"{"encrypted":false,"folders":[],"items":[{"type":1,"name":"Gamma","login":{"username":"ward-dev","password":"made-up-pw-3","uris":[{"uri":"https://gamma.example"}]}}]}"#;

    /// The value at a JSON pointer; `null` when there is none.
    fn at<'v>(value: &'v serde_json::Value, pointer: &str) -> &'v serde_json::Value {
        static NONE: serde_json::Value = serde_json::Value::Null;
        value.pointer(pointer).unwrap_or(&NONE)
    }

    fn kdf_json() -> String {
        let k = KdfParams::minimum();
        format!(
            r#"{{"memoryKib":{},"iterations":{},"lanes":{}}}"#,
            k.memory_kib, k.iterations, k.lanes
        )
    }

    #[test]
    fn both_exports_land_in_storage_and_reopen() -> Result<()> {
        let (mut core, _) =
            Core::create(Zeroizing::new(MASTER.into()), &kdf_json(), "dev_1", 100.0)?;
        let mut stored = String::new();
        for (source, file, saved) in [("nordpass", NORDPASS, 2), ("bitwarden_json", BITWARDEN, 1)] {
            let out: serde_json::Value =
                serde_json::from_str(&core.import_file(source, file.as_bytes(), None, 200.0)?)
                    .map_err(|_| CoreError::internal())?;
            assert_eq!(*at(&out, "/saved"), saved, "{out}");
            assert!(!out.to_string().contains("made-up-pw"));
            // The write is the whole sealed vault, which is what storage now holds.
            stored = serde_json::json!({ "meta": at(&out, "/delta/meta") }).to_string();
        }
        // The same file again saves nothing.
        let again = core.import_file("nordpass", NORDPASS.as_bytes(), None, 300.0)?;
        assert!(again.contains(r#""saved":0"#), "{again}");

        let reopened = Core::open(&stored, Zeroizing::new(MASTER.into()))?;
        let list = reopened.list()?;
        for title in ["Acme", "Beta", "Gamma"] {
            assert!(list.contains(title), "{list}");
        }
        Ok(())
    }

    #[test]
    fn a_wrong_file_saves_nothing() -> Result<()> {
        let (mut core, _) =
            Core::create(Zeroizing::new(MASTER.into()), &kdf_json(), "dev_1", 100.0)?;
        assert!(core
            .import_file("bitwarden_json", b"not json", None, 1.0)
            .is_err());
        assert!(core.import_file("some-other-app", b"x", None, 1.0).is_err());
        assert!(core
            .import_file("nordpass", NORDPASS.as_bytes(), Some("col_none"), 1.0)
            .is_err());
        assert_eq!(core.list()?, "[]");
        let made: serde_json::Value =
            serde_json::from_str(&core.manage(r#"{"do":"add_folder","name":"Work"}"#, 1.0)?)
                .map_err(|_| CoreError::internal())?;
        let folder = at(&made, "/folder")
            .as_str()
            .unwrap_or_default()
            .to_string();
        core.import_file("nordpass", NORDPASS.as_bytes(), Some(&folder), 2.0)?;
        let list = core.list()?;
        assert!(
            list.contains("Acme")
                && list.matches("\"collection\"").count() == list.matches(&folder).count(),
            "{list}"
        );
        Ok(())
    }
}
