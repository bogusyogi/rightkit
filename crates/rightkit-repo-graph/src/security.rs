//! Bounded, fail-closed security primitives for native Blueprint.
//!
//! This module deliberately has no authority to mint grants. Signature
//! verification is injected by the trusted host so repository data cannot
//! become an authorization oracle.

use crate::contracts::ScopeGrantV1;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DenialReason {
    Malformed,
    RootEscape,
    GrantMismatch,
    GrantExpired,
    SignatureInvalid,
    TokenMismatch,
    InputTooLarge,
    OutputTooLarge,
}

impl DenialReason {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::RootEscape => "root_escape",
            Self::GrantMismatch => "grant_mismatch",
            Self::GrantExpired => "grant_expired",
            Self::SignatureInvalid => "signature_invalid",
            Self::TokenMismatch => "token_mismatch",
            Self::InputTooLarge => "input_too_large",
            Self::OutputTooLarge => "output_too_large",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecurityError(pub DenialReason);

pub fn canonical_root(root: &Path) -> Result<PathBuf, SecurityError> {
    root.canonicalize()
        .map_err(|_| SecurityError(DenialReason::RootEscape))
}

/// Resolve the nearest existing ancestor, then append only a lexical tail.
/// This follows symlinks in the existing portion while refusing `..` and
/// dangling-link guesses.
pub fn resolve_physical_path(path: &Path) -> Result<PathBuf, SecurityError> {
    reject_path_traversal(path)?;
    let normalized = path.to_string_lossy().replace('\\', "/");
    let normalized_path = Path::new(&normalized);
    let absolute = if normalized_path.is_absolute() {
        normalized_path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|_| SecurityError(DenialReason::RootEscape))?
            .join(normalized_path)
    };
    let mut tail = Vec::new();
    let mut ancestor = absolute.clone();
    loop {
        match ancestor.try_exists() {
            Ok(true) => {
                let physical = ancestor
                    .canonicalize()
                    .map_err(|_| SecurityError(DenialReason::RootEscape))?;
                let mut result = physical;
                for component in tail.iter().rev() {
                    result.push(component);
                }
                return Ok(result);
            }
            Ok(false) => {
                if std::fs::symlink_metadata(&ancestor).is_ok() {
                    return Err(SecurityError(DenialReason::RootEscape));
                }
                let name = ancestor
                    .file_name()
                    .ok_or(SecurityError(DenialReason::RootEscape))?;
                if name == "." || name == ".." {
                    return Err(SecurityError(DenialReason::RootEscape));
                }
                tail.push(name.to_owned());
                ancestor.pop();
                if ancestor == absolute {
                    return Err(SecurityError(DenialReason::RootEscape));
                }
            }
            Err(_) => return Err(SecurityError(DenialReason::RootEscape)),
        }
    }
}

fn reject_path_traversal(path: &Path) -> Result<(), SecurityError> {
    let normalized = path.to_string_lossy().replace('\\', "/");
    if normalized.starts_with('/') || normalized.as_bytes().get(1) == Some(&b':') {
        // Absolute paths are valid for confinement, but a leading root is not
        // a grant-relative path; callers still pass absolute filesystem paths.
    }
    if normalized.split('/').any(|part| part == "..") {
        return Err(SecurityError(DenialReason::RootEscape));
    }
    Ok(())
}

pub fn is_confined_path(
    root: &Path,
    path: &Path,
    allow_root: bool,
) -> Result<PathBuf, SecurityError> {
    let canonical_root = canonical_root(root)?;
    let target = resolve_physical_path(path)?;
    let relative = target
        .strip_prefix(&canonical_root)
        .map_err(|_| SecurityError(DenialReason::RootEscape))?;
    if !allow_root && relative.as_os_str().is_empty() {
        return Err(SecurityError(DenialReason::RootEscape));
    }
    if relative.components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return Err(SecurityError(DenialReason::RootEscape));
    }
    Ok(target)
}

pub trait TrustedSignatureVerifier {
    fn verify(&self, grant: &ScopeGrantV1) -> bool;
}

