//! Cloudflare R2 [`BlobStore`] implementation targeting the optional `BLOBS` bucket binding.

#![forbid(unsafe_code)]

use async_trait::async_trait;
use rightkit_vault_sync_server::{
    BlobEntry, BlobHead, BlobListPage, BlobStore, Result, ServerError,
};
use worker::Bucket;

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
}

fn r2_err(err: worker::Error) -> ServerError {
    ServerError::Storage(err.to_string())
}

#[async_trait(?Send)]
impl BlobStore for R2BlobStore {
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

    async fn put(&self, key: &str, body: Vec<u8>, sha256: &[u8; 32], _now_ms: i64) -> Result<()> {
        let bucket = self.require_bucket()?;
        bucket
            .put(key, body)
            .sha256(sha256.to_vec())
            .execute()
            .await
            .map_err(r2_err)?;
        Ok(())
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
