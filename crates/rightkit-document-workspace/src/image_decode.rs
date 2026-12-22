//! Decode still images the webview cannot show (TIFF, HEIC) and large images at the size the screen
//! needs. The operating system's own decoder does the work: ImageIO on macOS, the Windows Imaging
//! Component on Windows. No image crate is linked; the platform modules call the system directly.
//!
//! Every input is bounded before a decoder sees it: the file size, the source pixel count and the
//! output PNG size. A decoder failure is returned as a typed error with plain wording.

use crate::error::WorkspaceError;

/// Largest source file read for decoding.
pub const MAX_IMAGE_BYTES: u64 = 256 * 1024 * 1024;
/// Largest source image, in pixels, that is decoded at all.
pub const MAX_SOURCE_PIXELS: u64 = 200_000_000;
/// Largest edge a single decode may be asked for. A request above the source edge decodes the source.
pub const MAX_DECODE_EDGE: u32 = 16_384;
/// Largest PNG handed back to the webview.
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

#[cfg(target_os = "macos")]
use crate::image_system_macos as system;
#[cfg(windows)]
use crate::image_system_windows as system;

/// Fallback for platforms without a wired system decoder: every image is reported as unsupported.
#[cfg(not(any(target_os = "macos", windows)))]
mod system {
    use super::{DecodeError, ImageSize};

    pub(super) fn probe(_bytes: &[u8]) -> Result<ImageSize, DecodeError> {
        Err(DecodeError::Unsupported(
            "this system has no image decoder for this file".to_string(),
        ))
    }

    pub(super) fn decode(
        bytes: &[u8],
        _max_edge: u32,
    ) -> Result<(ImageSize, Vec<u8>), DecodeError> {
        probe(bytes).map(|size| (size, Vec::new()))
    }
}

/// Pixel size of a still image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct ImageSize {
    pub width: u32,
    pub height: u32,
}

/// Why an image could not be decoded. The message is user-facing wording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// The system decoder cannot read these bytes, or the codec for them is not installed.
    Unsupported(String),
    /// The file or the image is larger than the limits allow.
    TooLarge(String),
    /// The decoder failed part way through.
    Failed(String),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported(m) | Self::TooLarge(m) | Self::Failed(m) => f.write_str(m),
        }
    }
}

impl From<DecodeError> for WorkspaceError {
    fn from(error: DecodeError) -> Self {
        match error {
            DecodeError::Unsupported(m) => Self::UnsupportedFormat(m),
            DecodeError::TooLarge(m) => Self::DocumentTooLarge(m),
            DecodeError::Failed(m) => Self::Other(m),
        }
    }
}

/// A decoded PNG together with the source size and the size of the PNG's pixels.
#[derive(Debug)]
pub struct DecodedPng {
    /// Pixel size of the source image as its header declares it.
    pub source: ImageSize,
    /// Pixel size of `png`, after EXIF orientation and any downscale.
    pub size: ImageSize,
    pub png: Vec<u8>,
}

/// Read the pixel size from the header without keeping the decoded pixels. Rejects empty input,
/// oversize files and images above [`MAX_SOURCE_PIXELS`].
pub fn probe_size(bytes: &[u8]) -> Result<ImageSize, DecodeError> {
    check_input(bytes)?;
    let size = system::probe(bytes)?;
    check_pixels(size)?;
    Ok(size)
}

/// Decode to a PNG whose longest edge is at most `max_edge` (clamped to [`MAX_DECODE_EDGE`] and to
/// the source's own longest edge, so a larger request gives full detail). Images are never
/// upscaled.
pub fn decode_png(bytes: &[u8], max_edge: u32) -> Result<DecodedPng, DecodeError> {
    check_input(bytes)?;
    let source = system::probe(bytes)?;
    check_pixels(source)?;
    let longest = source.width.max(source.height).max(1);
    let edge = max_edge.clamp(1, MAX_DECODE_EDGE).min(longest);
    let (size, png) = system::decode(bytes, edge)?;
    if png.is_empty() {
        return Err(DecodeError::Failed(
            "the system decoder returned no pixels".to_string(),
        ));
    }
    if png.len() > MAX_OUTPUT_BYTES {
        return Err(DecodeError::TooLarge(
            "the decoded picture is too large to show at this size".to_string(),
        ));
    }
    Ok(DecodedPng { source, size, png })
}

/// Fit `width` x `height` inside a square of `max_edge`, keeping the aspect ratio. Never upscales.
pub fn fit_within(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest == 0 || longest <= max_edge {
        return (width.max(1), height.max(1));
    }
    let scale = |side: u32| -> u32 {
        let scaled = u64::from(side) * u64::from(max_edge) / u64::from(longest);
        u32::try_from(scaled.max(1)).unwrap_or(max_edge)
    };
    (scale(width), scale(height))
}

fn check_input(bytes: &[u8]) -> Result<(), DecodeError> {
    if bytes.is_empty() {
        return Err(DecodeError::Unsupported("the file is empty".to_string()));
    }
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(DecodeError::TooLarge(format!(
            "the image is larger than {} MB",
            MAX_IMAGE_BYTES / (1024 * 1024)
        )));
    }
    Ok(())
}

fn check_pixels(size: ImageSize) -> Result<(), DecodeError> {
    let pixels = u64::from(size.width) * u64::from(size.height);
    if pixels > MAX_SOURCE_PIXELS {
        return Err(DecodeError::TooLarge(format!(
            "the image has more than {} megapixels",
            MAX_SOURCE_PIXELS / 1_000_000
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::fit_within;

    #[test]
    fn fit_keeps_aspect_and_never_upscales() {
        assert_eq!(fit_within(4000, 2000, 1000), (1000, 500));
        assert_eq!(fit_within(300, 200, 1000), (300, 200));
        assert_eq!(fit_within(1, 4000, 100), (1, 100));
    }
}
