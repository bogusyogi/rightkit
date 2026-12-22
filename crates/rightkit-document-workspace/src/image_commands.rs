//! Command bodies for the image viewer: a PNG at the size the screen needs (or full detail) for formats
//! the webview cannot show, read-only camera details, and the GPS location on request.
//!
//! Every path is granted before a byte is read, and every read is bounded by [`MAX_IMAGE_BYTES`].

use std::io::Read;

use base64::Engine as _;
use serde::Serialize;

use crate::error::{broker_error, WorkspaceError};
use crate::grants::{authorize_existing_for_read, PathGrants};
use crate::image_decode::{self, MAX_IMAGE_BYTES};
use crate::image_exif::{self, CameraDetails, GeoPoint};

/// A decoded picture for the viewer. `png_base64` is a PNG, so the webview shows it as a data URL.
#[derive(Debug, Serialize)]
pub struct ImageViewPayload {
    /// Pixel size of the PNG.
    pub width: u32,
    pub height: u32,
    /// Pixel size of the source image. Ask again with this longest edge for full detail.
    pub source_width: u32,
    pub source_height: u32,
    pub png_base64: String,
}

/// Decode a granted image to a PNG whose longest edge is at most `max_edge`. A larger request gives
/// full detail; the source size is returned so the caller can ask for it.
pub fn image_view(
    grants: &dyn PathGrants,
    path: &str,
    max_edge: u32,
) -> Result<ImageViewPayload, WorkspaceError> {
    let path = authorize_existing_for_read(path, grants).map_err(broker_error)?;
    let bytes = read_bounded(&path)?;
    let decoded = image_decode::decode_png(&bytes, max_edge)?;
    Ok(ImageViewPayload {
        width: decoded.size.width,
        height: decoded.size.height,
        source_width: decoded.source.width,
        source_height: decoded.source.height,
        png_base64: base64::engine::general_purpose::STANDARD.encode(&decoded.png),
    })
}

/// Camera, lens, exposure and capture-date details of a granted image. Returns empty details when
/// the file has no readable Exif. The location is a separate call, made only on request.
pub fn image_camera_details(
    grants: &dyn PathGrants,
    path: &str,
) -> Result<CameraDetails, WorkspaceError> {
    let path = authorize_existing_for_read(path, grants).map_err(broker_error)?;
    let bytes = read_bounded(&path)?;
    Ok(image_exif::read_camera_details(&bytes))
}

/// The GPS position of a granted image, or `None` when the file carries none. Call this only when
/// the user asks for it: the location is private.
pub fn image_location(
    grants: &dyn PathGrants,
    path: &str,
) -> Result<Option<GeoPoint>, WorkspaceError> {
    let path = authorize_existing_for_read(path, grants).map_err(broker_error)?;
    let bytes = read_bounded(&path)?;
    Ok(image_exif::read_location(&bytes))
}

/// Read a regular file of at most [`MAX_IMAGE_BYTES`]. The size is checked on the open handle and the
/// read itself is capped, so a file that grows during the read cannot exceed the limit.
fn read_bounded(path: &str) -> Result<Vec<u8>, WorkspaceError> {
    let file = std::fs::File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(WorkspaceError::FileNotFound("not a file".to_string()));
    }
    if metadata.len() > MAX_IMAGE_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
    file.take(MAX_IMAGE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

fn too_large() -> WorkspaceError {
    WorkspaceError::DocumentTooLarge(format!(
        "the image is larger than {} MB",
        MAX_IMAGE_BYTES / (1024 * 1024)
    ))
}
