//! The shell's half of [`rightkit_mail_engine::data_move`]: the copy, the first open of the copy, and the one
//! window that shows them. This process runs nothing else; when it is done it restarts the app.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rightkit_fs::atomic::{AtomicWriteOptions, ReplaceMode};
use rightkit_roots::{AppRoot, AppRootError, MigrateOptions, MigrationOutcome};
use rightkit_tauri_shell::relaunch::{relaunch_self, Protocol};
use rightkit_tauri_shell::single_instance::{
    ClaimFailure, ClaimOptions, ClaimOutcome, InstanceMessage, SingleInstance, SingleInstanceGuard,
};

use super::run::{log_prefix, show_startup_error};
use super::ShellConfig;
use rightkit_mail_engine::data_move::{self, Move, Start, CONFIRMED, PREPARED};
use rightkit_mail_engine::host::host;
use rightkit_mail_engine::ipc;
use rightkit_mail_engine::write_startup_diag;

/// Kept free beyond the copy and the upgrade's backup, for what the upgrade itself writes.
const SPARE_BYTES: u64 = 2_000_000_000;
/// In the data folder once the person has been told about an older database that was not moved.
const OLD_LEFT_TOLD: &str = ".data-move-old-left-told";

fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

/// Hold the old app's single-instance name, so it is neither running now nor able to start.
pub(super) fn claim(config: &ShellConfig) -> Result<SingleInstanceGuard, String> {
    let id = format!("{}-move", config.instance_id);
    let quit_old = config.copy.quit_old;
    let options = match host().identity.legacy_instance_id {
        Some(legacy) => ClaimOptions::with_legacy(legacy).holding_legacy(),
        None => ClaimOptions::default(),
    };
    let message = InstanceMessage::from_process();
    match SingleInstance::claim_with_options(&id, options, message, |_| {}) {
        ClaimOutcome::Primary(guard) => Ok(guard),
        ClaimOutcome::Forwarded => Err(quit_old.into()),
        ClaimOutcome::Failed(reason @ (ClaimFailure::Forward(_) | ClaimFailure::Legacy(_))) => {
            Err(format!("{quit_old}\n\n({reason})"))
        }
        ClaimOutcome::Failed(reason) => Err(format!(
            "{} could not check whether an older copy is running ({reason}).",
            host().identity.product_name
        )),
    }
}

/// A file's size and modified time; `None` when nothing is there.
type Stamp = Option<(u64, SystemTime)>;

fn stamp(path: &Path) -> Result<Stamp, String> {
    let unreadable = |e: std::io::Error| format!("cannot look at {}: {e}", path.display());
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(Some((m.len(), m.modified().map_err(unreadable)?))),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(unreadable(e)),
    }
}

/// What is to be copied: the database and, when it holds anything, its WAL, which SQLite recovers
/// in the new folder. Asked only under [`claim`], so nothing has the database open and a `-shm` is
/// a leftover. The original is never opened.
fn source_stamps(old_dir: &Path, file: &str) -> Result<Vec<(String, u64, SystemTime)>, String> {
    if stamp(&old_dir.join(format!("{file}-journal")))?.is_some() {
        return Err(format!(
            "The old mailbox has an unfinished change on file ({file}-journal), so it was not copied."
        ));
    }
    let Some((len, modified)) = stamp(&old_dir.join(file))? else {
        return Err("The old database is no longer there.".into());
    };
    let mut found = vec![(file.to_string(), len, modified)];
    let wal = format!("{file}-wal");
    if let Some((len, modified)) = stamp(&old_dir.join(&wal))?.filter(|(len, _)| *len > 0) {
        found.push((wal, len, modified));
    }
    Ok(found)
}

/// The copies that interrupted runs left in the new folder or set aside there, for the messages.
fn leftovers(root: &Path) -> String {
    let stale = format!("{}.stale-", host().files.database);
    let mut names = Vec::new();
    let mut total = 0;
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains(".rktmp-") || name.starts_with(&stale) {
            total += entry.metadata().map_or(0, |m| m.len());
            names.push(name);
        }
    }
    if names.is_empty() {
        return String::new();
    }
    format!(
        "\n\nUnfinished copies in {} use {}: {}",
        root.display(),
        gb(total),
        names.join(", ")
    )
}

/// Room for the copy (less what is already there) and the upgrade's backup, which the store makes
/// at 1.1 times the database. An unknown figure is not enough.
fn check_space(root: &Path, size: u64, copied: u64) -> Result<(), String> {
    let need = (size.saturating_mul(21) / 10)
        .saturating_add(SPARE_BYTES)
        .saturating_sub(copied);
    let free = rightkit_fs::free_bytes(root).map_err(|e| {
        format!(
            "Moving your mail needs {} free, and the free space could not be read ({e}).",
            gb(need)
        )
    })?;
    if free < need {
        return Err(format!(
            "Moving your mail needs {} free and {} is available. Free some space first.{}",
            gb(need),
            gb(free),
            leftovers(root)
        ));
    }
    Ok(())
}

