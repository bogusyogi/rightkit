//! [`ArchiveStore`] over the owner's sync server (`/v2/files`), which keeps the objects in its
//! own private bucket. The device sends a session token and never holds a bucket key.

use std::sync::Arc;

use rightkit_http::{Client, ErrorClass, HttpError, Request, Response, RetryPolicy};
use serde::Deserialize;

use super::{sha_hex, ArchiveStore, ListEntry, ListPage};
use crate::error::{SyncError, SyncResult};
use crate::http::TokenSource;
use crate::vault::{ConditionalStore, PutResult, StoredObject};

const RETRY_SECS: f64 = 30.0;

/// The server names files by 32 hex digits. The mapping keeps key order:
/// `0a` + archive id + `000000` (manifest) or `1` + part index, and `0f` + archive id + `000000`
/// (deletion marker).
fn file_id(key: &str) -> SyncResult<String> {
    let hex = |s: &str| s.len() == 24 && s.bytes().all(|b| b.is_ascii_hexdigit());
    let parts: Vec<&str> = key.split('/').collect();
    match parts.as_slice() {
        ["a", id, "m"] if hex(id) => Some(format!("0a{id}000000")),
        ["a", id, part] if hex(id) => part
            .strip_prefix('p')
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|n| *n < 1 << 20)
            .map(|n| format!("0a{id}1{n:05x}")),
        ["t", id] if hex(id) => Some(format!("0f{id}000000")),
        _ => None,
    }
    .ok_or_else(|| SyncError::Persistence("archive key refused".into()))
}

fn key_of(file: &str) -> Option<String> {
    let (kind, id, tail) = (file.get(..2)?, file.get(2..26)?, file.get(26..)?);
    match (kind, tail) {
        ("0a", "000000") => Some(format!("a/{id}/m")),
        ("0a", _) => {
            let index = u32::from_str_radix(tail.strip_prefix('1')?, 16).ok()?;
            Some(format!("a/{id}/p{index:06}"))
        }
        ("0f", "000000") => Some(format!("t/{id}")),
        _ => None,
    }
}

fn id_prefix(prefix: &str) -> SyncResult<String> {
    match prefix.trim_end_matches('/').split('/').collect::<Vec<_>>()[..] {
        ["a"] => Ok("0a".into()),
        ["a", id] => Ok(format!("0a{id}")),
        ["t"] => Ok("0f".into()),
        _ => Err(SyncError::Persistence("archive prefix refused".into())),
    }
}

fn network(error: &HttpError) -> SyncError {
    match error.class() {
        ErrorClass::AddressDenied | ErrorClass::Invalid => {
            SyncError::Unavailable(error.to_string())
        }
        _ => SyncError::RetryAfter {
            secs: RETRY_SECS,
            detail: error.to_string(),
        },
    }
}

fn error_code(response: &Response) -> String {
    serde_json::from_slice::<serde_json::Value>(&response.body)
        .ok()
        .and_then(|v| v["error"]["code"].as_str().map(str::to_string))
        .unwrap_or_default()
}

fn refused(response: &Response) -> SyncError {
    let detail = format!("HTTP {} {}", response.status, error_code(response));
    match response.status {
        401 | 403 | 413 => SyncError::Unavailable(detail),
        429 | 500..=599 => SyncError::RetryAfter {
            secs: RETRY_SECS,
            detail,
        },
        _ => SyncError::Transient(detail),
    }
}

#[derive(Deserialize)]
struct Files {
    files: Vec<FileRow>,
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Deserialize)]
struct FileRow {
    id: String,
    size: u64,
}

/// The archive's objects on the owner's sync server. Give it a token for an app name used by
/// nothing but the archive, so its quota and access policy are its own.
pub struct ServerArchiveStore {
    client: Client,
    tokens: Arc<dyn TokenSource>,
    origin: String,
}

impl ServerArchiveStore {
    /// `origin` is the server's `https://host`.
    pub fn new(client: Client, tokens: Arc<dyn TokenSource>, origin: &str) -> SyncResult<Self> {
        if !origin.starts_with("https://") {
            return Err(SyncError::Unavailable(
                "the sync server must be https".into(),
            ));
        }
        Ok(Self {
            client,
            tokens,
            origin: origin.trim_end_matches('/').to_string(),
        })
    }

