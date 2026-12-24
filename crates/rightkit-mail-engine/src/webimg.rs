use rightkit_mail::images::{dimensions, trackers};
mod placeholder;

use dimensions::{image_dimensions_within_limit, image_magic_matches, is_allowed_image_mime};
use placeholder::tracker_placeholder_hash;
pub use placeholder::FetchOutcome;

// Remote-image cache. When the user consents to load remote images (the reader
// "Images" toggle), each image is fetched ONCE in Rust — consistent with the
// "all egress is in Rust" rule — and cached on disk keyed by a hash of the URL.
// Subsequent opens read from the cache, so images don't re-download / flash.
//
// The cache is a namespace of the shared `CacheSet` in `attach_cache` (RightKit
// `rightkit-cache`: LRU eviction, atomic writes, one combined byte budget with
// attachments); the fetch goes through `rightkit-http` (public-web address
// policy, no redirects, no retries).
//
// Strictly gated behind the per-thread Images consent at the call site; this
// module never fetches on its own. HTTPS only, public IPs only, common bitmap
// image types only, size-capped.

use rightkit_cache::{DiskCache, Key};
use rightkit_http::{
    validate_public_https_url, Client, ClientConfig, HttpError, ProxyMode, Request, RetryPolicy,
    StreamResponse,
};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::Semaphore;
use url::Url;

const MAX_BYTES: usize = 8 * 1024 * 1024; // 8 MB per image
const MAX_CONCURRENT_FETCHES: usize = 4;
const FETCH_TIMEOUT: Duration = Duration::from_secs(12);
/// Every cache entry is a normalized PNG (see `normalize_image`), so the mime
/// type is a constant and needs no sidecar file.
const CACHED_MIME: &str = "image/png";

fn cache() -> Result<&'static DiskCache, String> {
    crate::attach_cache::cache_set()?
        // Namespace (and folder name) of the image cache under the data dir.
        .get(crate::host::host().files.image_cache)
        .ok_or_else(|| "imgcache namespace missing".to_string())
}

/// Public id for a cached image: the rightkit key hash of its source string
/// (a remote URL, or a message id plus cid for inline images). It is the
/// `<image scheme>://<id>` value the reader sees.
fn image_id(source: &str) -> String {
    Key::url(source).hash().to_string()
}

/// The cache slot for an image id. `DiskCache` keys are not constructible from
/// a hash string, so the slot is keyed by the id itself.
fn image_slot(id: &str) -> Key {
    Key::new(&[id])
}

/// Blocking fetch settings: one attempt, no redirects, the public-web address
/// policy (the default), and a proxy only from the environment as before.
fn image_client_config() -> ClientConfig {
    ClientConfig {
        user_agent: crate::host::host().image_user_agent.to_string(),
        proxy: ProxyMode::Environment,
        retry: RetryPolicy::none(),
        max_redirects: 0,
        https_only: true,
        ..ClientConfig::default()
    }
}

/// Apply the shared public-https URL policy (`rightkit-http`: https only, no
/// credentials, no local/internal/non-public host, no legacy IPv4 spelling) to
/// the ORIGINAL input, then parse it. The policy must see the caller's spelling:
/// `Url::parse` rewrites hosts such as `0x08080808`, which would hide them from
/// the legacy-spelling refusal. Resolved addresses are vetted by the client on
/// every connection, so no DNS lookup happens here. The parsed form is the cache
/// key and the fetched URL, so it is checked too (a parser that reads the same
/// text as another host cannot slip past either view).
fn parse_image_url(url: &str) -> Result<Url, String> {
    let blocked = |e: rightkit_http::UrlPolicyError| format!("image URL blocked: {e}");
    validate_public_https_url(url).map_err(blocked)?;
    let parsed = Url::parse(url).map_err(|_| "invalid image URL".to_string())?;
    validate_public_https_url(parsed.as_str()).map_err(blocked)?;
    Ok(parsed)
}