/// Keep an unconfirmed copy that no longer matches the original under another name, with its WAL.
/// One that the app has opened is left alone.
fn set_aside(root: &Path, file: &str) -> Result<(), String> {
    for suffix in ["-shm", "-journal", ".store-lock"] {
        if stamp(&root.join(format!("{file}{suffix}")))?.is_some() {
            return Err(format!(
                "The mailbox in {} differs from the original and has been opened, so {} \
                 left both as they are.",
                root.display(),
                host().identity.product_name
            ));
        }
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    // The WAL first: a database is never left beside a WAL that is not its own.
    for suffix in ["-wal", ""] {
        let from = root.join(format!("{file}{suffix}"));
        if stamp(&from)?.is_some() {
            let options = AtomicWriteOptions {
                replace: ReplaceMode::NoReplace,
                ..AtomicWriteOptions::default()
            };
            let aside = root.join(format!("{file}.stale-{secs}{suffix}"));
            rightkit_fs::atomic::publish_file_with(&from, &aside, options)
                .map_err(|e| format!("An unfinished copy could not be set aside: {e}"))?;
        }
    }
    Ok(())
}

/// Copy the database and confirm the copy. `Ok` means the data folder may be used.
fn copy(config: &ShellConfig, job: &Move) -> Result<(), String> {
    let file = host().files.database;
    let failed = |e: AppRootError| format!("The copy failed: {e}");
    let before = source_stamps(&job.old_dir, file)?;
    let root = AppRoot::for_app(&job.new).map_err(failed)?;
    let names: Vec<PathBuf> = before.iter().map(|(name, ..)| name.into()).collect();
    let size = before.iter().map(|(_, len, _)| len).sum();
    let mut may_set_aside = true;
    loop {
        let mut copied = 0;
        for (name, len, _) in &before {
            if stamp(&root.root().join(name))?.is_some_and(|(there, _)| there == *len) {
                copied += len;
            }
        }
        check_space(root.root(), size, copied)?;
        let options = MigrateOptions::strict()
            .include_roots(names.clone())
            .map_err(failed)?;
        match root.migrate_from_with(&job.old_dir, options) {
            // A source that vanished is reported as success with nothing copied. A retry also
            // keeps what an earlier run selected, so there can be more than were asked for.
            Ok(report) => match report.outcome() {
                MigrationOutcome::Migrated { files, .. } if *files >= names.len() as u64 => break,
                other => return Err(format!("The copy did not include {file} ({other:?}).")),
            },
            Err(AppRootError::Collision(_)) if may_set_aside => {
                set_aside(root.root(), file)?;
                may_set_aside = false;
            }
            Err(e) => return Err(failed(e)),
        }
    }
    if source_stamps(&job.old_dir, file)? != before {
        return Err(format!(
            "The original changed while it was being copied. {}",
            config.copy.quit_old
        ));
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| format!("The copy could not be confirmed: {e}"))?
        .as_secs();
    // Write-through on Windows: losing this record after the copy has been opened would stop every
    // later start.
    let options = AtomicWriteOptions {
        replace: ReplaceMode::MoveWriteThrough,
        ..AtomicWriteOptions::default()
    };
    rightkit_fs::atomic::atomic_write_with_options(&root.root().join(CONFIRMED), options, |file| {
        file.write_all(secs.to_string().as_bytes())
    })
    .map_err(|e| format!("The copy could not be confirmed: {e}"))
}

/// The first open of the copy: the store backs it up and upgrades it, and nothing else runs.
fn prepare(config: &ShellConfig, window: &tauri::WebviewWindow) -> Result<(), String> {
    // A JSON string is a JavaScript string literal.
    let status = serde_json::Value::from(config.copy.preparing);
    if let Err(e) = window.eval(format!(
        "document.getElementById('status').textContent = {status}"
    )) {
        write_startup_diag(&format!("data move: progress text not updated: {e}"));
    }
    if !crate::verify_stored_lock()? {
        return Err(format!(
            "{} was not unlocked, so your mail was not prepared.",
            host().identity.product_name
        ));
    }
    let started = Instant::now();
    ipc::start(false, ipc::PREPARE_TIMEOUT, true).map_err(|e| {
        let left = leftovers(&rightkit_mail_store::db::data_dir());
        format!("Your mail could not be prepared: {e}{left}")
    })?;
    ipc::shutdown();
    rightkit_fs::atomic::atomic_write(&rightkit_mail_store::db::data_dir().join(PREPARED), b"")
        .map_err(|e| format!("The preparation could not be recorded: {e}"))?;
    write_startup_diag(&format!(
        "data move: database prepared in {} ms",
        started.elapsed().as_millis()
    ));
    Ok(())
}

/// Tell the person, once, that an older mailbox was left where it is.
pub(super) fn tell_old_left(config: &ShellConfig, old_dir: &Path) {
    write_startup_diag("an older database exists; the data folder's own is used");
    let told = rightkit_mail_store::db::data_dir().join(OLD_LEFT_TOLD);
    if told.exists() {
        return;
    }
    show_startup_error(
        config,
        config.copy.old_left_title,
        &(config.copy.old_left_body)(&old_dir.display().to_string()),
    );
    if let Err(e) = rightkit_fs::atomic::atomic_write(&told, b"") {
        write_startup_diag(&format!("the older-mailbox notice was not recorded: {e}"));
    }
}

/// The move if it is still due, then the schema upgrade, where the person can see both. The guard
/// it returns keeps the old app out until the restart.
fn work(
    config: &ShellConfig,
    window: &tauri::WebviewWindow,
) -> Result<SingleInstanceGuard, String> {
    let claim = claim(config)?;
    // Asked again under the claim: another launch may have finished the move.
    if let Start::Move(job) = data_move::check()? {
        let started = Instant::now();
        copy(config, &job)?;
        data_move::ensure_usable()?;
        write_startup_diag(&format!(
            "data move: copied and verified in {} ms",
            started.elapsed().as_millis()
        ));
    }
    if matches!(data_move::check()?, Start::Prepare) {
        prepare(config, window)?;
    }
    Ok(claim)
}

fn fail(config: &ShellConfig, reason: &str) {
    write_startup_diag(&format!("data move failed: {reason}"));
    eprintln!("[{}] data move failed: {reason}", log_prefix(config));
    show_startup_error(
        config,
        config.copy.move_failed_title,
        &format!("{reason}\n\n{}", config.copy.move_failed_footer),
    );
}

fn open(
    config: &'static ShellConfig,
    app: &tauri::App,
    relaunch: Protocol,
) -> Result<(), Box<dyn std::error::Error>> {
    let label = config.data_move.label;
    let (width, height) = config.data_move.inner_size;
    let url = tauri::Url::parse(&format!("{label}://localhost/"))?;
    let window =
        tauri::WebviewWindowBuilder::new(app, label, tauri::WebviewUrl::CustomProtocol(url))
            .title(host().identity.product_name)
            .inner_size(width, height)
            .resizable(false)
            .center()
            .build()?;
    let handle = app.handle().clone();
    std::thread::Builder::new()
        .name(label.into())
        .spawn(move || {
            // A panic must not leave a window that cannot be closed.
            let done =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(config, &window)))
                    .unwrap_or_else(|_| Err("The move stopped unexpectedly.".into()))
                    .and_then(|_claim| relaunch_self(&handle, &relaunch, "data move", None));
            if let Err(reason) = done {
                fail(config, &reason);
                handle.exit(1);
            }
        })?;
    Ok(())
}