impl<F: Fn(&ScopeGrantV1) -> bool> TrustedSignatureVerifier for F {
    fn verify(&self, grant: &ScopeGrantV1) -> bool {
        self(grant)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedGrant {
    pub task_id: String,
    pub repo_root: PathBuf,
    pub generation_id: Option<String>,
    pub paths: Vec<String>,
}

pub fn normalize_grant_path(path: &str) -> Result<String, SecurityError> {
    if path.is_empty() || path.len() > crate::model::MAX_PATH_LENGTH {
        return Err(SecurityError(DenialReason::Malformed));
    }
    let value = path.replace('\\', "/");
    if value.starts_with('/') || value.as_bytes().get(1) == Some(&b':') {
        return Err(SecurityError(DenialReason::Malformed));
    }
    let mut out = Vec::new();
    for part in value.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(SecurityError(DenialReason::RootEscape));
        }
        out.push(part);
    }
    if out.is_empty() {
        return Err(SecurityError(DenialReason::Malformed));
    }
    Ok(out.join("/"))
}

pub fn validate_scope_grant<V: TrustedSignatureVerifier + ?Sized>(
    grant: &ScopeGrantV1,
    requested_task: &str,
    requested_root: &Path,
    requested_generation: Option<&str>,
    requested_path: &str,
    now_ms: u64,
    verifier: &V,
) -> Result<ValidatedGrant, SecurityError> {
    grant
        .validate()
        .map_err(|_| SecurityError(DenialReason::Malformed))?;
    if grant.task_id != requested_task || grant.generation_id.as_deref() != requested_generation {
        return Err(SecurityError(DenialReason::GrantMismatch));
    }
    let expected_root = canonical_root(requested_root)?;
    let grant_root = Path::new(&grant.repo_root)
        .canonicalize()
        .map_err(|_| SecurityError(DenialReason::GrantMismatch))?;
    if expected_root != grant_root {
        return Err(SecurityError(DenialReason::GrantMismatch));
    }
    if grant.issued_ms.checked_add(grant.ttl_ms).is_none()
        || grant.issued_ms.saturating_add(grant.ttl_ms) <= now_ms
    {
        return Err(SecurityError(DenialReason::GrantExpired));
    }
    if !verifier.verify(grant) {
        return Err(SecurityError(DenialReason::SignatureInvalid));
    }
    let mut paths = grant
        .paths
        .iter()
        .map(|p| normalize_grant_path(p))
        .collect::<Result<Vec<_>, _>>()?;
    paths.sort();
    paths.dedup();
    let requested = normalize_grant_path(requested_path)?;
    if !paths.iter().any(|glob| glob_matches(glob, &requested)) {
        return Err(SecurityError(DenialReason::GrantMismatch));
    }
    Ok(ValidatedGrant {
        task_id: grant.task_id.clone(),
        repo_root: expected_root,
        generation_id: grant.generation_id.clone(),
        paths,
    })
}

fn glob_matches(pattern: &str, value: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let v: Vec<char> = value.chars().collect();
    let mut dp = vec![vec![false; v.len() + 1]; p.len() + 1];
    dp[0][0] = true;
    for i in 0..p.len() {
        for j in 0..=v.len() {
            if !dp[i][j] {
                continue;
            }
            if p[i] == '*' {
                let recursive = i + 1 < p.len() && p[i + 1] == '*';
                dp[i + 1][j] = true;
                if j < v.len() && (recursive || v[j] != '/') {
                    dp[i][j + 1] = true;
                }
            } else if (p[i] == '?' && j < v.len() && v[j] != '/') || (j < v.len() && p[i] == v[j]) {
                dp[i + 1][j + 1] = true;
            }
        }
    }
    dp[p.len()][v.len()]
}

pub fn generate_session_token() -> Result<[u8; 32], SecurityError> {
    let mut token = [0u8; 32];
    getrandom::fill(&mut token).map_err(|_| SecurityError(DenialReason::Malformed))?;
    Ok(token)
}

pub fn verify_session_token(expected: &[u8], provided: &[u8]) -> bool {
    let mut difference = expected.len() ^ provided.len();
    let width = expected.len().max(provided.len());
    for i in 0..width {
        difference |= usize::from(
            expected.get(i).copied().unwrap_or(0) ^ provided.get(i).copied().unwrap_or(0),
        );
    }
    difference == 0
}
