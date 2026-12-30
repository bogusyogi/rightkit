//! A finished frame as a picture file, for the offscreen QA binary; its test runs in every build.

/// A 32-bit bitmap, top row first. The pixels are the window's own: premultiplied `0xAARRGGBB`, `stride` to a row.
pub(super) fn bitmap(
    pixels: &[u32],
    stride: usize,
    width: usize,
    height: usize,
) -> Option<Vec<u8>> {
    const HEAD: u32 = 54;
    let size = u32::try_from(width.checked_mul(height)?.checked_mul(4)?).ok()?;
    let rows = i32::try_from(height).ok()?;
    let columns = i32::try_from(width).ok()?;
    let mut file = Vec::with_capacity(HEAD as usize + size as usize);
    file.extend(b"BM");
    file.extend((HEAD + size).to_le_bytes());
    file.extend(0u32.to_le_bytes());
    file.extend(HEAD.to_le_bytes());
    file.extend(40u32.to_le_bytes());
    file.extend(columns.to_le_bytes());
    file.extend((-rows).to_le_bytes());
    file.extend(1u16.to_le_bytes());
    file.extend(32u16.to_le_bytes());
    file.extend([0u8; 4]);
    file.extend(size.to_le_bytes());
    file.extend([0u8; 16]);
    for row in 0..height {
        let start = row.checked_mul(stride)?;
        for pixel in pixels.get(start..start.checked_add(width)?)? {
            file.extend(pixel.to_le_bytes());
        }
    }
    Some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_written_row_by_row_without_the_unused_columns() {
        let pixels = [0xFF11_2233, 0x8044_5566, 0xDEAD_BEEF, 1, 2, 0xDEAD_BEEF];
        let file = bitmap(&pixels, 3, 2, 2).unwrap();
        assert_eq!(file.len(), 54 + 16);
        assert_eq!(&file[..2], b"BM");
        assert_eq!(&file[22..26], &(-2i32).to_le_bytes());
        assert_eq!(&file[54..58], &[0x33, 0x22, 0x11, 0xFF]);
        assert_eq!(&file[62..70], &[1, 0, 0, 0, 2, 0, 0, 0]);
        assert!(bitmap(&pixels, 3, 2, 3).is_none());
    }
}