/// Move (`job`) and prepare the database behind a progress window, then restart.
pub(super) fn run(config: &'static ShellConfig, job: Option<Move>, relaunch: Protocol) {
    let status = match job {
        Some(job) => {
            let size = fs::metadata(job.old_dir.join(host().files.database)).map_or(0, |m| m.len());
            (config.copy.moving)(&gb(size))
        }
        None => config.copy.preparing.into(),
    };
    let html = (config.data_move.page)(&status).into_bytes();
    let mut context = (config.context)();
    // Only the progress window: the app's own would load the front end.
    context.config_mut().app.windows.clear();
    let shown = tauri::Builder::default()
        // No Quit menu item: a quit would leave the copy unfinished.
        .enable_macos_default_menu(false)
        .register_uri_scheme_protocol(config.data_move.label, move |_ctx, _request| {
            tauri::http::Response::builder()
                .header(
                    tauri::http::header::CONTENT_TYPE,
                    "text/html; charset=utf-8",
                )
                .body(html.clone())
                .unwrap_or_default()
        })
        .on_window_event(|_window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
            }
        })
        .setup(move |app| {
            if let Err(e) = open(config, app, relaunch) {
                fail(config, &e.to_string());
                app.handle().exit(1);
            }
            Ok(())
        })
        .run(context);
    if let Err(e) = shown {
        fail(config, &e.to_string());
    }
}
