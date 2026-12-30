//! The encrypted backup in a browser: the file the desktop writes (`rightkit-vault-sync::backup`), so one made in
//! either opens in the other.
#![deny(unsafe_code)]

use rightkit_password_vault::attachment::FIELD_PREFIX;
use rightkit_password_vault::Vault;
use rightkit_vault_sync::backup;
use rightkit_vault_sync::header::Header;
use serde::Serialize;
use zeroize::Zeroizing;

use crate::app::app;
use crate::error::{from_vault, Code, CoreError, Result};
use crate::session::{
    check_capacity, check_id, check_password, seconds, to_json, to_params, Core, FIRST_DOWNLOAD,
};
use crate::wire::{FileProbe, KdfWire};
use crate::MAX_PERSISTED_BYTES;

/// A backup file to save.
#[derive(Debug)]
pub struct BackupFile {
    pub bytes: Vec<u8>,
    pub name: String,
    /// Attached files the file does not hold.
    pub attachments_left_out: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Restored {
    account: String,
    /// When the backup was made, in Unix seconds.
    created_at: u64,
    items: usize,
    in_trash: usize,
    folders: usize,
    attachments_left_out: usize,
}

fn attachments(vault: &Vault) -> Result<usize> {
    let trashed = vault.trashed().map_err(from_vault)?;
    Ok(vault
        .list()
        .map_err(from_vault)?
        .iter()
        .chain(trashed.iter().map(|item| &item.summary))
        .flat_map(|item| &item.secret_fields)
        .filter(|field| field.starts_with(FIELD_PREFIX))
        .count())
}

fn invalid() -> CoreError {
    CoreError::new(
        Code::BackupInvalid,
        "That file is not a backup of this app, or it was altered.",
    )
}

impl Core {
    /// The whole vault, sealed. The master password is checked before anything is made.
    pub fn export_backup(
        &mut self,
        password: Zeroizing<String>,
        now_seconds: f64,
    ) -> Result<BackupFile> {
        self.check_open()?;
        let now = seconds(now_seconds)?;
        check_password(&password)?;
        self.vault_mut()
            .confirm_password(&password)
            .map_err(from_vault)?;
        drop(password);
        let skeleton = self.vault_mut().skeleton_bytes().map_err(from_vault)?;
        let header = Header::from_file(&skeleton).ok_or_else(CoreError::internal)?;
        let file = self.vault().to_bytes().map_err(from_vault)?;
        let prefix = app().id;
        // A browser issues no recovery generation: a desktop keeps the higher of its own and this.
        let bytes = backup::encode(
            &backup::format(prefix),
            self.account(),
            now,
            0,
            &header,
            &file,
        )
        .ok_or_else(CoreError::internal)?;
        // `restore_backup` reads no larger one: a file nobody can bring back here is worse than none.
        if bytes.len() > MAX_PERSISTED_BYTES {
            return Err(CoreError::new(
                Code::Memory,
                "This vault is too large for a backup in the browser. Make it in the desktop app.",
            ));
        }
        Ok(BackupFile {
            bytes,
            name: format!("{prefix}-backup-{now}{}", backup::EXTENSION),
            attachments_left_out: attachments(self.vault())?,
        })
    }

    /// Opens a backup as a new vault of this browser, which syncs with nothing. `vault_present` is whether storage
    /// holds a vault: it is never replaced. Returns the core and the report.
    pub fn restore_backup(
        bytes: &[u8],
        password: Zeroizing<String>,
        device_id: &str,
        vault_present: bool,
    ) -> Result<(Core, String)> {
        if vault_present {
            return Err(CoreError::new(
                Code::VaultExists,
                "This browser already holds a vault. A backup is restored only where there is none.",
            ));
        }
        check_password(&password)?;
        check_id(device_id)?;
        if bytes.len() > MAX_PERSISTED_BYTES {
            return Err(CoreError::new(
                Code::Memory,
                "This vault has more stored data than this build will open.",
            ));
        }
        let found = backup::parse(bytes, &backup::format(app().id)).ok_or_else(invalid)?;
        let probe: FileProbe = serde_json::from_slice(&found.file).map_err(|_| invalid())?;
        let kdf = to_params(KdfWire {
            memory_kib: probe.kdf.memory_kib,
            iterations: probe.kdf.iterations,
            lanes: probe.kdf.lanes,
        })?;
        check_capacity(&kdf, found.file.len())?;
        let mut vault = Vault::open_from_bytes(&found.file).map_err(from_vault)?;
        check_id(vault.account()).map_err(|_| invalid())?;
        if vault.account() != found.account {
            return Err(invalid());
        }
        vault.unlock(&password).map_err(from_vault)?;
        drop(password);
        if !found.header_matches(&vault.to_bytes().map_err(from_vault)?) {
            return Err(invalid());
        }
        // What was true of the device the backup was made on is not true here.
        for record in [FIRST_DOWNLOAD, "unshown-recovery-code"] {
            vault.set_local_record(record, None).map_err(from_vault)?;
        }
        let report = to_json(&Restored {
            account: found.account,
            created_at: found.created_at,
            items: vault.list().map_err(from_vault)?.len(),
            in_trash: vault.trashed().map_err(from_vault)?.len(),
            folders: vault.collection_names().map_err(from_vault)?.len(),
            attachments_left_out: attachments(&vault)?,
        })?;
        let core = Core::over(vault, device_id.to_string(), None, bytes.len() as u64);
        Ok((core, report))
    }
}
