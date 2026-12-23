//! Document types and the backend seam. The host supplies format classification and the actual
//! document reads and writes (encoding detection, atomic writes) through [`DocumentBackend`].

use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct RawDocument {
    pub path: String,
    pub content: String,
    pub last_view: Option<String>,
    /// Per-format view metadata (JSON string) restored from the database by `read_document`.
    pub view_meta: Option<String>,
    /// True only when even the detected encoding could not decode the bytes cleanly (genuinely
    /// garbled input): replacement characters were substituted.
    pub lossy: bool,
    /// The encoding the content was decoded from. Saving re-encodes to this encoding.
    pub encoding: String,
    /// Modified time (ms since epoch) at read time. 0 if the platform does not report it.
    pub mtime_ms: i64,
    /// Byte size at read time. With `mtime_ms` this is the cheap on-disk fingerprint.
    pub size: i64,
    /// SHA-256 of the file at read time, for every format but PDF (whose save plan has its own). Save
    /// uses it to reject stale in-place writes.
    pub source_sha256: Option<String>,
    /// Opaque token for binary viewer URLs; the renderer never receives the path in that URL.
    pub stream_token: Option<String>,
}

/// Cheap on-disk fingerprint (mtime ms + size) used to detect that a file changed while its tab
/// was inactive. Reads only metadata, never the file body, unless the digest is asked for.
#[derive(Debug, Serialize)]
pub struct FileFingerprint {
    pub mtime_ms: i64,
    pub size: i64,
    /// SHA-256 of the file, when asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct WriteDocumentResult {
    pub encoding: String,
    pub source_sha256: String,
}

/// Document format classification and file IO as the host implements them. Errors are plain
/// strings; the workspace classifies them into [`crate::WorkspaceError`] variants.
pub trait DocumentBackend {
    /// The format id of a path (`"image"`, `"pdf"`, `"md"`, ..., or `"unknown"`).
    fn format_of(&self, path: &str) -> &'static str;
    /// Read and decode a document.
    fn read(&self, path: &str) -> Result<RawDocument, String>;
    /// Encode and atomically write text, rejecting stale in-place saves.
    fn write(
        &self,
        path: &str,
        content: &str,
        encoding: &str,
        expected_source_sha256: Option<&str>,
    ) -> Result<WriteDocumentResult, String>;
    /// Write base64 content as raw bytes.
    fn write_bytes(&self, path: &str, content_base64: &str) -> Result<(), String>;
    /// Write raw bytes.
    fn write_raw_bytes(&self, path: &str, bytes: &[u8]) -> Result<(), String>;
    /// [`DocumentBackend::write_bytes`] that rejects a stale save when a digest is given. A backend
    /// that does not override this refuses a digest rather than save without checking it.
    fn write_bytes_checked(
        &self,
        path: &str,
        content_base64: &str,
        expected_source_sha256: Option<&str>,
    ) -> Result<(), String> {
        match expected_source_sha256 {
            None => self.write_bytes(path, content_base64),
            Some(_) => Err("this build cannot check a binary save for outside changes".into()),
        }
    }
    /// [`DocumentBackend::write_raw_bytes`] with the check of
    /// [`DocumentBackend::write_bytes_checked`].
    fn write_raw_bytes_checked(
        &self,
        path: &str,
        bytes: &[u8],
        expected_source_sha256: Option<&str>,
    ) -> Result<(), String> {
        match expected_source_sha256 {
            None => self.write_raw_bytes(path, bytes),
            Some(_) => Err("this build cannot check a binary save for outside changes".into()),
        }
    }
    /// Copy a document to a new location.
    fn copy_document(&self, source: &str, target: &str) -> Result<(), String>;
    /// Metadata-only fingerprint.
    fn fingerprint(&self, path: &str) -> Result<FileFingerprint, String>;
}

#[cfg(test)]
pub(crate) mod testing;

#[cfg(all(test, unix))]
mod tests {
    use super::testing::StubDocs;
    use super::DocumentBackend;

    /// `StubDocs` overrides neither checked save, so both are the trait's defaults.
    #[test]
    fn a_backend_without_checked_saves_refuses_a_digest() {
        let refused = Err("this build cannot check a binary save for outside changes".to_string());
        assert_eq!(StubDocs.write_bytes_checked("a", "", Some("d")), refused);
        assert_eq!(
            StubDocs.write_raw_bytes_checked("a", b"", Some("d")),
            refused
        );

        // With no digest the backend's own unchecked write answers.
        let unchecked = Err("not supported".to_string());
        assert_eq!(StubDocs.write_bytes_checked("a", "", None), unchecked);
        assert_eq!(StubDocs.write_raw_bytes_checked("a", b"", None), unchecked);
    }
}
