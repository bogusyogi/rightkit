//! The installer of the version an app had before an automatic upgrade, kept in a store the host
//! owns, and the Undo that runs it again. An upgrade is undoable only when winget downloaded
//! exactly that version from the same source and the file was hashed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rightkit_fs::digest::{sha256_bytes, sha256_file};
use serde::{Deserialize, Serialize};

use super::run_installer;
use super::updates::{AppUpdate, UPGRADE_TIMEOUT, UpdateReport, run_winget, safe_argument};

const RECORDS: &str = "previous.json";
const RESTART_REQUIRED: u32 = 3010;
const UNDONE: &str = "Automatic update held: you undid the last one.";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Previous {
    pub id: String,
    pub source: String,
    pub path: String,
    pub name: String,
    pub version: String,
    pub installer: PathBuf,
    pub sha256: String,
    /// The version an automatic upgrade left behind; set only while Undo is offered.
    #[serde(default)]
    pub upgraded_to: Option<String>,
    /// Why this id is no longer upgraded automatically.
    #[serde(default)]
    pub held: Option<String>,
}

/// Every record of `store`, by winget id. A store with no record file has none.
pub fn records(store: &Path) -> Result<HashMap<String, Previous>, String> {
    let text = match std::fs::read(store.join(RECORDS)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(error) => return Err(format!("The saved installers could not be read: {error}")),
    };
    serde_json::from_slice(&text)
        .map_err(|error| format!("The saved installer list is damaged: {error}"))
}

/// Writes `record` into the store's record file.
pub fn save(store: &Path, record: &Previous) -> Result<(), String> {
    let mut all = records(store)?;
    all.insert(record.id.clone(), record.clone());
    let failed = |error: std::io::Error| format!("The saved installer could not be noted: {error}");
    std::fs::create_dir_all(store).map_err(failed)?;
    let text = serde_json::to_vec(&all)
        .map_err(|error| format!("The saved installer could not be noted: {error}"))?;
    let partial = store.join(format!("{RECORDS}.partial"));
    std::fs::write(&partial, text).map_err(failed)?;
    std::fs::rename(&partial, store.join(RECORDS)).map_err(failed)
}

fn files_in(dir: &Path, manifest: bool) -> Result<Vec<PathBuf>, String> {
    let failed = |error: std::io::Error| format!("The download folder could not be read: {error}");
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(failed)? {
        let path = entry.map_err(failed)?.path();
        let yaml = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"));
        if path.is_file() && yaml == manifest {
            found.push(path);
        }
    }
    Ok(found)
}

/// Downloads the installer of `version`, the one installed now, and hashes it. Nothing is noted
/// in the record file; the caller does that with [`save`].
pub fn keep_previous(
    store: &Path,
    row: &AppUpdate,
    id: &str,
    source: &str,
    version: &str,
) -> Result<Previous, String> {
    if !safe_argument(id) || !safe_argument(version) || !safe_argument(source) {
        return Err("winget gave a value that cannot be used.".into());
    }
    let dir = store.join(sha256_bytes(
        format!("{source}\n{id}\n{version}").as_bytes(),
    ));
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("The download folder could not be made: {error}"))?;
    let folder = dir.to_string_lossy().into_owned();
    let (code, _) = run_winget(
        &[
            "download",
            "--id",
            id,
            "--exact",
            "--version",
            version,
            "--source",
            source,
            "--download-directory",
            &folder,
            "--disable-interactivity",
            "--accept-source-agreements",
            "--accept-package-agreements",
        ],
        UPGRADE_TIMEOUT,
        false,
    )?;
    if code != 0 {
        return Err(format!(
            "winget could not download version {version} (code {code:#x})."
        ));
    }
    let mut installers = files_in(&dir, false)?;
    let (Some(installer), true) = (installers.pop(), installers.is_empty()) else {
        return Err("winget did not leave exactly one installer.".into());
    };
    let sha256 = sha256_file(&installer)
        .map_err(|error| format!("The downloaded installer could not be read: {error}"))?;
    let record = Previous {
        id: id.to_string(),
        source: source.to_string(),
        path: row.path.clone(),
        name: row.name.clone(),
        version: version.to_string(),
        installer,
        sha256,
        upgraded_to: None,
        held: None,
    };
    silent_command(&record)?;
    Ok(record)
}