/// Fetch a remote image, caching it on disk by URL hash. Returns the cache id
/// and mime type ([`FetchOutcome`]), never the bytes. Errors (bad scheme, non-image, private host, too large,
/// network) are surfaced so the caller can leave the image blocked.
///
/// `block_trackers` gates the known-tracker-host short-circuit (Settings →
/// Privacy → "Block known email trackers", DEFAULT ON). When true and the
/// URL's host matches the bundled blocklist, this returns the shared
/// placeholder WITHOUT resolving DNS or making any network call — the host
/// check runs on the parsed URL string alone, before `parse_image_url` and
/// before the client's own address vetting.
pub async fn fetch_remote_image(url: &str, block_trackers: bool) -> Result<FetchOutcome, String> {
    if block_trackers {
        if let Some(host) = Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
        {
            if trackers::is_tracker_host(&host) {
                // Reads, and may write, the disk cache: keep it off the async workers.
                let hash = tokio::task::spawn_blocking(tracker_placeholder_hash)
                    .await
                    .map_err(|e| format!("placeholder task: {e}"))??;
                return Ok(FetchOutcome {
                    mime_type: "image/png".to_string(),
                    hash,
                    blocked: true,
                });
            }
        }
    }
    let parsed = parse_image_url(url)?;
    let cache = cache()?;
    let id = image_id(parsed.as_str());

    // Cache hit — check on a blocking thread so we don't perform fs I/O on a
    // Tokio async worker.
    let slot = image_slot(&id);
    let hit = tokio::task::spawn_blocking(move || -> bool {
        match crate::attach_cache::read_sealed(cache, &slot) {
            Some(bytes) if cache_entry_is_valid(CACHED_MIME, &bytes) => true,
            Some(_) => {
                cache.remove(&slot);
                false
            }
            None => false,
        }
    })
    .await
    .map_err(|e| format!("cache check task: {e}"))?;
    if hit {
        return Ok(FetchOutcome {
            mime_type: CACHED_MIME.to_string(),
            hash: id,
            blocked: false,
        });
    }

    let _permit = fetch_semaphore()
        .acquire()
        .await
        .map_err(|e| format!("image fetch semaphore: {e}"))?;
    let source = parsed.as_str().to_string();
    let bytes = tokio::task::spawn_blocking(move || fetch_image_bytes(&source))
        .await
        .map_err(|e| format!("image fetch task: {e}"))??;

    // Normalize: decode + re-encode to a canonical PNG. This IS the sanitization
    // step — decoding and re-encoding destroys any embedded payload/EXIF/polyglot
    // and guarantees the cached bytes are a real, benign raster (a decode failure
    // means the bytes weren't a valid image, and we reject them). We deliberately
    // do NOT run a per-image Windows Defender scan here: it would be scanning the
    // output of our own encoder (redundant), it spawned MpCmdRun.exe per image
    // (multi-second render latency — the measured P1 in the audit), and it's
    // Windows-only in a hot path. Defender still scans user-saved *attachments*
    // (the real threat vector) in `save_download_bytes`.
    //
    // Offload the CPU-heavy decode+re-encode and the blocking cache write to a
    // dedicated blocking thread so Tokio async workers are not stalled.
    let slot = image_slot(&id);
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let norm = normalize_image(&bytes)?;
        // A failed write fails the fetch, as it always has.
        crate::attach_cache::write_sealed(cache, &slot, &norm)
            .map_err(|e| format!("cache image: {e}"))?;
        crate::attach_cache::enforce_shared_budget();
        Ok(())
    })
    .await
    .map_err(|e| format!("image normalize task: {e}"))??;

    Ok(FetchOutcome {
        mime_type: CACHED_MIME.to_string(),
        hash: id,
        blocked: false,
    })
}

/// One blocking HTTP GET through `rightkit-http`, with the status, size and
/// type checks that the remote-image path has always applied. Returns the raw
/// body; the caller normalizes it.
fn fetch_image_bytes(url: &str) -> Result<Vec<u8>, String> {
    let client = Client::new(image_client_config());
    let req = Request::get(url)
        .timeout(FETCH_TIMEOUT)
        .retry(RetryPolicy::none());
    let resp = client
        .stream_any(&req)
        .map_err(|e| format!("fetch image: {e}"))?;
    let status = resp.status;
    if (300..400).contains(&status) {
        return Err("image redirects are blocked".into());
    }
    if !(200..300).contains(&status) {
        return Err(format!("image http {status}"));
    }
    if resp
        .header("content-length")
        .and_then(|v| v.trim().parse::<u64>().ok())
        .is_some_and(|n| n > MAX_BYTES as u64)
    {
        return Err("image too large".into());
    }
    let mime = resp
        .header("content-type")
        .map(normalize_mime)
        .unwrap_or_default();
    if !is_allowed_image_mime(&mime) {
        return Err("unsupported image type".into());
    }
    let bytes = read_limited_body(resp)?;
    if !cache_entry_is_valid(&mime, &bytes) {
        return Err("image type mismatch".into());
    }
    Ok(bytes)
}

