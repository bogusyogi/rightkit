//! Small layout arithmetic for hand-painted cards. Sizes and gaps are the caller's.

/// The left edge of each of `widths`, laid in a row with `gap` between neighbours and centred in
/// `span` units starting at `start`. A row wider than the span overflows both sides equally.
pub fn centred_row(start: f32, span: f32, widths: &[f32], gap: f32) -> Vec<f32> {
    let gaps = widths.len().saturating_sub(1) as f32;
    let total = widths.iter().sum::<f32>() + gap * gaps;
    let mut x = start + (span - total) / 2.0;
    widths
        .iter()
        .map(|width| {
            let left = x;
            x += width + gap;
            left
        })
        .collect()
}

/// How a `view_w` by `view_h` drawing fits a `box_w` by `box_h` box without distortion: the scale
/// and the x and y offsets that centre it.
pub fn fit_viewbox(box_w: f32, box_h: f32, view_w: f32, view_h: f32) -> (f32, f32, f32) {
    let k = (box_w / view_w).min(box_h / view_h);
    (k, (box_w - view_w * k) / 2.0, (box_h - view_h * k) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_centred_with_gaps_only_between_neighbours() {
        assert_eq!(centred_row(10.0, 100.0, &[20.0, 30.0], 10.0), [30.0, 60.0]);
        assert_eq!(centred_row(0.0, 100.0, &[40.0], 8.0), [30.0]);
        assert!(centred_row(0.0, 100.0, &[], 8.0).is_empty());
    }

    #[test]
    fn a_drawing_fits_the_tighter_side_and_is_centred_on_the_other() {
        assert_eq!(fit_viewbox(20.0, 10.0, 10.0, 10.0), (1.0, 5.0, 0.0));
    }
}
