#![cfg(unix)]

use super::*;

/// A backend that classifies by extension only; reads and writes are not exercised.
pub struct StubDocs;

impl DocumentBackend for StubDocs {
    fn format_of(&self, path: &str) -> &'static str {
        match std::path::Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
        {
            Some("md") => "md",
            Some("png") => "image",
            _ => "unknown",
        }
    }
    fn read(&self, _path: &str) -> Result<RawDocument, String> {
        Err("not supported".into())
    }
    fn write(
        &self,
        _path: &str,
        _content: &str,
        _encoding: &str,
        _expected_source_sha256: Option<&str>,
    ) -> Result<WriteDocumentResult, String> {
        Err("not supported".into())
    }
    fn write_bytes(&self, _path: &str, _content_base64: &str) -> Result<(), String> {
        Err("not supported".into())
    }
    fn write_raw_bytes(&self, _path: &str, _bytes: &[u8]) -> Result<(), String> {
        Err("not supported".into())
    }
    fn copy_document(&self, _source: &str, _target: &str) -> Result<(), String> {
        Err("not supported".into())
    }
    fn fingerprint(&self, _path: &str) -> Result<FileFingerprint, String> {
        Err("not supported".into())
    }
}
