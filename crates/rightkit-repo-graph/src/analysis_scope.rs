//! Analysis scope: the default secret-file deny list and the per-repository exclude list.
//!
//! A denied or excluded file is never read: it produces no node, no hash and no text, and no scan
//! record. Only the pattern lists and the counts of files skipped are reported, never a path.

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

/// The repository-root file that lists the paths Blueprint leaves out, in gitignore syntax.
pub const REPOSITORY_EXCLUDE_FILE: &str = ".blueprintignore";

/// The `artifact_state` name under which the last skip counts are recorded.
pub const ANALYSIS_SCOPE_ARTIFACT: &str = "analysis-scope";

const MAX_EXCLUDE_FILE_BYTES: u64 = 262_144;
const MAX_REPORTED_EXCLUDE_PATTERNS: usize = 200;

/// File names never read, matched case-insensitively on the leaf name at any depth.
pub const SECRET_DENY_PATTERNS: &[&str] = &[
    ".env",
    ".env.*",
    "*.pem",
    "*.key",
    "*.p12",
    "*.pfx",
    "id_rsa*",
    "id_ed25519*",
    "id_ecdsa*",
    "credentials",
    "secrets",
    "credentials.json",
    "credentials.yaml",
    "credentials.yml",
    "credentials.toml",
    "credentials.ini",
    "credentials.xml",
    "credentials.txt",
    "secrets.json",
    "secrets.yaml",
    "secrets.yml",
    "secrets.toml",
    "secrets.ini",
    "secrets.xml",
    "secrets.txt",
    ".npmrc",
    ".pypirc",
    ".netrc",
    ".git-credentials",
    "*.keystore",
    "*.jks",
];

/// Names that match a deny pattern but are templates, so they stay in scope.
pub const SECRET_ALLOW_PATTERNS: &[&str] = &[".env.example", ".env.sample", ".env.template"];

/// Counts of what a walk left out: by the deny list, by the exclude list, or for want of permission.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeSkips {
    pub denied_files: u64,
    pub excluded_files: u64,
    pub excluded_directories: u64,
    /// Files and folders the user may not read.
    #[serde(default)]
    pub unreadable: u64,
}

fn secret_matcher() -> &'static Gitignore {
    static MATCHER: OnceLock<Gitignore> = OnceLock::new();
    MATCHER.get_or_init(|| {
        let mut builder = GitignoreBuilder::new("");
        let _ = builder.case_insensitive(true);
        for pattern in SECRET_DENY_PATTERNS {
            let _ = builder.add_line(None, pattern);
        }
        for pattern in SECRET_ALLOW_PATTERNS {
            let _ = builder.add_line(None, &format!("!{pattern}"));
        }
        builder.build().unwrap_or_else(|_| Gitignore::empty())
    })
}

/// True when a file's leaf name is on the secret deny list.
pub fn is_secret_file(name: &str) -> bool {
    secret_matcher().matched(Path::new(name), false).is_ignore()
}

/// The repository's own exclude list, read from `.blueprintignore` at the repository root.
pub struct RepositoryExclude {
    matcher: Gitignore,
    patterns: Vec<String>,
    state: &'static str,
}

impl RepositoryExclude {
    pub fn empty() -> Self {
        Self {
            matcher: Gitignore::empty(),
            patterns: Vec::new(),
            state: "absent",
        }
    }

    pub fn load(root: &Path) -> Self {
        let file = root.join(REPOSITORY_EXCLUDE_FILE);
        let Ok(metadata) = fs::metadata(&file) else {
            return Self::empty();
        };
        if !metadata.is_file() {
            return Self::empty();
        }
        if metadata.len() > MAX_EXCLUDE_FILE_BYTES {
            return Self {
                state: "too_large",
                ..Self::empty()
            };
        }
        let Ok(text) = fs::read_to_string(&file) else {
            return Self {
                state: "unreadable",
                ..Self::empty()
            };
        };
        let patterns: Vec<String> = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(str::to_owned)
            .collect();
        let mut builder = GitignoreBuilder::new(root);
        let invalid = builder.add(&file).is_some();
        let Ok(matcher) = builder.build() else {
            return Self {
                state: "invalid",
                ..Self::empty()
            };
        };
        Self {
            matcher,
            patterns,
            state: if invalid {
                "loaded_with_invalid_patterns"
            } else {
                "loaded"
            },
        }
    }

    /// True when a directory (repository-relative path) matches the exclude list.
    pub fn dir_excluded(&self, relative: &str) -> bool {
        !relative.is_empty()
            && self
                .matcher
                .matched_path_or_any_parents(Path::new(relative), true)
                .is_ignore()
    }

    /// True when a file, or any directory above it, matches the exclude list.
    pub fn file_excluded(&self, relative: &str) -> bool {
        !relative.is_empty()
            && self
                .matcher
                .matched_path_or_any_parents(Path::new(relative), false)
                .is_ignore()
    }

    /// True when a changed file stays out of working-tree reads, path and content: it is on the
    /// secret deny list or excluded here. The exclude list itself always counts, so an edit to it
    /// is noticed.
    pub(crate) fn withholds(&self, relative: &str) -> bool {
        let leaf = relative.rsplit('/').next().unwrap_or(relative);
        is_secret_file(leaf)
            || (relative != REPOSITORY_EXCLUDE_FILE && self.file_excluded(relative))
    }

    pub fn patterns(&self) -> &[String] {
        &self.patterns
    }

    pub fn state(&self) -> &'static str {
        self.state
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_names_are_denied() {
        for name in [
            ".env",
            ".env.local",
            ".ENV.production",
            "server.pem",
            "tls.key",
            "a.p12",
            "a.pfx",
            "id_rsa",
            "id_rsa.pub",
            "id_ed25519",
            "id_ecdsa",
            "credentials.json",
            "secrets.yaml",
            ".npmrc",
            ".pypirc",
            ".netrc",
            ".git-credentials",
            "release.keystore",
            "release.jks",
        ] {
            assert!(is_secret_file(name), "{name}");
        }
    }

    #[test]
    fn templates_and_source_stay_in_scope() {
        for name in [
            ".env.example",
            ".env.sample",
            ".env.template",
            "main.rs",
            "environment.ts",
            "package.json",
            "secrets.rs",
            "credentials.ts",
            "credentials_store.py",
        ] {
            assert!(!is_secret_file(name), "{name}");
        }
    }

    #[test]
    fn exclude_list_applies_to_files_and_parents() {
        let root = std::env::temp_dir().join(format!(
            "rightkit-repo-graph-exclude-{}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join(REPOSITORY_EXCLUDE_FILE),
            "# logs\ndogfood/evidence/\n*.log\n",
        )
        .unwrap();
        let exclude = RepositoryExclude::load(&root);
        assert_eq!(exclude.state(), "loaded");
        assert_eq!(exclude.patterns().len(), 2);
        assert!(exclude.dir_excluded("dogfood/evidence"));
        assert!(exclude.file_excluded("dogfood/evidence/run.json"));
        assert!(exclude.file_excluded("a/b/out.log"));
        assert!(!exclude.file_excluded("dogfood/src/lib.rs"));
        let _ = fs::remove_dir_all(&root);
    }
}
