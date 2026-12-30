//! Resumable attachment uploads (R39): `POST /attachment-uploads` starts one, `PUT ..?offset=`
//! appends a chunk, `GET` says what the daemon holds, `POST ../commit` checks the digest and
//! `DELETE` aborts. A committed upload is named by `uploadIds` of
//! `POST /sessions/{id}/messages`. The files under the state root are the whole record, so an
//! upload resumes after a dropped connection or a daemon restart. An upload nobody touched for
//! [`ABANDONED_AFTER`] is deleted when the next one starts. A sent upload stays, so a retried
//! message still resolves; at [`MAX_UPLOADS`] the oldest committed one makes room.

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Largest upload: the largest image whose base64 form passes the message's 20 MiB image check.
const MAX_UPLOAD_BYTES: u64 = 20 * 1024 * 1024 - 2;
/// Largest chunk, under axum's 2 MB default body limit.
const MAX_CHUNK_BYTES: usize = 1024 * 1024;
/// Most uploads held at once, open or committed.
const MAX_UPLOADS: usize = 32;
const ABANDONED_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// One writer at a time, so two retries of a chunk cannot interleave.
static WRITE_GATE: Mutex<()> = Mutex::new(());

fn gate() -> MutexGuard<'static, ()> {
    WRITE_GATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug)]
pub(crate) struct UploadError {
    status: StatusCode,
    code: &'static str,
    detail: String,
    /// The offset the daemon holds, on an offset mismatch.
    offset: Option<u64>,
}

impl UploadError {
    fn new(status: StatusCode, code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status,
            code,
            detail: detail.into(),
            offset: None,
        }
    }

    fn io(error: impl std::fmt::Display) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "upload_storage_failed",
            error.to_string(),
        )
    }

    fn unknown() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "upload_not_found",
            "no upload has that id; start it again",
        )
    }

    pub(crate) fn status(&self) -> StatusCode {
        self.status
    }

    pub(crate) fn code(&self) -> &'static str {
        self.code
    }

    pub(crate) fn detail(&self) -> &str {
        &self.detail
    }
}

