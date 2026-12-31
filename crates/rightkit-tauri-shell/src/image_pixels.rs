//! Decoded pixels for a surface the app paints itself (no webview): a bundled PNG and the current
//! desktop wallpaper.

use std::path::PathBuf;

use image::ImageFormat;

/// Straight-alpha RGBA, row by row from the top left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pixels {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

fn pixels(image: image::DynamicImage) -> Option<Pixels> {
    let rgba = image.into_rgba8();
    let (width, height) = rgba.dimensions();
    (width != 0 && height != 0).then(|| Pixels {
        rgba: rgba.into_raw(),
        width,
        height,
    })
}

pub fn png(bytes: &[u8]) -> Option<Pixels> {
    pixels(image::load_from_memory_with_format(bytes, ImageFormat::Png).ok()?)
}

fn jpeg_data_uri(uri: &str, max_width: u32) -> Option<Pixels> {
    let encoded = uri.split_once(";base64,")?.1;
    let bytes = crate::b64::decode(encoded)?;
    let mut decoded = image::load_from_memory_with_format(&bytes, ImageFormat::Jpeg).ok()?;
    if decoded.width() > max_width {
        decoded = decoded.thumbnail(max_width, u32::MAX);
    }
    pixels(decoded)
}

/// The wallpaper [`crate::wallpaper::data_uri`] finds, decoded and no wider than `max_width`.
/// Only JPEG is decoded (the Windows transcoded cache always is); anything else is `None`.
/// Blocking, with `data_uri`'s threading rule.
pub fn wallpaper(
    app: tauri::AppHandle,
    windows_roaming_appdata: fn() -> Option<PathBuf>,
    max_width: u32,
) -> Option<Pixels> {
    let uri = crate::wallpaper::data_uri(app, windows_roaming_appdata)?;
    jpeg_data_uri(&uri, max_width)
}

#[cfg(test)]
#[path = "../tests/private/image_pixels.rs"]
mod tests;
