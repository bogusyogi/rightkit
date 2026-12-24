//! The `scan` verb: scan the named paths, evaluate the cleanup rules and optionally save.

use std::fs;
use std::path::PathBuf;

use rightkit_app_cli::args::take_number;
use rightkit_app_cli::paths::{
    canonical_nearest_existing, ensure_state_directory_outside_roots, resolve_path,
};
use serde_json::{Value, json};

use super::{CliFailure, take_flag, take_option};
use crate::excluded_scan::{ExcludingProvider, mark_excluded, scan_metadata};
use crate::scan::{DEFAULT_MAX_DEPTH, DEFAULT_MAX_ENTRIES, DEPTH_LIMIT, ENTRY_LIMIT};
use crate::{ScanOptions, StdFilesystemProvider, rules, scan_paths, scan_with_provider, store};

/// What the app supplies to the scan command.
pub struct ScanCli<'a> {
    /// Refuses the command when the app has switched it off.
    pub admit: &'a dyn Fn() -> Result<(), CliFailure>,
    /// The state folder.
    pub state: &'a dyn Fn() -> Result<PathBuf, String>,
    pub rules: &'a [rules::Rule],
    /// The names of the running processes.
    pub process_names: &'a dyn Fn() -> Vec<String>,
}

/// Takes `--max-depth` and `--max-entries`.
pub fn limits_for_scan(arguments: &mut Vec<String>) -> Result<(usize, usize), String> {
    let max_depth = take_number(arguments, "--max-depth", DEFAULT_MAX_DEPTH)?;
    let max_entries = take_number(arguments, "--max-entries", DEFAULT_MAX_ENTRIES)?;
    if max_depth > DEPTH_LIMIT || max_entries > ENTRY_LIMIT || max_entries == 0 {
        return Err(format!(
            "scan limits: depth ≤ {DEPTH_LIMIT}; entries 1–{ENTRY_LIMIT}"
        ));
    }
    Ok((max_depth, max_entries))
}

pub fn run(app: &ScanCli<'_>, mut arguments: Vec<String>) -> Result<Value, CliFailure> {
    (app.admit)()?;
    let (max_depth, max_entries) = limits_for_scan(&mut arguments)?;
    let save = take_flag(&mut arguments, "--save");
    let exclude_state = take_option(&mut arguments, "--exclude-state")?
        .map(|path| resolve_path(&path))
        .transpose()?;
    if exclude_state.is_some() && !save {
        return Err("--exclude-state requires --save".into());
    }
    if arguments.is_empty() {
        return Err("scan requires explicit paths".into());
    }
    if arguments.iter().any(|p| p.starts_with('-')) {
        return Err("unknown scan option".into());
    }
    let paths = arguments
        .iter()
        .map(|path| {
            #[cfg(windows)]
            let path = &path.replace('/', "\\");
            resolve_path(path)
        })
        .collect::<Result<Vec<_>, _>>()?;
    for path in &paths {
        if let Err(error) = fs::symlink_metadata(path)
            && error.kind() == std::io::ErrorKind::NotFound
        {
            return Err(format!("scan path not found: {} ({error})", path.display()).into());
        }
    }
    let state_directory = if save { Some((app.state)()?) } else { None };
    let excluded_state = if let Some(excluded) = exclude_state {
        let state_directory = state_directory
            .as_deref()
            .ok_or("--exclude-state requires --save")?;
        let canonical_state = canonical_nearest_existing(state_directory)?;
        let canonical_excluded = canonical_nearest_existing(&excluded)?;
        if canonical_state != canonical_excluded {
            return Err("--exclude-state must match --state-dir".into());
        }
        let inside_root = paths.iter().any(|root| {
            canonical_nearest_existing(root)
                .map(|root| canonical_excluded == root || canonical_excluded.starts_with(root))
                .unwrap_or(false)
        });
        if !inside_root {
            return Err("--exclude-state must be inside selected scan roots".into());
        }
        Some(canonical_excluded)
    } else {
        if let Some(state_directory) = state_directory.as_deref() {
            ensure_state_directory_outside_roots(state_directory, &paths)?;
        }
        None
    };
    let options = ScanOptions {
        max_depth,
        max_entries,
        ..Default::default()
    };
    let scan_roots = excluded_state
        .as_deref()
        .map(|_| {
            paths
                .iter()
                .map(|path| canonical_nearest_existing(path))
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()?
        .unwrap_or_else(|| paths.clone());
    let mut report = if let Some(excluded) = excluded_state.as_deref() {
        scan_with_provider(
            &ExcludingProvider {
                inner: StdFilesystemProvider,
                excluded: excluded.to_path_buf(),
            },
            &scan_roots,
            &options,
        )
    } else {
        scan_paths(&scan_roots, &options)
    };
    if let Some(excluded) = excluded_state.as_deref() {
        mark_excluded(&mut report, excluded);
    }
    let chrome_running = (app.process_names)()
        .iter()
        .any(|name| name.to_ascii_lowercase().contains("chrome"));
    let rows = scan_metadata(&report, chrome_running);
    let findings = rules::evaluate_all(app.rules, &rows);
    let snapshot = store::Snapshot::new(report, findings);
    let saved_to = state_directory
        .as_deref()
        .map(|directory| store::save(directory, &snapshot).map_err(|e| e.to_string()))
        .transpose()?;
    if let Some(state_directory) = state_directory.as_deref() {
        if let Err(error) = store::prune(state_directory, store::KEEP_SNAPSHOTS) {
            eprintln!("could not prune the old snapshots: {error}");
        }
        let mut activity = crate::activity::DurableActivityLedger::open(state_directory)
            .map_err(|e| e.to_string())?;
        activity
            .record(crate::activity::ActivityEvent {
                id: snapshot.id.clone(),
                occurred_at: snapshot.created_at,
                kind: crate::activity::ActivityKind::Scan {
                    logical_bytes: snapshot.report.accounting.logical_bytes,
                    attributed_bytes: snapshot.report.accounting.attributed_allocation_bytes,
                },
            })
            .map_err(|e| e.to_string())?;
    }
    Ok(json!({"snapshot":snapshot,"saved_to":saved_to}))
}