impl IntoResponse for UploadError {
    fn into_response(self) -> Response {
        let mut body = json!({
            "schemaVersion": crate::host_identity::schema("error.v1"),
            "code": self.code,
            "detail": self.detail,
            "correlationId": rightkit_agent_engine_protocol::uuid_v7(),
            "retryable": self.status.is_server_error(),
        });
        if let Some(offset) = self.offset {
            body["offset"] = json!(offset);
        }
        (self.status, Json(body)).into_response()
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Meta {
    size: u64,
    sha256: String,
    mime_type: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StartUpload {
    size: u64,
    sha256: String,
    mime_type: String,
}

#[derive(Debug, Deserialize)]
struct AppendAt {
    offset: u64,
}

/// Where uploads live. `root` is `None` for the host's state root.
#[derive(Clone, Default)]
pub(crate) struct UploadStore {
    root: Option<PathBuf>,
}

impl UploadStore {
    fn dir(&self) -> Result<PathBuf, UploadError> {
        let dir = match &self.root {
            Some(root) => root.clone(),
            None => rightkit_agent_config::state_root()
                .ok_or_else(|| UploadError::io("the state directory is unavailable"))?
                .join("uploads"),
        };
        rightkit_fs::ensure_private_dir(&dir).map_err(UploadError::io)?;
        Ok(dir)
    }

    /// `<dir>/<id>.<ext>`; an id that could name anything else is unknown.
    fn path(&self, id: &str, ext: &str) -> Result<PathBuf, UploadError> {
        if id.is_empty()
            || id.len() > 64
            || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(UploadError::unknown());
        }
        Ok(self.dir()?.join(format!("{id}.{ext}")))
    }

    fn meta(&self, id: &str) -> Result<Meta, UploadError> {
        let bytes = std::fs::read(self.path(id, "json")?).map_err(|_| UploadError::unknown())?;
        serde_json::from_slice(&bytes).map_err(UploadError::io)
    }

    /// (bytes held, committed)
    fn held(&self, id: &str) -> Result<(u64, bool), UploadError> {
        if let Ok(done) = std::fs::metadata(self.path(id, "data")?) {
            return Ok((done.len(), true));
        }
        let part = std::fs::metadata(self.path(id, "part")?).map_err(|_| UploadError::unknown())?;
        Ok((part.len(), false))
    }

    fn status(&self, id: &str) -> Result<serde_json::Value, UploadError> {
        let meta = self.meta(id)?;
        let (offset, committed) = self.held(id)?;
        Ok(json!({
            "uploadId": id,
            "size": meta.size,
            "offset": offset,
            "committed": committed,
            "chunkMaxBytes": MAX_CHUNK_BYTES,
        }))
    }

    fn start(&self, request: StartUpload) -> Result<serde_json::Value, UploadError> {
        let invalid = |detail: &str| {
            UploadError::new(
                StatusCode::BAD_REQUEST,
                "upload_invalid",
                detail.to_string(),
            )
        };
        if request.size == 0 {
            return Err(invalid("`size` must be at least 1 byte"));
        }
        if request.size > MAX_UPLOAD_BYTES {
            return Err(UploadError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "attachment_too_large",
                format!("an upload is at most {MAX_UPLOAD_BYTES} bytes"),
            ));
        }
        if request.sha256.len() != 64
            || !request
                .sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(invalid("`sha256` is 64 lowercase hex characters"));
        }
        // A message passes only images to the model, so nothing else is accepted here.
        let subtype = request.mime_type.strip_prefix("image/").unwrap_or("");
        if subtype.is_empty()
            || subtype.len() > 64
            || !subtype
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'))
        {
            return Err(invalid("`mimeType` must be an image type"));
        }
        let _gate = gate();
        self.sweep(ABANDONED_AFTER)?;
        if self.ids()?.len() >= MAX_UPLOADS {
            let Some(done) = self.oldest_committed()? else {
                return Err(UploadError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "too_many_uploads",
                    format!("at most {MAX_UPLOADS} uploads are open; abort one"),
                ));
            };
            self.remove(&done)?;
        }
        let id = rightkit_agent_engine_protocol::uuid_v7();
        let meta = Meta {
            size: request.size,
            sha256: request.sha256,
            mime_type: request.mime_type,
        };
        std::fs::write(self.path(&id, "part")?, []).map_err(UploadError::io)?;
        let bytes = serde_json::to_vec(&meta).map_err(UploadError::io)?;
        std::fs::write(self.path(&id, "json")?, bytes).map_err(UploadError::io)?;
        self.status(&id)
    }

    fn append(
        &self,
        id: &str,
        offset: u64,
        chunk: &[u8],
    ) -> Result<serde_json::Value, UploadError> {
        if chunk.is_empty() || chunk.len() > MAX_CHUNK_BYTES {
            return Err(UploadError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "chunk_size_invalid",
                format!("a chunk is 1 to {MAX_CHUNK_BYTES} bytes"),
            ));
        }
        let _gate = gate();
        let meta = self.meta(id)?;
        let (held, committed) = self.held(id)?;
        if committed || offset != held {
            let mut error = UploadError::new(
                StatusCode::CONFLICT,
                "upload_offset_mismatch",
                format!("the daemon holds {held} bytes; continue from there"),
            );
            error.offset = Some(held);
            return Err(error);
        }
        if held + chunk.len() as u64 > meta.size {
            return Err(UploadError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "attachment_too_large",
                "the chunk passes the announced size",
            ));
        }
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(self.path(id, "part")?)
            .map_err(UploadError::io)?;
        if let Err(error) = file.write_all(chunk).and_then(|()| file.sync_data()) {
            // Keep the offset on a chunk boundary; a failed truncate is reported by `status`.
            let _ = file.set_len(held);
            return Err(UploadError::io(error));
        }
        self.status(id)
    }

    fn commit(&self, id: &str) -> Result<serde_json::Value, UploadError> {
        let _gate = gate();
        let meta = self.meta(id)?;
        let (held, committed) = self.held(id)?;
        if committed {
            return self.status(id);
        }
        if held != meta.size {
            let mut error = UploadError::new(
                StatusCode::CONFLICT,
                "upload_incomplete",
                format!("{held} of {} bytes arrived", meta.size),
            );
            error.offset = Some(held);
            return Err(error);
        }
        let part = self.path(id, "part")?;
        let digest = rightkit_fs::digest::sha256_file(&part).map_err(UploadError::io)?;
        if digest != meta.sha256 {
            self.remove(id)?;
            return Err(UploadError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "upload_digest_mismatch",
                "the bytes do not match `sha256`; the upload was deleted",
            ));
        }
        std::fs::rename(part, self.path(id, "data")?).map_err(UploadError::io)?;
        self.status(id)
    }

    /// Delete everything held for `id`. Aborting an unknown upload succeeds.
    fn remove(&self, id: &str) -> Result<(), UploadError> {
        for ext in ["part", "data", "json"] {
            match std::fs::remove_file(self.path(id, ext)?) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(UploadError::io(error)),
            }
        }
        Ok(())
    }

    fn ids(&self) -> Result<std::collections::BTreeSet<String>, UploadError> {
        let entries = std::fs::read_dir(self.dir()?).map_err(UploadError::io)?;
        Ok(entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let (id, ext) = name.split_once('.')?;
                matches!(ext, "part" | "data" | "json").then(|| id.to_string())
            })
            .collect())
    }

    /// The committed upload written longest ago.
    fn oldest_committed(&self) -> Result<Option<String>, UploadError> {
        let mut oldest: Option<(std::time::SystemTime, String)> = None;
        for id in self.ids()? {
            let written =
                std::fs::metadata(self.path(&id, "data")?).and_then(|meta| meta.modified());
            if let Ok(written) = written {
                if oldest.as_ref().is_none_or(|(at, _)| written < *at) {
                    oldest = Some((written, id));
                }
            }
        }
        Ok(oldest.map(|(_, id)| id))
    }

    /// Delete uploads with no write for `idle`.
    fn sweep(&self, idle: Duration) -> Result<(), UploadError> {
        for id in self.ids()? {
            let mut recent = false;
            for ext in ["part", "data", "json"] {
                let written =
                    std::fs::metadata(self.path(&id, ext)?).and_then(|meta| meta.modified());
                if let Ok(written) = written {
                    recent |= written.elapsed().map_or(true, |age| age < idle);
                }
            }
            if !recent {
                self.remove(&id)?;
            }
        }
        Ok(())
    }

    /// The committed upload as a message attachment.
    pub(crate) fn attachment(&self, id: &str) -> Result<crate::api::Attachment, UploadError> {
        let meta = self.meta(id)?;
        let bytes = std::fs::read(self.path(id, "data")?).map_err(|_| {
            UploadError::new(
                StatusCode::CONFLICT,
                "upload_incomplete",
                "the upload is not committed",
            )
        })?;
        Ok(crate::api::Attachment {
            attachment_type: "image".to_string(),
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
            mime_type: meta.mime_type,
        })
    }
}

