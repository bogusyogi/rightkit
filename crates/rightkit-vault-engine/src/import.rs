//! Import and export for the window, over `rightkit-vault-import`.
//!
//! ```text
//! vault.import.preview  {format, path, SOURCE?, PLACE?}  -> {format, plan, report}
//! vault.import.commit   {format, path, SOURCE?, PLACE?}  -> {format, saved, skipped_present, failed, report}
//! vault.export.sealed   {path, passphrase, overwrite?}   -> {path, bytes, report}
//! vault.export.open     {path, kind: "csv"|"cxf", confirm: true, overwrite?}  -> {path, bytes, report}
//!
//! SOURCE  password, key_file (a path)
//! PLACE   collection, folders: "tags"|"folder"|"collections"|"ignore", duplicates: "skip"|"keep_both", tag
//! ```
//!
//! * `format` is a name `SourceFormat::from_alias` knows; an export of this app needs its passphrase in `password`.
//! * Parsing and key derivation run without the vault lock. A preview writes nothing and returns no secret. A commit reads
//!   the file again and can be run again: it saves only what is missing.
//! * A target file is never inside the app's own data folder and never replaced unless `overwrite` says so.
//!   `vault.export.open` writes every secret in plain text, so it needs `confirm`.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rightkit_password_vault::engine::{JobError, JobResult, VaultHandle};
use rightkit_password_vault::{KdfParams, SecretString};
use rightkit_vault_import::commit::{self, CommitOptions, DuplicateMode, FolderMode};
use rightkit_vault_import::{
    collect_from_vault, export_encrypted_reported, import_encrypted_export, import_with_password,
    plaintext_csv_for_migration, read_input_file, to_cxf, Error as ImportError, ExportReport,
    ImportBatch, Limits, PlaintextAck, SourceFormat,
};
use serde_json::{json, Value};

use crate::{
    flag, invalid, lock, now_secs, optional_text, refuse, text, vault_error, Changed, Slot,
    WindowModule,
};

pub const METHODS: &[&str] = &[
    "vault.import.preview",
    "vault.import.commit",
    "vault.export.sealed",
    "vault.export.open",
];

const MAX_PATH_BYTES: usize = 4096;
const MAX_PASSWORD_BYTES: usize = 1024;

pub struct ImportHost {
    data_root: PathBuf,
    exporter: String,
    changed: Changed,
    vault: Slot,
    turn: Mutex<()>,
}

impl ImportHost {
    /// `data_root` is the app's own data folder, which no export may be written into. `exporter` is the app's name, as a
    /// Credential Exchange document states it. `changed` is called after an import wrote something.
    pub fn new(data_root: &Path, exporter: &str, changed: Changed) -> Arc<ImportHost> {
        Arc::new(ImportHost {
            data_root: data_root.to_path_buf(),
            exporter: exporter.to_string(),
            changed,
            vault: Slot::default(),
            turn: Mutex::new(()),
        })
    }

    fn preview(&self, params: &Value) -> JobResult<Value> {
        let options = place(params)?;
        let (format, batch) = read_source(params)?;
        let plan =
            self.vault.get()?.access().with(|vault| {
                commit::plan_detailed(vault, &batch, &options).map_err(import_error)
            })?;
        Ok(json!({ "format": format.as_str(), "plan": plan, "report": batch.report }))
    }

    fn commit(&self, params: &Value) -> JobResult<Value> {
        let mut options = place(params)?;
        let (format, batch) = read_source(params)?;
        let handle = self.vault.get()?;
        let access = handle.access();
        options.attachments_dir = Some(rightkit_password_vault::engine::attachment_dir(
            access.path(),
        ));
        let outcome = access.with(|vault| {
            commit::commit(vault, batch, &options, now_secs()).map_err(import_error)
        })?;
        if outcome.saved > 0 {
            (self.changed)();
        }
        Ok(json!({
            "format": format.as_str(),
            "saved": outcome.saved,
            "skipped_present": outcome.skipped_present,
            "failed": outcome.failed,
            "report": outcome.report,
        }))
    }

    /// Reads every item, turns them into a file with `make`, and writes it.
    fn export(
        &self,
        params: &Value,
        make: impl FnOnce(&[rightkit_vault_import::ExportItem]) -> Result<Made, ImportError>,
    ) -> JobResult<Value> {
        let overwrite = flag(params, "overwrite")?;
        let target = self.target(text(params, "path")?, overwrite)?;
        let handle = self.vault.get()?;
        let items = handle
            .access()
            .with(|vault| collect_from_vault(vault).map_err(import_error))?;
        let (bytes, report) = make(&items).map_err(import_error)?;
        drop(items);
        write_export(&target, &bytes, overwrite)?;
        Ok(json!({ "path": target, "bytes": bytes.len(), "report": report }))
    }

