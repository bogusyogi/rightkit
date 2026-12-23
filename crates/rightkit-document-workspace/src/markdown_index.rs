//! Markdown folder index: the Markdown files beside a document, with titles, for a link picker
//! or completion provider. Hard caps: 1 000 files, 20 MiB total, 2 MiB per file, depth 8.

use crate::{broker_error, PathGrants, WorkspaceError};
use serde::Serialize;
use std::path::Path;
use walkdir::WalkDir;

pub const MAX_FILES: usize = 1_000;
pub const MAX_TOTAL_BYTES: u64 = 20 * 1024 * 1024;
pub const MAX_PER_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_DEPTH: usize = 8;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexedMarkdownFile {
    pub absolute_path: String,
    pub relative_path: String,
    pub byte_length: u64,
    pub title: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexedMarkdownFolderResult {
    pub files: Vec<IndexedMarkdownFile>,
    pub truncated: bool,
}

/// Walk the document's parent directory and return metadata for every
/// Markdown file under it (subject to the documented caps).
///
/// The directory walk (walkdir + per-file `metadata` + `read_to_string` title extraction) runs on a
/// Index the Markdown files beside `document` (an already authorized, existing file): its parent
/// folder, recursively to depth 8 when `recursive`, skipping hidden and build-output folders.
/// Refused over 1 000 files, 20 MiB in total or 2 MiB for one file. Folder enumeration must be
/// an explicit user choice; the caller checks consent and path grants before calling.
pub fn index_markdown_folder(
    document: &Path,
    recursive: bool,
) -> Result<IndexedMarkdownFolderResult, WorkspaceError> {
    let doc_path = document.to_path_buf();
    let parent = doc_path
        .parent()
        .ok_or_else(|| WorkspaceError::Other("no-document-parent".to_string()))?
        .to_path_buf();
    let parent = std::fs::canonicalize(parent)
        .map_err(|error| WorkspaceError::Io(format!("canonicalize markdown folder: {error}")))?;

    let mut files = Vec::new();
    let mut total: u64 = 0;
    let walker = WalkDir::new(&parent)
        .max_depth(if recursive { MAX_DEPTH } else { 1 })
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !is_skipped_dir(e.path()));

    for entry in walker {
        let entry =
            entry.map_err(|error| WorkspaceError::Io(format!("walk markdown folder: {error}")))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if !is_markdown_file(path) {
            continue;
        }
        let metadata = std::fs::metadata(path)
            .map_err(|error| WorkspaceError::Io(format!("inspect markdown file: {error}")))?;
        let len = metadata.len();
        if len > MAX_PER_FILE_BYTES {
            return Err(WorkspaceError::DocumentTooLarge(format!(
                "markdown index file exceeds {MAX_PER_FILE_BYTES} bytes"
            )));
        }
        if total + len > MAX_TOTAL_BYTES {
            return Err(WorkspaceError::DocumentTooLarge(format!(
                "markdown index exceeds {MAX_TOTAL_BYTES} total bytes"
            )));
        }
        if files.len() >= MAX_FILES {
            return Err(WorkspaceError::DocumentTooLarge(format!(
                "markdown index exceeds {MAX_FILES} files"
            )));
        }
        total += len;
        files.push(IndexedMarkdownFile {
            absolute_path: path.to_string_lossy().to_string(),
            relative_path: relative_to(&parent, path),
            byte_length: len,
            title: extract_title(path),
        });
    }

    Ok(IndexedMarkdownFolderResult {
        files,
        truncated: false,
    })
}

/// [`index_markdown_folder`] behind its two gates, in order: the user's explicit consent to
/// enumerate the folder, checked before anything is read, then a live path grant for the document.
pub fn index_consented_markdown_folder(
    grants: &dyn PathGrants,
    document_path: &str,
    recursive: bool,
    explicit_consent: bool,
) -> Result<IndexedMarkdownFolderResult, WorkspaceError> {
    if !explicit_consent {
        return Err(WorkspaceError::BrokerDenied(
            "folder index requires explicit user consent".to_string(),
        ));
    }
    let document = grants
        .require_existing_file(document_path)
        .map_err(broker_error)?;
    index_markdown_folder(Path::new(&document), recursive)
}

fn is_skipped_dir(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    let name = match path.file_name().and_then(|n| n.to_str()) {
        Some(n) => n,
        None => return false,
    };
    name.starts_with('.')
        || matches!(
            name,
            "node_modules"
                | "dist"
                | "build"
                | "target"
                | ".next"
                | ".cache"
                | ".turbo"
                | ".parcel-cache"
                | ".DS_Store"
        )
}

fn is_markdown_file(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    matches!(ext.as_deref(), Some("md") | Some("markdown") | Some("mdx"))
}

fn relative_to(base: &Path, target: &Path) -> String {
    target
        .strip_prefix(base)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| target.to_string_lossy().replace('\\', "/"))
}

/// Extract the first H1 (or H2 fallback) from the file as a
/// best-effort title. Returns `None` when the file cannot be read.
fn extract_title(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    for line in text.lines() {
        let trimmed = line.trim_start_matches('\u{feff}');
        if let Some(rest) = trimmed.strip_prefix("# ") {
            return Some(rest.trim().to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::path::PathBuf;

    /// The path-grant seam: answers `require_existing_file` and counts the asks.
    struct Grants {
        granted: bool,
        asked: Cell<u32>,
    }

    impl PathGrants for Grants {
        fn require_existing_file(&self, path: &str) -> Result<String, String> {
            self.asked.set(self.asked.get() + 1);
            if self.granted {
                Ok(path.to_string())
            } else {
                Err("document is not authorized".into())
            }
        }
        fn normalize_existing_file(&self, _: &str) -> Result<PathBuf, String> {
            unimplemented!()
        }
        fn path_to_string(&self, _: &Path) -> String {
            unimplemented!()
        }
        fn require_granted_normalized(&self, _: &Path, _: &str) -> Result<(), String> {
            unimplemented!()
        }
        fn require_write_target(&self, _: &str) -> Result<String, String> {
            unimplemented!()
        }
        fn record_write_target(&self, _: &Path) -> Result<(), String> {
            unimplemented!()
        }
        fn grant_existing_file_path(&self, _: &Path) -> Result<String, String> {
            unimplemented!()
        }
        fn register_known_stored_path(&self, _: &str) -> Result<String, String> {
            unimplemented!()
        }
        fn grant_stream_token(&self, _: &str) -> Result<String, String> {
            unimplemented!()
        }
        fn revoke_path(&self, _: &str) -> Result<(), String> {
            unimplemented!()
        }
    }

    #[test]
    fn indexes_only_with_consent_and_a_grant() {
        let dir = tempfile::tempdir().unwrap();
        let document = dir.path().join("note.md");
        std::fs::write(&document, "# Note").unwrap();
        let document = document.to_string_lossy().into_owned();
        let mut grants = Grants {
            granted: true,
            asked: Cell::new(0),
        };

        assert_eq!(
            index_consented_markdown_folder(&grants, &document, true, false).err(),
            Some(WorkspaceError::BrokerDenied(
                "folder index requires explicit user consent".into()
            ))
        );
        assert_eq!(grants.asked.get(), 0);

        let index = index_consented_markdown_folder(&grants, &document, true, true).unwrap();
        assert_eq!(index.files.len(), 1);
        assert_eq!(index.files[0].title.as_deref(), Some("Note"));

        grants.granted = false;
        assert_eq!(
            index_consented_markdown_folder(&grants, &document, true, true).err(),
            Some(WorkspaceError::BrokerDenied(
                "document is not authorized".into()
            ))
        );
    }
}