/// Run file work off the async threads.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, UploadError> + Send + 'static,
) -> Result<T, UploadError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(UploadError::io)?
}

async fn start_upload(
    State(store): State<UploadStore>,
    Json(request): Json<StartUpload>,
) -> Result<Json<serde_json::Value>, UploadError> {
    blocking(move || store.start(request)).await.map(Json)
}

async fn upload_status(
    State(store): State<UploadStore>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, UploadError> {
    blocking(move || store.status(&id)).await.map(Json)
}

async fn append_upload(
    State(store): State<UploadStore>,
    Path(id): Path<String>,
    Query(at): Query<AppendAt>,
    chunk: Bytes,
) -> Result<Json<serde_json::Value>, UploadError> {
    blocking(move || store.append(&id, at.offset, &chunk))
        .await
        .map(Json)
}

async fn commit_upload(
    State(store): State<UploadStore>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, UploadError> {
    blocking(move || store.commit(&id)).await.map(Json)
}

async fn abort_upload(
    State(store): State<UploadStore>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, UploadError> {
    blocking(move || {
        let _gate = gate();
        store.remove(&id)?;
        Ok(Json(json!({ "uploadId": id, "aborted": true })))
    })
    .await
}

pub(crate) fn upload_routes<S: Clone + Send + Sync + 'static>(store: UploadStore) -> Router<S> {
    Router::new()
        .route("/attachment-uploads", post(start_upload))
        .route(
            "/attachment-uploads/{id}",
            get(upload_status).put(append_upload).delete(abort_upload),
        )
        .route("/attachment-uploads/{id}/commit", post(commit_upload))
        .with_state(store)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt as _;

    async fn call(
        store: &UploadStore,
        method: &str,
        uri: &str,
        body: Vec<u8>,
    ) -> (StatusCode, serde_json::Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(body))
            .expect("request");
        let response = upload_routes::<()>(store.clone())
            .oneshot(request)
            .await
            .expect("response");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        (status, serde_json::from_slice(&bytes).expect("json"))
    }

    fn start_body(content: &[u8], sha256: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "size": content.len(),
            "sha256": sha256,
            "mimeType": "image/png",
        }))
        .expect("body")
    }

    #[tokio::test]
    async fn an_interrupted_upload_resumes_from_the_held_offset_and_arrives_identical() {
        let dir = tempfile::tempdir().expect("dir");
        let store = UploadStore {
            root: Some(dir.path().join("uploads")),
        };
        let content: Vec<u8> = (0..3000u32).map(|i| (i % 251) as u8).collect();
        let digest = rightkit_fs::digest::sha256_bytes(&content);
        let (status, started) = call(
            &store,
            "POST",
            "/attachment-uploads",
            start_body(&content, &digest),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{started}");
        let id = started["uploadId"].as_str().expect("id").to_string();
        let base = format!("/attachment-uploads/{id}");

        let first = format!("{base}?offset=0");
        let (status, _) = call(&store, "PUT", &first, content[..1000].to_vec()).await;
        assert_eq!(status, StatusCode::OK);
        let (status, early) = call(&store, "POST", &format!("{base}/commit"), Vec::new()).await;
        assert_eq!(status, StatusCode::CONFLICT, "{early}");
        // The answer was lost and the chunk is sent again.
        let (status, again) = call(&store, "PUT", &first, content[..1000].to_vec()).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(again["offset"], 1000);
        let (_, held) = call(&store, "GET", &base, Vec::new()).await;
        assert_eq!(held["offset"], 1000);

        let rest = format!("{base}?offset=1000");
        let (status, _) = call(&store, "PUT", &rest, content[1000..].to_vec()).await;
        assert_eq!(status, StatusCode::OK);
        let (status, done) = call(&store, "POST", &format!("{base}/commit"), Vec::new()).await;
        assert_eq!(status, StatusCode::OK, "{done}");
        assert_eq!(done["committed"], true);
        let attachment = store.attachment(&id).expect("attachment");
        assert_eq!(attachment.mime_type, "image/png");
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(attachment.data)
                .expect("base64"),
            content
        );
    }

    #[tokio::test]
    async fn a_wrong_digest_an_oversize_and_an_abandoned_upload_leave_nothing() {
        let dir = tempfile::tempdir().expect("dir");
        let store = UploadStore {
            root: Some(dir.path().join("uploads")),
        };
        let wrong = "0".repeat(64);
        let (_, started) = call(
            &store,
            "POST",
            "/attachment-uploads",
            start_body(b"abc", &wrong),
        )
        .await;
        let id = started["uploadId"].as_str().expect("id").to_string();
        let base = format!("/attachment-uploads/{id}");
        let (status, _) = call(&store, "PUT", &format!("{base}?offset=0"), b"abcd".to_vec()).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        call(&store, "PUT", &format!("{base}?offset=0"), b"abc".to_vec()).await;
        let (status, refused) = call(&store, "POST", &format!("{base}/commit"), Vec::new()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        let (status, _) = call(&store, "GET", &base, Vec::new()).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let huge = serde_json::to_vec(&json!({
            "size": MAX_UPLOAD_BYTES + 1,
            "sha256": wrong,
            "mimeType": "image/png",
        }))
        .expect("body");
        let (status, _) = call(&store, "POST", "/attachment-uploads", huge).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

        call(
            &store,
            "POST",
            "/attachment-uploads",
            start_body(b"abc", &wrong),
        )
        .await;
        assert_eq!(store.ids().expect("ids").len(), 1);
        store.sweep(Duration::ZERO).expect("sweep");
        assert!(store.ids().expect("ids").is_empty());
    }

    #[tokio::test]
    async fn a_full_store_drops_a_committed_upload_but_never_an_open_one() {
        let dir = tempfile::tempdir().expect("dir");
        let store = UploadStore {
            root: Some(dir.path().join("uploads")),
        };
        let body = start_body(b"abc", &rightkit_fs::digest::sha256_bytes(b"abc"));
        let mut first = String::new();
        for _ in 0..MAX_UPLOADS {
            let (_, started) = call(&store, "POST", "/attachment-uploads", body.clone()).await;
            if first.is_empty() {
                first = started["uploadId"].as_str().expect("id").to_string();
            }
        }
        let (status, _) = call(&store, "POST", "/attachment-uploads", body.clone()).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        let base = format!("/attachment-uploads/{first}");
        call(&store, "PUT", &format!("{base}?offset=0"), b"abc".to_vec()).await;
        call(&store, "POST", &format!("{base}/commit"), Vec::new()).await;
        let (status, _) = call(&store, "POST", "/attachment-uploads", body).await;
        assert_eq!(status, StatusCode::OK);
        assert!(store.attachment(&first).is_err());
    }
}
