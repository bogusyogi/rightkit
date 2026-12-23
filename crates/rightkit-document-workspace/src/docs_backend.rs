//! `rightkit_docs::files` as the workspace's [`DocumentBackend`] (feature `docs-backend`).

use rightkit_docs::files;

use crate::documents::{DocumentBackend, FileFingerprint, RawDocument, WriteDocumentResult};

/// The shared document IO: format table, encoding-faithful text and conflict-checked atomic saves.
pub struct DocsBackend;

impl DocumentBackend for DocsBackend {
    fn format_of(&self, path: &str) -> &'static str {
        files::format_of(path)
    }
    fn read(&self, path: &str) -> Result<RawDocument, String> {
        files::read(path).map(|doc| RawDocument {
            path: doc.path,
            content: doc.content,
            last_view: doc.last_view,
            view_meta: doc.view_meta,
            lossy: doc.lossy,
            encoding: doc.encoding,
            mtime_ms: doc.mtime_ms,
            size: doc.size,
            source_sha256: doc.source_sha256,
            stream_token: doc.stream_token,
        })
    }
    fn write(
        &self,
        path: &str,
        content: &str,
        encoding: &str,
        expected_source_sha256: Option<&str>,
    ) -> Result<WriteDocumentResult, String> {
        files::write(path, content, encoding, expected_source_sha256).map(|written| {
            WriteDocumentResult {
                encoding: written.encoding,
                source_sha256: written.source_sha256,
            }
        })
    }
    fn write_bytes(&self, path: &str, content_base64: &str) -> Result<(), String> {
        files::write_bytes(path, content_base64)
    }
    fn write_raw_bytes(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        files::write_raw_bytes(path, bytes)
    }
    fn write_bytes_checked(
        &self,
        path: &str,
        content_base64: &str,
        expected_source_sha256: Option<&str>,
    ) -> Result<(), String> {
        files::write_bytes_checked(path, content_base64, expected_source_sha256)
    }

    fn write_raw_bytes_checked(
        &self,
        path: &str,
        bytes: &[u8],
        expected_source_sha256: Option<&str>,
    ) -> Result<(), String> {
        files::write_raw_bytes_checked(path, bytes, expected_source_sha256)
    }

    fn copy_document(&self, source: &str, target: &str) -> Result<(), String> {
        files::copy_document(source, target)
    }
    fn fingerprint(&self, path: &str) -> Result<FileFingerprint, String> {
        files::fingerprint(path).map(|fp| FileFingerprint {
            mtime_ms: fp.mtime_ms,
            size: fp.size,
            source_sha256: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rightkit_fs::digest::sha256_bytes;

    use super::*;
    use crate::document_io::{
        parse_write_request, read_document, save_document, write_document_payload,
        write_document_payload_checked, WriteBody, WritePayload, SOURCE_SHA256_HEADER,
    };
    use crate::error::WorkspaceError;
    use crate::grants::testing::MemoryGrants;
    use crate::grants::PathGrants;

    #[test]
    fn a_stale_binary_save_is_a_conflict_and_keeps_the_newer_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let file = std::fs::canonicalize(dir.path())
            .unwrap()
            .join("report.docx");
        std::fs::write(&file, b"opened").unwrap();
        let grants = MemoryGrants::default();
        grants.grant_existing_file_path(Path::new(&file)).unwrap();
        let path = file.to_str().unwrap();
        let opened = sha256_bytes(b"opened");
        std::fs::write(&file, b"changed outside").unwrap();

        // "bWluZQ==" is "mine".
        for payload in [
            WritePayload::Raw(b"mine".to_vec()),
            WritePayload::Base64("bWluZQ==".to_string()),
        ] {
            let result =
                write_document_payload_checked(&grants, &DocsBackend, path, payload, Some(&opened));
            assert!(matches!(result, Err(WorkspaceError::WriteConflict(_))));
            assert_eq!(std::fs::read(&file).unwrap(), b"changed outside");
        }

        let current = sha256_bytes(b"changed outside");
        write_document_payload_checked(
            &grants,
            &DocsBackend,
            path,
            WritePayload::Raw(b"mine".to_vec()),
            Some(&current),
        )
        .unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"mine");
        write_document_payload_checked(
            &grants,
            &DocsBackend,
            path,
            WritePayload::Base64("bmV4dA==".to_string()),
            None,
        )
        .unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"next");
        // "bGFzdA==" is "last".
        write_document_payload_checked(
            &grants,
            &DocsBackend,
            path,
            WritePayload::Base64("bGFzdA==".to_string()),
            Some(&sha256_bytes(b"next")),
        )
        .unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"last");
    }

    /// A save with no digest stays unconditional, as callers of the unchecked function expect.
    #[test]
    fn an_unchecked_binary_save_overwrites_a_file_changed_outside() {
        let dir = tempfile::tempdir().unwrap();
        let file = std::fs::canonicalize(dir.path())
            .unwrap()
            .join("report.docx");
        std::fs::write(&file, b"opened").unwrap();
        let grants = MemoryGrants::default();
        grants.grant_existing_file_path(Path::new(&file)).unwrap();
        let path = file.to_str().unwrap();

        // "bWluZQ==" is "mine".
        for payload in [
            WritePayload::Raw(b"mine".to_vec()),
            WritePayload::Base64("bWluZQ==".to_string()),
        ] {
            std::fs::write(&file, b"changed outside").unwrap();
            write_document_payload(&grants, &DocsBackend, path, payload).unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), b"mine");
        }
    }

    /// Binary documents may be far larger than the text limit; the digest check must reach them.
    #[test]
    fn a_checked_save_over_a_large_binary_document_is_not_a_false_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("large.docx");
        let opened = vec![7_u8; 21 * 1024 * 1024];
        std::fs::write(&file, &opened).unwrap();
        files::write_raw_bytes_checked(
            file.to_str().unwrap(),
            b"mine",
            Some(&sha256_bytes(&opened)),
        )
        .unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"mine");
    }

    /// The two request forms of the save command, from the digest `read_document` answers.
    #[test]
    fn a_save_request_carries_the_digest_of_the_opened_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let (db, _) = crate::Db::open_path(&root.join("w.db")).unwrap();
        for name in ["report.docx", "photo.png"] {
            let file = root.join(name);
            std::fs::write(&file, b"opened").unwrap();
            let grants = MemoryGrants::default();
            grants.grant_existing_file_path(&file).unwrap();
            let path = file.to_str().unwrap();
            let hex = rightkit_fs::digest::hex(path.as_bytes());
            let raw = |digest: &str| {
                parse_write_request(WriteBody::Raw(b"mine"), "x-path", |header| match header {
                    "x-path" => Some(hex.as_str()),
                    SOURCE_SHA256_HEADER => Some(digest),
                    _ => None,
                })
            };
            let json = |digest: &str| {
                // "bWluZQ==" is "mine".
                let body = serde_json::json!({
                    "path": path, "contentBase64": "bWluZQ==", "expectedSourceSha256": digest
                });
                parse_write_request(WriteBody::Json(&body), "x-path", |_| None)
            };

            let read = || {
                let doc = read_document(&db, &grants, &DocsBackend, path).unwrap();
                doc.source_sha256.unwrap()
            };
            let opened = read();
            std::fs::write(&file, b"changed outside").unwrap();
            for request in [raw(&opened), json(&opened)] {
                let result = save_document(&grants, &DocsBackend, request.unwrap());
                assert!(matches!(result, Err(WorkspaceError::WriteConflict(_))));
                assert_eq!(std::fs::read(&file).unwrap(), b"changed outside");
            }

            let written = save_document(&grants, &DocsBackend, raw(&read()).unwrap()).unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), b"mine");
            // The answer is what the next save sends.
            save_document(&grants, &DocsBackend, json(&written.source_sha256).unwrap()).unwrap();

            assert!(raw("stale").is_err());
            assert!(json("").is_err());
        }
    }
}
