//! Content-keyed diagnostic result cache: broad keys, a byte quota, least-recently-used eviction.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::diagnostic_problem::Problem;
use crate::sensor_key::{digest_parts, SensorLanguage};

pub const DEFAULT_QUOTA_BYTES: u64 = 500 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyLevel {
    Syntax,
    LocalLint,
    Semantic,
    TestEvidence,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DiagnosticKey {
    pub level: KeyLevel,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceDigest {
    pub path: String,
    pub digest: String,
}

fn source_closure_digest(sources: &[SourceDigest]) -> String {
    let mut sorted: Vec<&SourceDigest> = sources.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    let mut parts: Vec<&str> = Vec::with_capacity(sorted.len() * 2);
    for source in sorted {
        parts.push(&source.path);
        parts.push(&source.digest);
    }
    digest_parts(&parts)
}

impl DiagnosticKey {
    pub fn syntax(content_digest: &str, language: SensorLanguage, parser_version: &str) -> Self {
        Self {
            level: KeyLevel::Syntax,
            digest: digest_parts(&["syntax", content_digest, language.as_str(), parser_version]),
        }
    }

    pub fn local_lint(
        content_digest: &str,
        effective_lint_config_digest: &str,
        linter_version: &str,
        path_context: &str,
    ) -> Self {
        Self {
            level: KeyLevel::LocalLint,
            digest: digest_parts(&[
                "local_lint",
                content_digest,
                effective_lint_config_digest,
                linter_version,
                path_context,
            ]),
        }
    }

    pub fn semantic(
        package_and_dependency_sources: &[SourceDigest],
        lockfile_digest: &str,
        toolchain: &str,
        configuration_digest: &str,
        target: &str,
        features: &str,
    ) -> Self {
        Self {
            level: KeyLevel::Semantic,
            digest: digest_parts(&[
                "semantic",
                &source_closure_digest(package_and_dependency_sources),
                lockfile_digest,
                toolchain,
                configuration_digest,
                target,
                features,
            ]),
        }
    }

    pub fn test_evidence(
        affected_source_closure: &[SourceDigest],
        test_code_digest: &str,
        dependency_lock_digest: &str,
        runtime_environment: &str,
    ) -> Self {
        Self {
            level: KeyLevel::TestEvidence,
            digest: digest_parts(&[
                "test_evidence",
                &source_closure_digest(affected_source_closure),
                test_code_digest,
                dependency_lock_digest,
                runtime_environment,
            ]),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredResult {
    pub problems: Vec<Problem>,
    pub complete: bool,
}

impl StoredResult {
    fn byte_size(&self) -> u64 {
        serde_json::to_vec(self)
            .map(|v| v.len() as u64)
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    result: StoredResult,
    bytes: u64,
    last_used: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PutOutcome {
    Stored { evicted: usize },
    RefusedIncomplete,
    RefusedOversize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReuseCheck {
    Miss,
    Equal,
    Diverged {
        cached_only: Vec<String>,
        fresh_only: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticStore {
    quota: u64,
    clock: u64,
    total_bytes: u64,
    entries: BTreeMap<DiagnosticKey, Entry>,
}

impl Default for DiagnosticStore {
    fn default() -> Self {
        Self::with_quota(DEFAULT_QUOTA_BYTES)
    }
}

impl DiagnosticStore {
    pub fn with_quota(quota: u64) -> Self {
        Self {
            quota,
            clock: 0,
            total_bytes: 0,
            entries: BTreeMap::new(),
        }
    }

    pub fn quota(&self) -> u64 {
        self.quota
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&mut self, key: &DiagnosticKey) -> Option<&StoredResult> {
        self.clock += 1;
        let tick = self.clock;
        let entry = self.entries.get_mut(key)?;
        entry.last_used = tick;
        Some(&entry.result)
    }

    pub fn put(&mut self, key: DiagnosticKey, result: StoredResult) -> PutOutcome {
        if !result.complete {
            return PutOutcome::RefusedIncomplete;
        }
        let bytes = result.byte_size();
        if bytes > self.quota {
            return PutOutcome::RefusedOversize;
        }
        if let Some(previous) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(previous.bytes);
        }
        let mut evicted = 0;
        while self.total_bytes + bytes > self.quota {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| key.clone());
            let Some(oldest) = oldest else { break };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
                evicted += 1;
            }
        }
        self.clock += 1;
        self.total_bytes += bytes;
        self.entries.insert(
            key,
            Entry {
                result,
                bytes,
                last_used: self.clock,
            },
        );
        PutOutcome::Stored { evicted }
    }

    pub fn check_against_fresh(&mut self, key: &DiagnosticKey, fresh: &[Problem]) -> ReuseCheck {
        let Some(cached) = self.get(key) else {
            return ReuseCheck::Miss;
        };
        let mut cached_set: Vec<String> =
            cached.problems.iter().map(Problem::fingerprint).collect();
        let mut fresh_set: Vec<String> = fresh.iter().map(Problem::fingerprint).collect();
        cached_set.sort();
        fresh_set.sort();
        if cached_set == fresh_set {
            return ReuseCheck::Equal;
        }
        let cached_only = cached_set
            .iter()
            .filter(|f| !fresh_set.contains(f))
            .cloned()
            .collect();
        let fresh_only = fresh_set
            .iter()
            .filter(|f| !cached_set.contains(f))
            .cloned()
            .collect();
        ReuseCheck::Diverged {
            cached_only,
            fresh_only,
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        let temporary = path.with_extension("tmp");
        std::fs::write(&temporary, bytes)?;
        std::fs::rename(&temporary, path)
    }

    pub fn load(path: &Path, quota: u64) -> std::io::Result<Self> {
        let bytes = std::fs::read(path)?;
        let mut store: Self = serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
        store.quota = quota;
        Ok(store)
    }
}
