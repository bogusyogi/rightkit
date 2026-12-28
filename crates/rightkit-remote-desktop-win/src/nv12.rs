//! BGRA to NV12, BT.709 limited range.

/// Bytes in one NV12 picture of even dimensions.
pub fn len(width: usize, height: usize) -> usize {
    width * height * 3 / 2
}

/// Converts the top-left `width` x `height` (both even) of a BGRA picture whose rows are `stride` bytes apart.
/// Returns `false`, writing nothing, when the dimensions or buffer sizes do not fit.
pub fn from_bgra(src: &[u8], stride: usize, width: usize, height: usize, dst: &mut [u8]) -> bool {
    if width == 0
        || height == 0
        || !width.is_multiple_of(2)
        || !height.is_multiple_of(2)
        || stride < width * 4
        || src.len() < stride * (height - 1) + width * 4
        || dst.len() != len(width, height)
    {
        return false;
    }
    let (luma, chroma) = dst.split_at_mut(width * height);
    for (row, out) in luma.chunks_exact_mut(width).enumerate() {
        let line = &src[row * stride..][..width * 4];
        for (p, y) in line.as_chunks::<4>().0.iter().zip(out) {
            let (b, g, r) = (i32::from(p[0]), i32::from(p[1]), i32::from(p[2]));
            *y = (16 + ((47 * r + 157 * g + 16 * b + 128) >> 8)) as u8;
        }
    }
    for (row, out) in chroma.chunks_exact_mut(width).enumerate() {
        let top = &src[2 * row * stride..][..width * 4];
        let bottom = &src[(2 * row + 1) * stride..][..width * 4];
        let blocks = top.as_chunks::<8>().0.iter().zip(bottom.as_chunks::<8>().0);
        for ((t, u), uv) in blocks.zip(out.as_chunks_mut::<2>().0) {
            let mean = |c: usize| {
                (i32::from(t[c]) + i32::from(t[c + 4]) + i32::from(u[c]) + i32::from(u[c + 4]) + 2)
                    >> 2
            };
            let (b, g, r) = (mean(0), mean(1), mean(2));
            uv[0] = (128 + ((-26 * r - 86 * g + 112 * b + 128) >> 8)) as u8;
            uv[1] = (128 + ((112 * r - 102 * g - 10 * b + 128) >> 8)) as u8;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padded_rows_of_white_and_red_convert_to_limited_range() {
        let mut out = [0u8; 6];
        let row = |p: [u8; 4]| [p, p, [1, 2, 3, 4]].concat();
        let white = [row([255; 4]), row([255; 4])].concat();
        assert!(from_bgra(&white, 12, 2, 2, &mut out));
        assert_eq!(out, [235, 235, 235, 235, 128, 128]);
        let red = [row([0, 0, 255, 255]), row([0, 0, 255, 255])].concat();
        assert!(from_bgra(&red, 12, 2, 2, &mut out));
        assert_eq!(out, [63, 63, 63, 63, 102, 240]);
    }
}