    fn send(&self, request: Request) -> SyncResult<Response> {
        let token = self
            .tokens
            .bearer()?
            .filter(|t| !t.is_empty())
            .ok_or_else(|| SyncError::Unavailable("not signed in to the sync server".into()))?;
        let request = request.bearer(&token).retry(RetryPolicy::none());
        self.client.send_any(&request).map_err(|e| network(&e))
    }

    fn url(&self, tail: &str) -> String {
        format!("{}/v2/files{tail}", self.origin)
    }
}

impl ConditionalStore for ServerArchiveStore {
    fn get(&self, key: &str) -> SyncResult<Option<StoredObject>> {
        let response = self.send(Request::get(self.url(&format!("/{}", file_id(key)?))))?;
        match response.status {
            200 => Ok(Some(StoredObject {
                etag: sha_hex(&response.body),
                body: response.body,
            })),
            404 if error_code(&response) == "file_missing" => Ok(None),
            _ => Err(refused(&response)),
        }
    }

    fn put_if_absent(&self, key: &str, body: &[u8]) -> SyncResult<PutResult> {
        let etag = sha_hex(body);
        let request = Request::post(self.url(&format!("/{}", file_id(key)?)))
            .header("content-type", "application/octet-stream")
            .header("x-rightkit-sha256", etag.clone())
            .body(body.to_vec());
        let response = self.send(request)?;
        match response.status {
            200..=299 => Ok(PutResult::Stored { etag }),
            409 if error_code(&response) == "file_exists" => Ok(PutResult::PreconditionFailed),
            _ => Err(refused(&response)),
        }
    }

    /// The server never overwrites, so a replacement is a delete and a new write. The archive
    /// asks for this only to repair an object that does not open.
    fn put_if_match(&self, key: &str, body: &[u8], etag: &str) -> SyncResult<PutResult> {
        if self.get(key)?.is_none_or(|o| o.etag != etag) {
            return Ok(PutResult::PreconditionFailed);
        }
        self.delete(key)?;
        self.put_if_absent(key, body)
    }
}

impl ArchiveStore for ServerArchiveStore {
    fn list_page(&self, prefix: &str, cursor: Option<&str>, limit: usize) -> SyncResult<ListPage> {
        let prefix = id_prefix(prefix)?;
        let url = self.url(&format!(
            "?limit={}&cursor={}",
            limit.clamp(1, 1000),
            cursor.unwrap_or(&prefix)
        ));
        let response = self.send(Request::get(url))?;
        if response.status != 200 {
            return Err(refused(&response));
        }
        let page: Files = serde_json::from_slice(&response.body)
            .map_err(|_| SyncError::Transient("malformed file list".into()))?;
        let within = page
            .files
            .iter()
            .take_while(|f| f.id.starts_with(&prefix))
            .count();
        let next = page.cursor.filter(|_| within == page.files.len());
        let entries = page
            .files
            .into_iter()
            .take(within)
            .filter_map(|f| key_of(&f.id).map(|key| ListEntry { key, size: f.size }))
            .collect();
        Ok(ListPage { entries, next })
    }

    fn delete(&self, key: &str) -> SyncResult<()> {
        let request = Request::post(self.url("/delete"))
            .json(&serde_json::json!({ "ids": [file_id(key)?] }))
            .map_err(|e| SyncError::Persistence(e.to_string()))?;
        let response = self.send(request)?;
        match response.status {
            200..=299 => Ok(()),
            _ => Err(refused(&response)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_keep_their_order_and_come_back_from_server_file_names() {
        let id = "0123456789abcdef01234567";
        let keys = [
            format!("a/{id}/m"),
            format!("a/{id}/p000000"),
            format!("a/{id}/p000255"),
            format!("t/{id}"),
        ];
        let files: Vec<String> = keys.iter().map(|k| file_id(k).unwrap()).collect();
        assert!(files.windows(2).all(|w| w[0] < w[1]), "{files:?}");
        for (key, file) in keys.iter().zip(&files) {
            assert_eq!(file.len(), 32);
            assert_eq!(key_of(file).as_ref(), Some(key));
        }
        assert!(files[0].starts_with(&id_prefix(&format!("a/{id}/")).unwrap()));
        assert!(file_id("a/../m").is_err());
    }
}