    /// A full path in a folder that exists, outside the app's own data, naming no folder and no file that must stay.
    fn target(&self, given: &str, overwrite: bool) -> JobResult<PathBuf> {
        let path = full_path(given)?;
        let name = path
            .file_name()
            .ok_or_else(|| invalid("the export path names no file"))?;
        let folder = path
            .parent()
            .and_then(|parent| std::fs::canonicalize(parent).ok())
            .ok_or_else(|| invalid("the folder for the export does not exist"))?;
        let own = std::fs::canonicalize(&self.data_root)
            .map_err(|e| refuse("io", format!("the app's data folder: {e}")))?;
        if folder.starts_with(own) {
            return Err(invalid("choose a folder outside the app's own data"));
        }
        let target = folder.join(name);
        match std::fs::symlink_metadata(&target) {
            Ok(found) if !found.is_file() => Err(invalid("that path is not a file")),
            Ok(_) if !overwrite => Err(refuse("exists", "a file is already there")),
            Ok(_) => Ok(target),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(target),
            Err(e) => Err(refuse("io", format!("the export path: {e}"))),
        }
    }
}

type Made = (zeroize::Zeroizing<Vec<u8>>, ExportReport);

impl WindowModule for ImportHost {
    fn methods(&self) -> &'static [&'static str] {
        METHODS
    }

    fn attach(&self, handle: VaultHandle) {
        self.vault.set(handle);
    }

    fn call(&self, method: &str, params: &Value) -> JobResult<Value> {
        let _turn = lock(&self.turn);
        match method {
            "vault.import.preview" => self.preview(params),
            "vault.import.commit" => self.commit(params),
            "vault.export.sealed" => {
                let passphrase =
                    password(params, "passphrase")?.ok_or_else(|| invalid("missing passphrase"))?;
                self.export(params, |items| {
                    export_encrypted_reported(items, passphrase.expose(), KdfParams::recommended())
                        .map(|(sealed, report)| (sealed.into(), report))
                })
            }
            "vault.export.open" => {
                if !flag(params, "confirm")? {
                    return Err(refuse(
                        "confirmation_required",
                        "this export holds every secret in plain text",
                    ));
                }
                let yes = PlaintextAck::i_understand_this_writes_every_secret_unencrypted();
                match text(params, "kind")? {
                    "cxf" => self.export(params, |items| to_cxf(items, &self.exporter, yes)),
                    "csv" => self.export(params, |items| {
                        let report = ExportReport {
                            items: items.len(),
                            versions_left_out: items.iter().map(|i| i.versions_left_out).sum(),
                            not_carried: Vec::new(),
                        };
                        plaintext_csv_for_migration(items, yes).map(|bytes| (bytes, report))
                    }),
                    _ => Err(invalid("`kind` must be csv or cxf")),
                }
            }
            other => Err(refuse("unknown_method", format!("unknown method: {other}"))),
        }
    }
}

fn read_source(params: &Value) -> JobResult<(SourceFormat, ImportBatch)> {
    let format = SourceFormat::from_alias(text(params, "format")?)
        .ok_or_else(|| invalid("that import format is not known"))?;
    let limits = Limits::default();
    let read = |path: &str| read_input_file(&full_path(path)?, &limits).map_err(import_error);
    let secret = password(params, "password")?;
    let bytes = read(text(params, "path")?)?;
    let batch = if format == SourceFormat::RightPassExport {
        let secret = secret.ok_or_else(|| invalid("missing password"))?;
        import_encrypted_export(&bytes, secret.expose(), &limits)
    } else {
        let key_file = optional_text(params, "key_file")?.map(read).transpose()?;
        let key_file = key_file.as_ref().map(|bytes| bytes.as_slice());
        import_with_password(format, &bytes, secret.as_ref(), key_file, &limits)
    };
    Ok((format, batch.map_err(import_error)?))
}

fn place(params: &Value) -> JobResult<CommitOptions> {
    let folders = match optional_text(params, "folders")?.unwrap_or("tags") {
        "tags" => FolderMode::Tags,
        "folder" => FolderMode::Folder,
        "collections" => FolderMode::Collections,
        "ignore" => FolderMode::Ignore,
        _ => {
            return Err(invalid(
                "`folders` must be tags, folder, collections or ignore",
            ))
        }
    };
    let duplicates = match optional_text(params, "duplicates")?.unwrap_or("skip") {
        "skip" => DuplicateMode::Skip,
        "keep_both" => DuplicateMode::KeepBoth,
        _ => return Err(invalid("`duplicates` must be skip or keep_both")),
    };
    let named = |name| -> JobResult<Option<String>> {
        let given = optional_text(params, name)?.filter(|text| !text.is_empty());
        Ok(given.map(str::to_string))
    };
    Ok(CommitOptions {
        collection: named("collection")?,
        folders,
        duplicates,
        tag: named("tag")?,
        attachments_dir: None,
    })
}

fn password(params: &Value, name: &str) -> JobResult<Option<SecretString>> {
    let given = optional_text(params, name)?.filter(|text| !text.is_empty());
    if given.is_some_and(|text| text.len() > MAX_PASSWORD_BYTES) {
        return Err(invalid(format!("`{name}` is too long")));
    }
    Ok(given.map(|text| SecretString::new(text.to_string())))
}

