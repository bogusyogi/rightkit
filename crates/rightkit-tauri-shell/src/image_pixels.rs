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
mod tests {
    use super::*;

    fn encoded(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(width, height)
            .write_to(&mut out, format)
            .expect("encode");
        out.into_inner()
    }

    #[test]
    fn a_png_decodes_to_rgba_and_junk_does_not() {
        let decoded = png(&encoded(3, 2, ImageFormat::Png)).expect("png");
        assert_eq!(
            (decoded.width, decoded.height, decoded.rgba.len()),
            (3, 2, 24)
        );
        assert_eq!(png(b"junk"), None);
    }

    #[test]
    fn a_wide_jpeg_wallpaper_is_thumbnailed() {
        let uri = format!(
            "data:image/jpeg;base64,{}",
            crate::b64::encode(&encoded(40, 20, ImageFormat::Jpeg))
        );
        let decoded = jpeg_data_uri(&uri, 10).expect("jpeg");
        assert_eq!((decoded.width, decoded.height), (10, 5));
        assert_eq!(jpeg_data_uri("data:image/jpeg,nope", 10), None);
    }
}
