//! A scan root given through the macOS `/var` alias, which the scan would otherwise refuse as a link.
#![cfg(unix)]

use rightkit_disk_cleanup::{ScanOptions, scan};
use std::fs;
use std::path::Path;

#[test]
fn root_given_through_var_alias_is_scanned() {
    let var = Path::new("/var");
    if !fs::symlink_metadata(var).is_ok_and(|m| m.file_type().is_symlink()) {
        return; // platform has no /var symlink
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let canon_var = fs::canonicalize(var).unwrap();
    // `/var/tmp` is the temporary folder that is reached through the alias.
    let real = canon_var
        .join("tmp")
        .join(format!("rightkit-alias-{}-{nanos}", std::process::id()));
    fs::create_dir(&real).expect("create a folder under /var/tmp");
    fs::write(real.join("a.txt"), b"hello").unwrap();
    let alias = var.join(real.strip_prefix(&canon_var).unwrap());
    let report = scan(&[alias], &ScanOptions::default());
    let found = report.entries.iter().any(|e| e.path.ends_with("a.txt"));
    let _ = fs::remove_dir_all(&real);
    assert!(
        found,
        "entries missing: {:?} {:?}",
        report.skipped_links, report.inspection_errors
    );
}