fn manifest_value<'a>(manifest: &'a str, key: &str) -> Option<&'a str> {
    manifest.lines().find_map(|line| {
        let rest = line
            .trim_start()
            .trim_start_matches("- ")
            .strip_prefix(key)?;
        let value = rest.strip_prefix(':')?.trim().trim_matches(['"', '\'']);
        (!value.is_empty()).then_some(value)
    })
}

fn silent_command(record: &Previous) -> Result<std::process::Command, String> {
    let dir = record
        .installer
        .parent()
        .ok_or("The saved installer has no folder.")?;
    let manifest = files_in(dir, true)?
        .first()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    let kind = manifest_value(&manifest, "InstallerType")
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let extension = record
        .installer
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if extension == "msi" {
        let mut command = rightkit_child_process::command_std("msiexec.exe");
        command
            .arg("/i")
            .arg(&record.installer)
            .args(["/qn", "/norestart"]);
        return Ok(command);
    }
    let switches: Vec<&str> = match (manifest_value(&manifest, "Silent"), kind.as_str()) {
        (Some(silent), _) => silent.split_whitespace().collect(),
        (None, "inno") => vec!["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"],
        (None, "nullsoft") => vec!["/S"],
        (None, "burn" | "wix") => vec!["/quiet", "/norestart"],
        _ => return Err("This installer has no silent way to run, so it was not run.".into()),
    };
    if extension != "exe" {
        return Err("This kind of installer cannot be run again, so it was not run.".into());
    }
    let mut command = rightkit_child_process::command_std(&record.installer);
    command.args(switches);
    Ok(command)
}

fn reinstall(
    record: &Previous,
    read_version: &dyn Fn(&str) -> Option<String>,
) -> Result<(), String> {
    let now = sha256_file(&record.installer)
        .map_err(|error| format!("The saved installer could not be read: {error}"))?;
    if now != record.sha256 {
        return Err("The saved installer has changed, so it was not run.".into());
    }
    let (code, _) = run_installer(
        silent_command(record)?,
        UPGRADE_TIMEOUT,
        "the saved installer",
        "The saved installer is missing.",
    )?;
    if code != 0 && code != RESTART_REQUIRED {
        return Err(format!("The saved installer refused (code {code})."));
    }
    match read_version(&record.path) {
        Some(version) if version == record.version => Ok(()),
        Some(version) => Err(format!(
            "The saved installer finished, but the app still shows version {version}."
        )),
        None => Err("The app's version could not be read afterwards.".into()),
    }
}

/// The record Undo would use for the app at `path`.
pub fn undo_target(store: &Path, path: &str) -> Result<Option<Previous>, String> {
    Ok(records(store)?
        .into_values()
        .find(|record| record.path == path && record.upgraded_to.is_some()))
}

/// Puts the previous version of `record` back and reads it. Ok only when the version equals the
/// previous one. Either way the id is not upgraded automatically again.
pub fn restore(
    store: &Path,
    mut record: Previous,
    read_version: &dyn Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let outcome = reinstall(&record, read_version);
    match &outcome {
        Ok(()) => {
            record.upgraded_to = None;
            record.held = Some(UNDONE.to_string());
        }
        Err(reason) => record.held = Some(format!("Automatic update held: {reason}")),
    }
    save(store, &record)?;
    outcome.map(|()| record.version)
}

/// `report` with one row, `state` "undo", for each app Undo can put back: `installed_version` is
/// what it has now and `latest_version` what Undo restores.
pub fn with_undo(mut report: UpdateReport, store: &Path) -> Result<UpdateReport, String> {
    for record in records(store)?.into_values() {
        if record.upgraded_to.is_none() || report.apps.iter().any(|row| row.path == record.path) {
            continue;
        }
        report.apps.push(AppUpdate {
            path: record.path,
            name: record.name,
            bundle_id: None,
            installed_version: record.upgraded_to,
            source: "winget".into(),
            state: "undo".into(),
            latest_version: Some(record.version),
            cask: None,
            store_url: None,
            reason: record.held,
            checked_at: report.checked_at.unwrap_or_default(),
        });
    }
    Ok(report)
}
