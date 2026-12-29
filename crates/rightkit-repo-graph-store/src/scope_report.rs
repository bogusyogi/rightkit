//! The analysis scope as an answer reports it, with the skip counts the store holds.
use crate::analysis_scope::{
    RepositoryExclude, REPOSITORY_EXCLUDE_FILE, SECRET_ALLOW_PATTERNS, SECRET_DENY_PATTERNS,
};
use serde_json::{json, Value};
use std::path::Path;

const MAX_REPORTED_EXCLUDE_PATTERNS: usize = 200;

/// The analysis scope as an answer reports it: both pattern lists and the skip counts, never a path.
pub fn scope_value(root: &Path, db_path: &Path) -> Value {
    let exclude = RepositoryExclude::load(root);
    let reported = exclude.patterns().len().min(MAX_REPORTED_EXCLUDE_PATTERNS);
    let skipped = if db_path.exists() {
        crate::store::read_scope_skips(db_path)
    } else {
        None
    };
    let skipped = match skipped {
        Some((generation_id, skips)) => json!({
            "known": true,
            "countedAtGeneration": generation_id,
            "secretFiles": skips.denied_files,
            "excludedFiles": skips.excluded_files,
            "excludedDirectories": skips.excluded_directories,
            "unreadable": skips.unreadable,
        }),
        None => json!({"known": false}),
    };
    json!({
        "secretDenyList": {
            "patterns": SECRET_DENY_PATTERNS,
            "allowed": SECRET_ALLOW_PATTERNS,
            "patternCount": SECRET_DENY_PATTERNS.len(),
        },
        "repositoryExcludeList": {
            "file": REPOSITORY_EXCLUDE_FILE,
            "state": exclude.state(),
            "patterns": &exclude.patterns()[..reported],
            "patternCount": exclude.patterns().len(),
            "truncated": exclude.patterns().len() > reported,
        },
        "skipped": skipped,
    })
}
