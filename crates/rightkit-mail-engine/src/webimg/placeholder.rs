// The shared "tracker blocked" placeholder image: a 1x1 transparent PNG,
// cached under a fixed key so it's servable through the normal
// image-scheme protocol path (same as any other cached image) instead
// of a special-cased response. Encoded + written to disk once, lazily, the
// first time a tracker host is blocked; every later block reuses the same
// cache hash.
use super::*;

/// Cache key for the shared placeholder (see module docs above).
fn placeholder_key() -> &'static str {
    crate::host::host().files.image_placeholder_key
}

/// Result of a tracker-blocklist check on a remote-image fetch: either the
/// fetch proceeds normally, or it's short-circuited to the placeholder.
#[derive(Debug)]
pub struct FetchOutcome {
    pub mime_type: String,
    pub hash: String,
    pub blocked: bool,
}

/// The cache hash for the shared tracker-blocked placeholder, encoding + disk
/// caching it on first use. Reuses `cache_inline_image`'s write path so the
/// bytes served through image-scheme are identical to any other cached
/// image (same protocol handler, same Cache-Control headers). Subsequent
/// calls are a cache-key lookup only (no re-encode).
pub(super) fn tracker_placeholder_hash() -> Result<String, String> {
    use image::{ImageBuffer, Rgba};
    // Not memoized: the entry can be cleared or evicted, and a failed write
    // must be retried.
    let id = image_id(placeholder_key());
    if crate::attach_cache::read_sealed(cache()?, &image_slot(&id)).is_some() {
        return Ok(id);
    }
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_pixel(1, 1, Rgba([0, 0, 0, 0]));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .map_err(|_| "placeholder image encode failed".to_string())?;
    cache_inline_image(placeholder_key(), &bytes)
}
