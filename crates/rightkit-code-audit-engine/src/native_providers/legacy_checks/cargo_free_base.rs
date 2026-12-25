//! Test fixtures only, shared with the provider-equivalence integration test.
//!
//! Cargo merges `.cargo` configuration from every ancestor of its working
//! directory, so a resolution copy is provable only under a base with none.
//! The host temp directory is not such a base when its drive or user profile
//! holds Cargo configuration.
use std::{fs, io::ErrorKind, path::PathBuf};

pub fn cargo_config_free_base() -> PathBuf {
    let mut candidates: Vec<PathBuf> = std::env::var_os("RUNNER_TEMP")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    candidates.push(std::env::temp_dir());
    if cfg!(windows) {
        // Shared, user-writable directories outside every user profile.
        candidates.extend(
            ["ProgramData", "PUBLIC"]
                .into_iter()
                .filter_map(std::env::var_os)
                .map(PathBuf::from),
        );
    }
    candidates
        .iter()
        .find(|base| {
            fs::canonicalize(base).is_ok_and(|base| {
                base.ancestors().all(|ancestor| {
                    ["config", "config.toml"].into_iter().all(|name| {
                        matches!(
                            fs::symlink_metadata(ancestor.join(".cargo").join(name)),
                            Err(error) if error.kind() == ErrorKind::NotFound
                        )
                    })
                })
            })
        })
        .cloned()
        .unwrap_or_else(|| panic!("no temp base free of Cargo configuration: {candidates:?}"))
}
