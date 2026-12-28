//! Cloudflare R2 [`BlobStore`] implementation targeting the optional `BLOBS` bucket binding.
//!
//! Uses zero-copy streaming (`worker::Data::ReadableStream` on upload and `worker::ResponseBody`
//! on download) so 50 MiB attachments never buffer in WASM memory.

#![forbid(unsafe_code)]

use async_trait::async_trait;
use rightkit_vault_sync_server::{
    classify_r2_put_error, BlobEntry, BlobHead, BlobListPage, BlobStore, PutBlobResult, Result,
    ServerError,
};
use worker::{Bucket, Conditional, Data, ResponseBody};

/// Cloudflare R2-backed [`BlobStore`]. When `bucket` is `None` (no `BLOBS` binding configured),
/// file endpoints fail closed with `503 blob_store_unavailable` and erase deletes `0` blobs cleanly.
pub struct R2BlobStore {
    bucket: Option<Bucket>,
}

impl R2BlobStore {
    pub fn new(bucket: Option<Bucket>) -> Self {
        Self { bucket }
    }

    fn require_bucket(&self) -> Result<&Bucket> {
        self.bucket.as_ref().ok_or(ServerError::Refused {
            status: 503,
            code: "blob_store_unavailable",
            message: "this worker stores no files",
        })
    }

    /// Stream an object directly out of R2 as a [`ResponseBody`] without buffering in WASM RAM.
    pub async fn get_stream(&self, key: &str) -> Result<Option<(u64, ResponseBody)>> {
        let bucket = self.require_bucket()?;
        let found = bucket.get(key).execute().await.map_err(r2_err)?;
        let Some(obj) = found else {
            return Ok(None);
        };
        let size = obj.size();
        let Some(body) = obj.body() else {
            return Ok(None);
        };
        let resp_body = body.response_body().map_err(r2_err)?;
        Ok(Some((size, resp_body)))
    }
}

fn r2_err(err: worker::Error) -> ServerError {
    ServerError::Storage(err.to_string())
}

fn bad_file_err() -> ServerError {
    ServerError::Refused {
        status: 400,
        code: "bad_file",
        message: "the bytes do not match x-rightkit-sha256, or were cut short",
    }
}

#[async_trait(?Send)]
impl BlobStore for R2BlobStore {
    type PutSource = Data;

    fn is_available(&self) -> bool {
        self.bucket.is_some()
    }

    async fn head(&self, key: &str) -> Result<Option<BlobHead>> {
        let bucket = self.require_bucket()?;
        let found = bucket.head(key).await.map_err(r2_err)?;
        let Some(obj) = found else {
            return Ok(None);
        };
        let uploaded_ms = i64::try_from(obj.uploaded().as_millis()).unwrap_or(0);
        let sha256 = obj
            .checksum()
            .sha256
            .and_then(|v| <[u8; 32]>::try_from(v.as_slice()).ok());
        Ok(Some(BlobHead {
            size: obj.size(),
            uploaded_ms,
            sha256,
        }))
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let bucket = self.require_bucket()?;
        let found = bucket.get(key).execute().await.map_err(r2_err)?;
        let Some(obj) = found else {
            return Ok(None);
        };
        let Some(body) = obj.body() else {
            return Ok(None);
        };
        let bytes = body.bytes().await.map_err(r2_err)?;
        Ok(Some(bytes))
    }

    async fn put_if_absent(
        &self,
        key: &str,
        source: Data,
        declared_size: u64,
        sha256: &[u8; 32],
        _now_ms: i64,
    ) -> Result<PutBlobResult> {
        let bucket = self.require_bucket()?;
        let cond = Conditional {
            etag_does_not_match: Some("*".to_owned()),
            ..Conditional::default()
        };
        let put_res = bucket
            .put(key, source)
            .sha256(sha256.to_vec())
            .only_if(cond)
            .execute()
            .await;
        let obj_opt = match put_res {
            Ok(opt) => opt,
            Err(err) => return Err(classify_r2_put_error(&err.to_string())),
        };
        let Some(obj) = obj_opt else {
            return Ok(PutBlobResult::AlreadyExists);
        };
        if obj.size() != declared_size {
            let _ = bucket.delete(key).await;
            return Err(bad_file_err());
        }
        Ok(PutBlobResult::Stored)
    }

    async fn delete_keys(&self, keys: &[String]) -> Result<usize> {
        let Some(bucket) = self.bucket.as_ref() else {
            return Ok(0);
        };
        if keys.is_empty() {
            return Ok(0);
        }
        let mut deleted = 0usize;
        for chunk in keys.chunks(1000) {
            bucket
                .delete_multiple(chunk.to_vec())
                .await
                .map_err(r2_err)?;
            deleted = deleted.saturating_add(chunk.len());
        }
        Ok(deleted)
    }

    async fn list_prefix(
        &self,
        prefix: &str,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<BlobListPage> {
        let bucket = self.require_bucket()?;
        let capped = u32::try_from(limit.clamp(1, 1000)).unwrap_or(1000);
        let mut builder = bucket.list().prefix(prefix).limit(capped);
        if let Some(c) = cursor {
            builder = builder.cursor(c);
        }
        let page = builder.execute().await.map_err(r2_err)?;
        let objects = page
            .objects()
            .into_iter()
            .map(|o| BlobEntry {
                key: o.key(),
                size: o.size(),
                uploaded_ms: i64::try_from(o.uploaded().as_millis()).unwrap_or(0),
            })
            .collect();
        Ok(BlobListPage {
            objects,
            truncated: page.truncated(),
            cursor: page.cursor(),
        })
    }
}