/// Cache an inline (cid:) image's bytes under a stable key (message id + cid),
/// normalized (decode→re-encode PNG, same sanitization as remote images).
/// Returns the cache id so the reader can load it via the image-scheme
/// protocol instead of crossing IPC as a base64 data: URL.
pub fn cache_inline_image(key: &str, bytes: &[u8]) -> Result<String, String> {
    check_inline_image(bytes)?;
    let cache = cache()?;
    let id = image_id(key);
    let norm = normalize_image(bytes)?;
    crate::attach_cache::write_sealed(cache, &image_slot(&id), &norm)
        .map_err(|e| format!("cache inline image: {e}"))?;
    crate::attach_cache::enforce_shared_budget();
    Ok(id)
}

/// The remote-image checks (size, type, magic, header dimensions) for bytes
/// from a message, run before anything decodes them.
fn check_inline_image(bytes: &[u8]) -> Result<(), String> {
    ["image/png", "image/jpeg", "image/gif", "image/webp"]
        .into_iter()
        .any(|mime| cache_entry_is_valid(mime, bytes))
        .then_some(())
        .ok_or_else(|| "inline image rejected".to_string())
}

/// Read a normalized image out of the cache by its id (see `image_id`).
/// Returns `(mime, bytes)`. Used by the image-scheme protocol handler so
/// the webview loads cached images directly instead of via giant data: URLs.
pub fn cached_image(hash: &str) -> Option<(String, Vec<u8>)> {
    // Reject anything that isn't a clean hex id (no path traversal).
    if hash.is_empty() || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let cache = cache()
        .map_err(|e| crate::write_perf_diag(&format!("image cache unavailable reason={e}")))
        .ok()?;
    let bytes = crate::attach_cache::read_sealed(cache, &image_slot(hash))?;
    Some((CACHED_MIME.to_string(), bytes))
}

pub fn clear_cache() -> Result<usize, String> {
    Ok(cache()?.clear().entries)
}

/// Decode then re-encode an image to PNG. Decoding from memory and
/// re-serializing drops any trailing/embedded data and normalizes the pixel buffer.
/// The EXIF orientation is applied to the pixels first, because the tag is dropped too.
fn normalize_image(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use image::ImageDecoder as _;
    let failed = |_: image::ImageError| "image decode failed".to_string();
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "image decode failed".to_string())?
        .into_decoder()
        .map_err(failed)?;
    // The allocation cap that `ImageReader::decode` applies and `into_decoder` does not.
    let mut limits = image::Limits::default();
    limits.reserve(decoder.total_bytes()).map_err(failed)?;
    decoder.set_limits(limits).map_err(failed)?;
    // Unreadable metadata does not refuse an image that decodes.
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(decoder).map_err(failed)?;
    img.apply_orientation(orientation);
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .map_err(|_| "image re-encode failed".to_string())?;
    Ok(out.into_inner())
}

fn normalize_mime(mime: &str) -> String {
    mime.split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn cache_entry_is_valid(mime: &str, bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && bytes.len() <= MAX_BYTES
        && is_allowed_image_mime(mime)
        && image_magic_matches(mime, bytes)
        && image_dimensions_within_limit(mime, bytes)
}

/// The body, capped at `MAX_BYTES` by the owner's `StreamResponse::copy_to` (an over-long body
/// fails with `BodyTooLarge`; nothing past the cap is kept).
fn read_limited_body(resp: StreamResponse) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    resp.copy_to(&mut bytes, MAX_BYTES as u64, |_| {})
        .map_err(|e| match e {
            HttpError::BodyTooLarge { .. } => "image too large".to_string(),
            other => format!("read image body: {other}"),
        })?;
    Ok(bytes)
}

fn fetch_semaphore() -> &'static Semaphore {
    static FETCH_SEMAPHORE: OnceLock<Semaphore> = OnceLock::new();
    FETCH_SEMAPHORE.get_or_init(|| Semaphore::new(MAX_CONCURRENT_FETCHES))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exif_orientation_of_a_photo_is_applied_before_it_is_re_encoded() {
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(16, 8)
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        let jpeg = jpeg.into_inner();
        // An APP1 Exif segment holding one tag: Orientation (0x0112) = 6, "rotate 90".
        let exif: &[u8] = b"\xff\xe1\x00\x22Exif\0\0II*\0\x08\0\0\0\x01\0\
            \x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let photo = [&jpeg[..2], exif, &jpeg[2..]].concat();

        let stored = image::load_from_memory(&normalize_image(&photo).unwrap()).unwrap();
        assert_eq!((stored.width(), stored.height()), (8, 16));
    }
}
