//! Remote images a document refers to, fetched by the host only after the user allows an origin.
//!
//! A grant belongs to one document and one renderer session. Fetches go to public addresses only,
//! follow redirects only within the request's own origin, and are bounded in size, dimensions,
//! time and number. Only still PNG and JPEG images are returned.

use std::{
    collections::HashMap,
    io::Cursor,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::Duration,
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{codecs::png::PngDecoder, ImageDecoder, ImageFormat, ImageReader, Limits};
use rightkit_http::{
    AddressPolicy, ApprovedOrigins, AsyncClient, CancelToken, ClientConfig, Request, RetryPolicy,
};
use serde::Serialize;
use tokio::sync::Semaphore;
use url::Url;

use crate::grants::require_granted_by_text;
use crate::PathGrants;

/// Longest accepted image URL or origin.
pub const MAX_URL_BYTES: usize = 4096;
/// Largest image response.
pub const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
/// Most pixels in one image.
pub const MAX_IMAGE_PIXELS: u64 = 16 * 1024 * 1024;
/// Widest or tallest image.
pub const MAX_IMAGE_DIMENSION: u32 = 8192;
/// Most origins one document can be granted.
pub const MAX_ORIGINS: usize = 16;
/// Most image requests waiting or running at once.
pub const MAX_OUTSTANDING_REQUESTS: usize = 32;
/// Most image requests on the network at once.
pub const MAX_CONNECTIONS: usize = 4;

struct DocumentGrant {
    document_path: String,
    canonical_path: PathBuf,
    session: String,
    origins: HashMap<String, CancelToken>,
}

impl Drop for DocumentGrant {
    fn drop(&mut self) {
        for token in self.origins.values() {
            token.cancel();
        }
    }
}

/// The host's remote-image state: the one live document grant and the shared client.
pub struct RemoteImages {
    grant: Mutex<Option<DocumentGrant>>,
    client: OnceLock<Result<AsyncClient, String>>,
    requests: Semaphore,
    connections: Semaphore,
    // Always public-web outside this module's tests, which serve images from loopback.
    address_policy: AddressPolicy,
}

impl Default for RemoteImages {
    fn default() -> Self {
        Self {
            grant: Mutex::default(),
            client: OnceLock::new(),
            requests: Semaphore::new(MAX_OUTSTANDING_REQUESTS),
            connections: Semaphore::new(MAX_CONNECTIONS),
            address_policy: AddressPolicy::public_web(),
        }
    }
}

/// A fetched image: `image/png` or `image/jpeg` and its bytes in standard base64.
#[derive(Debug, Serialize)]
pub struct RemoteImage {
    pub mime: &'static str,
    pub base64: String,
}

fn image_url(source: &str) -> Result<Url, String> {
    if source.len() > MAX_URL_BYTES {
        return Err("Image URL is too long".into());
    }
    let url = Url::parse(source).map_err(|_| "Invalid image URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Image requires an HTTP(S) URL without credentials".into());
    }
    Ok(url)
}

impl RemoteImages {
    /// Allow or withdraw one origin for a document. `session` is the renderer's 36-character
    /// identifier for this opening of the document. Withdrawing with no origin drops the whole
    /// grant. Allowing requires a live path grant for the document. The host decides which of its
    /// webviews may call this.
    pub fn set_origin<G: PathGrants + ?Sized>(
        &self,
        grants: &G,
        document_path: String,
        session: String,
        origin: Option<String>,
        allowed: bool,
    ) -> Result<(), String> {
        if session.len() != 36 {
            return Err("Image permission requires the active Markdown document".into());
        }
        let origin = origin
            .as_deref()
            .map(|source| {
                let origin = image_url(source)?.origin().ascii_serialization();
                if origin != source {
                    return Err("Invalid image origin".into());
                }
                Ok::<_, String>(origin)
            })
            .transpose()?;

        let mut current = self
            .grant
            .lock()
            .map_err(|_| "Image permission unavailable")?;
        let matches_session = current
            .as_ref()
            .is_some_and(|grant| grant.document_path == document_path && grant.session == session);
        if !allowed {
            if matches_session {
                if let Some(origin) = origin {
                    if let Some(token) = current
                        .as_mut()
                        .and_then(|grant| grant.origins.remove(&origin))
                    {
                        token.cancel();
                    }
                } else {
                    *current = None;
                }
            }
            return Ok(());
        }

        let origin = origin.ok_or("An image origin is required")?;
        require_granted_by_text(&document_path, grants)?;
        let canonical_path = grants.normalize_existing_file(&document_path)?;
        grants.require_granted_normalized(&canonical_path, "Markdown document")?;
        if !matches_session
            || current
                .as_ref()
                .is_some_and(|grant| grant.canonical_path != canonical_path)
        {
            *current = Some(DocumentGrant {
                document_path,
                canonical_path,
                session,
                origins: HashMap::new(),
            });
        }
        let grant = current.as_mut().ok_or("Image permission unavailable")?;
        if !grant.origins.contains_key(&origin) && grant.origins.len() >= MAX_ORIGINS {
            return Err("Too many image origins in this document".into());
        }
        grant.origins.entry(origin).or_insert_with(CancelToken::new);
        Ok(())
    }

