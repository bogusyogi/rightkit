//! Import in the web vault (P1.6): `rightkit-vault-import` parses, the vault saves, and the browser gets one change set
//! to write. The file is parsed in memory; nothing of it is stored but what the vault sealed.
#![deny(unsafe_code)]

use rightkit_password_vault::ItemKind;
use rightkit_vault_import::commit::{commit, plan_detailed, CommitOptions, FolderMode};
use rightkit_vault_import::{import, ImportBatch, Limits, SourceFormat, SourceRef};
use serde::Serialize;

use crate::app::app;
use crate::browse::KINDS;
use crate::error::{CoreError, Result};
use crate::session::{check_id, seconds, to_json, Core};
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
        self.import_file_with(source, bytes, folder, None, now_seconds)
    }

    /// As [`Core::import_file`]. `folders` is `keep` (the default) or `flatten`: the source's folders are kept on the
    /// items or dropped.
    pub fn import_file_with(
        &mut self,
        source: &str,
        bytes: &[u8],
        folder: Option<&str>,
        folders: Option<&str>,
        now_seconds: f64,
    ) -> Result<String> {
        let now = seconds(now_seconds)?;
        let (batch, options) = self.read_export(source, bytes, folder, folders)?;
        let rejected = batch.report.rejected.len();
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

    /// What [`Core::import_file_with`] would do, with nothing written: `{counts, already_present, other_content,
    /// unreadable, failed, duplicates, refused}` as JSON. A row is named by its place in the file; no value leaves.
    pub fn import_preview(
        &self,
        source: &str,
        bytes: &[u8],
        folder: Option<&str>,
        folders: Option<&str>,
    ) -> Result<String> {
        self.check_open()?;
        let (batch, options) = self.read_export(source, bytes, folder, folders)?;
        let planned = plan_detailed(self.vault(), &batch, &options)
            .map_err(|_| CoreError::invalid("The export could not be checked."))?;
        let counts = KINDS
            .into_iter()
            .filter_map(|kind| {
                let count = batch.items.iter().filter(|i| i.kind == kind).count();
                (count > 0).then_some(KindCount { kind, count })
            })
            .collect();
        let mut duplicates = Vec::new();
        name_rows(
            &mut duplicates,
            &planned.present_rows,
            "the vault already holds this item",
        );
        name_rows(
            &mut duplicates,
            &planned.other_rows,
            "the vault already holds this account with other content",
        );
        let mut refused = Vec::new();
        name_rows(
            &mut refused,
            batch.report.rejected.iter().map(|r| &r.item),
            "the row could not be read",
        );
        name_rows(
            &mut refused,
            planned.failed.iter().map(|f| &f.source),
            "the vault refused this row",
        );
        to_json(&Preview {
            counts,
            already_present: planned.plan.already_present,
            other_content: planned.plan.other_password,
            unreadable: batch.report.rejected.len(),
            failed: planned.failed.len(),
            duplicates,
            refused,
        })
    }

    /// The parsed file and where its items would go.
    fn read_export(
        &self,
        source: &str,
        bytes: &[u8],
        folder: Option<&str>,
        folders: Option<&str>,
    ) -> Result<(ImportBatch, CommitOptions)> {
        if bytes.len() > MAX_IMPORT_BYTES {
            return Err(CoreError::invalid("The export file is too large."));
        }
        if let Some(folder) = folder {
            check_id(folder)?;
            if !self.folder_names()?.iter().any(|(id, _)| id == folder) {
                return Err(CoreError::invalid("That folder is not in this vault."));
            }
        }
        // A source folder stays on the item; no collection (and so no new key) is made for it.
        let folders = match folders {
            None | Some("keep") => FolderMode::Folder,
            Some("flatten") => FolderMode::Ignore,
            Some(_) => return Err(CoreError::invalid("The folder choice could not be read.")),
        };
        let format = SourceFormat::from_alias(source)
            .ok_or_else(|| CoreError::invalid(app().import_unreadable))?;
        let batch = import(format, bytes, &Limits::default())
            .map_err(|_| CoreError::invalid("That file is not the export the chosen app makes."))?;
        let options = CommitOptions {
            collection: folder.map(str::to_string),
            folders,
            ..CommitOptions::default()
        };
        Ok((batch, options))
    }
}

fn name_rows<'a>(
    into: &mut Vec<Row>,
    rows: impl IntoIterator<Item = &'a SourceRef>,
    reason: &'static str,
) {
    into.extend(rows.into_iter().map(|source| Row {
        row: source.record.clone(),
        reason,
    }));
}

#[derive(Serialize)]
struct KindCount {
    kind: ItemKind,
    count: usize,
}

#[derive(Serialize)]
struct Row {
    row: String,
    reason: &'static str,
}

#[derive(Serialize)]
struct Preview {
    counts: Vec<KindCount>,
    already_present: usize,
    other_content: usize,
    unreadable: usize,
    failed: usize,
    duplicates: Vec<Row>,
    refused: Vec<Row>,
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
