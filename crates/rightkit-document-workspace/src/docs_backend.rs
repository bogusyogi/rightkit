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
    fn copy_document(&self, source: &str, target: &str) -> Result<(), String> {
        files::copy_document(source, target)
    }
    fn fingerprint(&self, path: &str) -> Result<FileFingerprint, String> {
        files::fingerprint(path).map(|fp| FileFingerprint {
            mtime_ms: fp.mtime_ms,
            size: fp.size,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_file_round_trips_and_a_stale_save_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "one").unwrap();
        let path = path.to_str().unwrap();
        let docs = DocsBackend;

        let read = docs.read(path).unwrap();
        assert_eq!(read.content, "one");
        assert_eq!(docs.format_of(path), "txt");
        let sha = read.source_sha256.unwrap();
        docs.write(path, "two!", &read.encoding, Some(&sha))
            .unwrap();
        assert_eq!(docs.fingerprint(path).unwrap().size, 4);
        let stale = docs
            .write(path, "three", &read.encoding, Some(&sha))
            .unwrap_err();
        assert!(stale.starts_with("write conflict:"));
    }
}