    /// Drop the grant when its document no longer has a path grant. Call after revoking a path.
    pub fn revoke_closed_document<G: PathGrants + ?Sized>(&self, grants: &G) {
        if let Ok(mut current) = self.grant.lock() {
            if current.as_ref().is_some_and(|grant| {
                grants
                    .require_granted_normalized(&grant.canonical_path, "Markdown document")
                    .is_err()
            }) {
                *current = None;
            }
        }
    }

    /// Fetch one image whose origin was allowed for this document and session. The grant and the
    /// document's path grant are checked before the request and again before returning.
    pub async fn fetch<G: PathGrants + Sync + ?Sized>(
        &self,
        grants: &G,
        document_path: String,
        session: String,
        source: String,
    ) -> Result<RemoteImage, String> {
        let mut url = image_url(&source)?;
        url.set_fragment(None);
        let origin = url.origin().ascii_serialization();
        let (token, canonical_path) = self
            .grant
            .lock()
            .map_err(|_| "Image permission unavailable")?
            .as_ref()
            .filter(|grant| grant.document_path == document_path && grant.session == session)
            .and_then(|grant| {
                grant
                    .origins
                    .get(&origin)
                    .map(|token| (token.clone(), grant.canonical_path.clone()))
            })
            .ok_or("Image origin is not allowed for this document")?;
        let _request = self
            .requests
            .try_acquire()
            .map_err(|_| "Too many image requests")?;
        let _connection = self
            .connections
            .acquire()
            .await
            .map_err(|_| "Image loading unavailable")?;
        if token.is_cancelled() || grants.normalize_existing_file(&document_path)? != canonical_path
        {
            return Err("Image permission expired".into());
        }
        grants.require_granted_normalized(&canonical_path, "Markdown document")?;

        let client = self.client.get_or_init(|| {
            let config = ClientConfig {
                max_redirects: 3,
                max_response_bytes: MAX_IMAGE_BYTES,
                address_policy: self.address_policy.clone(),
                retry: RetryPolicy::none(),
                ..ClientConfig::default().single_deadline(Duration::from_secs(10))
            };
            AsyncClient::new(config).map_err(|_| "Image loading unavailable".into())
        });
        let request = Request::get(url.as_str())
            .header("Accept", "image/png, image/jpeg")
            // The shared client includes the request's own origin and refuses other origins.
            .approved_redirect_origins(ApprovedOrigins::new())
            .cancel(token.clone());
        let response = client
            .as_ref()
            .map_err(Clone::clone)?
            .send(&request)
            .await
            .map_err(|_| "Couldn't load remote image")?;
        let content_type = response.header("content-type").unwrap_or_default();
        let mime = content_type
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let (mime, format) = match mime.as_str() {
            "image/png" => ("image/png", ImageFormat::Png),
            "image/jpeg" => ("image/jpeg", ImageFormat::Jpeg),
            _ => return Err("Remote image must be PNG or JPEG".into()),
        };
        if image::guess_format(&response.body).ok() != Some(format) {
            return Err("Remote image does not match its content type".into());
        }
        let body = Cursor::new(response.body.as_slice());
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
        limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
        limits.max_alloc = Some(8 * 1024 * 1024);
        let (width, height) = if format == ImageFormat::Png {
            let decoder =
                PngDecoder::with_limits(body, limits).map_err(|_| "Invalid remote image")?;
            if decoder.is_apng().map_err(|_| "Invalid remote image")? {
                return Err("Animated remote images are unsupported".into());
            }
            decoder.dimensions()
        } else {
            let mut reader = ImageReader::with_format(body, format);
            reader.limits(limits);
            reader
                .into_dimensions()
                .map_err(|_| "Invalid remote image")?
        };
        if width == 0
            || height == 0
            || width > MAX_IMAGE_DIMENSION
            || height > MAX_IMAGE_DIMENSION
            || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
        {
            return Err("Remote image dimensions exceed the limit".into());
        }
        let base64 = STANDARD.encode(response.body);
        if token.is_cancelled() {
            return Err("Image permission expired".into());
        }
        grants.require_granted_normalized(&canonical_path, "Markdown document")?;
        Ok(RemoteImage { mime, base64 })
    }
}

#[cfg(test)]
mod tests;
