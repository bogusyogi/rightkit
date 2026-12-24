//! The `duplicates` verb: scan the named paths and compare the contents of their files.

use rightkit_app_cli::args::{take_number, take_u64_option};
use rightkit_app_cli::paths::resolve_path;
use serde_json::{Value, json};

use super::CliFailure;
use crate::{ScanOptions, scan_paths};

/// `admit` refuses the command when the app has switched it off.
pub fn run(
    admit: &dyn Fn() -> Result<(), CliFailure>,
    mut arguments: Vec<String>,
) -> Result<Value, CliFailure> {
    admit()?;
    let min_bytes = take_u64_option(&mut arguments, "--min-size")?
        .unwrap_or(crate::duplicates::DEFAULT_MIN_DUPLICATE_BYTES);
    let max_files = take_number(&mut arguments, "--max-files", 100_000)?;
    let max_total_read_bytes = take_u64_option(&mut arguments, "--max-read-bytes")?
        .unwrap_or(crate::duplicates::DEFAULT_MAX_TOTAL_READ_BYTES);
    let seconds = take_number(&mut arguments, "--seconds", 30)?;
    if max_files == 0
        || max_files > 100_000
        || max_total_read_bytes == 0
        || max_total_read_bytes > (8u64 << 30)
        || seconds == 0
        || seconds > 120
    {
        return Err("duplicate limits: files 1–100000; read bytes 1–8GiB; seconds 1–120".into());
    }
    if arguments.is_empty() || arguments.iter().any(|path| path.starts_with('-')) {
        return Err("duplicates requires explicit scan paths".into());
    }
    let roots = arguments
        .iter()
        .map(|path| resolve_path(path))
        .collect::<Result<Vec<_>, _>>()?;
    let report = scan_paths(
        &roots,
        &ScanOptions {
            max_entries: max_files,
            ..Default::default()
        },
    );
    let paths: Vec<_> = report
        .entries
        .iter()
        .filter(|entry| {
            entry.metadata.kind == crate::EntryKind::File
                && !entry.metadata.is_placeholder
                && entry.metadata.metadata_complete
        })
        .map(|entry| entry.path.clone())
        .collect();
    let duplicates = crate::duplicates::find_duplicates(
        &paths,
        &crate::duplicates::DuplicateOptions {
            min_bytes,
            max_files,
            max_total_read_bytes,
            deadline: std::time::Duration::from_secs(seconds as u64),
        },
    );
    Ok(json!({
        "schema_version": 1,
        "duplicates": duplicates,
        "scan_incomplete": report.accounting.incomplete,
        "scan_diagnostics": report.incomplete_reasons,
        "actions_enabled": false,
    }))
}
