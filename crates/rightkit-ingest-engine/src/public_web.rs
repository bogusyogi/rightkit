//! The engine's public-web network policy, handed to `rightkit-media-fetch`: every fetch goes
//! through `rightkit_http::urlguard`, which vets each address (and each redirect hop) against the
//! public-web policy.

use rightkit_http::urlguard;
use rightkit_media_fetch::web::{ImageRequest, ImageResponse, PublicWeb, WebError};

pub(crate) struct EnginePublicWeb;

impl PublicWeb for EnginePublicWeb {
    fn ensure_public_http_url(&self, url: &str) -> Result<(), String> {
        urlguard::ensure_public_http_url(url)
    }

    fn ensure_public_and_resolved(&self, url: &str) -> Result<(), String> {
        urlguard::ensure_public_and_resolved(url)
    }

    fn get_image(&self, request: &ImageRequest<'_>) -> Result<ImageResponse, WebError> {
        let client =
            urlguard::public_web_client(request.user_agent, request.timeout, request.max_redirects);
        let resp = client
            .send_any(
                &rightkit_http::Request::get(request.url)
                    .header("Referer", request.referer)
                    .header("Accept", request.accept)
                    .max_response_bytes(usize::try_from(request.max_bytes).unwrap_or(usize::MAX)),
            )
            .map_err(|e| {
                if urlguard::is_body_phase(&e) {
                    WebError::Body(urlguard::error_text(&e))
                } else {
                    WebError::Fetch(urlguard::error_text(&e))
                }
            })?;
        Ok(ImageResponse {
            status: resp.status,
            content_type: resp.header("content-type").map(str::to_string),
            body: resp.body,
        })
    }
}