fn full_path(given: &str) -> JobResult<PathBuf> {
    let path = PathBuf::from(given);
    if given.len() <= MAX_PATH_BYTES && path.is_absolute() {
        Ok(path)
    } else {
        Err(invalid("the file path must be a full path"))
    }
}

fn write_export(target: &Path, bytes: &[u8], overwrite: bool) -> JobResult<()> {
    use std::io::Write as _;

    let mut options = rightkit_fs::atomic::AtomicWriteOptions::from(
        rightkit_fs::atomic::AtomicOptions::private(),
    );
    if !overwrite {
        options.replace = rightkit_fs::atomic::ReplaceMode::NoReplace;
    }
    rightkit_fs::atomic::atomic_write_with_options(target, options, |file| file.write_all(bytes))
        .map_err(|e| match e {
            rightkit_fs::FsError::AlreadyExists(_) => refuse("exists", "a file is already there"),
            other => refuse("io", format!("the export could not be written: {other}")),
        })
}

fn import_error(error: ImportError) -> JobError {
    let code = match &error {
        ImportError::Vault(_) => {
            if let ImportError::Vault(error) = error {
                return vault_error(error);
            }
            "vault_error"
        }
        ImportError::Open => "unlock_failed",
        ImportError::TooLarge { .. } | ImportError::TooManyItems { .. } => "too_large",
        ImportError::Unsupported(_) => "unsupported",
        ImportError::Format { .. } => "format",
        ImportError::Invalid { .. } => "invalid",
        ImportError::Io(_) => "io",
        ImportError::Crypto(_) => "crypto",
    };
    refuse(code, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_password_vault::engine::{
        AgentHook, Caller, CommandSet, DeviceKeyStore, Sink, VaultAccess, VaultCommands,
    };
    use zeroize::Zeroizing;

    #[derive(Default)]
    struct MemKeys(Mutex<Option<Zeroizing<Vec<u8>>>>);

    impl DeviceKeyStore for MemKeys {
        fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
            Ok(lock(&self.0).clone())
        }

        fn save(&self, key: &[u8]) -> Result<(), String> {
            *lock(&self.0) = Some(Zeroizing::new(key.to_vec()));
            Ok(())
        }
    }

    struct NoAgents;

    impl AgentHook for NoAgents {
        fn call(
            &self,
            _: &Caller<'_>,
            _: &str,
            _: &Value,
            _: &VaultAccess<'_>,
        ) -> JobResult<Value> {
            Err(JobError::new("unsupported", "no agents here"))
        }

        fn on_lock(&self) {}
    }

    #[test]
    fn export_without_overwrite_preserves_concurrently_created_destination(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let base = std::env::temp_dir().join(format!(
            "vault-engine-export-race-{}-{}",
            std::process::id(),
            now_secs()
        ));
        let data = base.join("data");
        let out = base.join("out");
        std::fs::create_dir_all(&data)?;
        std::fs::create_dir_all(&out)?;

        let import = ImportHost::new(&data, "Example Vault", Arc::new(|| {}));
        let agents = crate::hook(import.clone(), Arc::new(NoAgents));
        let kdf = KdfParams::minimum();
        let vault: Arc<dyn CommandSet> = Arc::new(
            VaultCommands::new(data.join("vault.rkpv"), kdf, Box::new(MemKeys::default()))
                .with_agent(agents),
        );
        let sink: Sink = Arc::new(|_| {});
        vault
            .call(
                "vault.create",
                &json!({ "account_id": "made-up-account", "password": "synthetic master password" }),
                false,
                &sink,
            )
            .map_err(|e| format!("vault.create: {} {}", e.code, e.message))?;

        let dest = out.join("raced-export.csv");
        let third_party = b"third-party-bytes-must-survive";
        let params = json!({ "path": dest, "overwrite": false });
        let Err(err) = import.export(&params, |_items| {
            // Another writer creates the destination after `target()` checked absence and
            // before `export()` publishes the generated bytes.
            std::fs::write(&dest, third_party).map_err(|e| ImportError::Io(e.to_string()))?;
            Ok((
                Zeroizing::new(b"exported-vault-bytes".to_vec()),
                ExportReport {
                    items: 0,
                    versions_left_out: 0,
                    not_carried: Vec::new(),
                },
            ))
        }) else {
            return Err("export must refuse replacing a concurrently created file".into());
        };
        assert_eq!(err.code, "exists");
        assert_eq!(std::fs::read(&dest)?, third_party);

        // With `overwrite: true`, publication replaces the destination cleanly.
        let overwrite_params = json!({ "path": dest, "overwrite": true });
        import
            .export(&overwrite_params, |_items| {
                Ok((
                    Zeroizing::new(b"exported-vault-bytes".to_vec()),
                    ExportReport {
                        items: 0,
                        versions_left_out: 0,
                        not_carried: Vec::new(),
                    },
                ))
            })
            .map_err(|e| format!("overwrite export failed: {} {}", e.code, e.message))?;
        assert_eq!(std::fs::read(&dest)?, b"exported-vault-bytes");

        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    }
}
