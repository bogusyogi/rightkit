//! Small capsule and card widgets as display lists: the hover disc under a control with its
//! inverted glyph colours, the copy-flash mix and the cross-fade between two icons. Colours and
//! sizes are arguments, and icons come from the host's callbacks.

use crate::draw::{circle_op, fade_ops, DrawOp, Rgba};

/// The colours of a hoverable control.
#[derive(Clone, Copy, Debug)]
pub struct HoverColors {
    /// The disc under the pointer, and the glyph at rest.
    pub tint: Rgba,
    /// The glyph once the disc is full.
    pub ink: Rgba,
    /// The surface behind the control, for the glyph's cut-outs.
    pub behind: Rgba,
}

/// The colours to draw the glyph with at this hover amount.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoverGlyph {
    /// The hover amount, clamped to `0..=1`.
    pub hot: f32,
    pub glyph: Rgba,
    pub cutout: Rgba,
}

/// Pushes the hover disc (none at rest) and returns the glyph's colours over it.
pub fn push_hover_disc(
    ops: &mut Vec<DrawOp>,
    (cx, cy): (f32, f32),
    radius: f32,
    colors: HoverColors,
    hot: f32,
) -> HoverGlyph {
    let hot = hot.clamp(0.0, 1.0);
    if hot > 0.003 {
        ops.push(circle_op(cx, cy, radius, colors.tint.mul_alpha(hot)));
    }
    HoverGlyph {
        hot,
        glyph: colors.tint.lerp(colors.ink, hot),
        cutout: colors.behind.lerp(colors.tint, hot),
    }
}

/// Pushes `icon`, replaced by `mark` as `check` rises and dimmed by up to `dim_depth` as `dim`
/// rises.
pub fn push_flashed_icon(
    ops: &mut Vec<DrawOp>,
    icon: Vec<DrawOp>,
    mark: impl FnOnce() -> Vec<DrawOp>,
    (check, dim): (f32, f32),
    dim_depth: f32,
) {
    let (check, dim) = (check.clamp(0.0, 1.0), dim.clamp(0.0, 1.0));
    if check <= 0.003 && dim <= 0.003 {
        ops.extend(icon);
        return;
    }
    let keep = (1.0 - check) * (1.0 - dim_depth * dim);
    if keep > 0.003 {
        ops.extend(fade_ops(&icon, keep));
    }
    if check > 0.003 {
        ops.extend(fade_ops(&mark(), check));
    }
}

/// Pushes the cross-fade from `first` (`mix` 0) to `second` (`mix` 1). A side too faint to show
/// is not built.
pub fn push_icon_swap(
    ops: &mut Vec<DrawOp>,
    mix: f32,
    first: impl FnOnce() -> Vec<DrawOp>,
    second: impl FnOnce() -> Vec<DrawOp>,
) {
    let mix = mix.clamp(0.0, 1.0);
    if mix < 0.997 {
        ops.extend(fade_ops(&first(), 1.0 - mix));
    }
    if mix > 0.003 {
        ops.extend(fade_ops(&second(), mix));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: Rgba = Rgba::rgb(0xff_ff_ff);
    const CLEAR: Rgba = Rgba::new(0, 0, 0, 0.0);

    fn icon(x: f32) -> Vec<DrawOp> {
        vec![circle_op(x, 0.0, 1.0, WHITE)]
    }

    #[test]
    fn a_control_at_rest_has_no_disc_and_a_tinted_glyph() {
        let colors = HoverColors {
            tint: WHITE,
            ink: CLEAR,
            behind: CLEAR,
        };
        let mut ops = Vec::new();
        let rest = push_hover_disc(&mut ops, (0.0, 0.0), 4.0, colors, -1.0);
        assert!(ops.is_empty());
        assert_eq!((rest.hot, rest.glyph, rest.cutout), (0.0, WHITE, CLEAR));
        let full = push_hover_disc(&mut ops, (0.0, 0.0), 4.0, colors, 2.0);
        assert_eq!(ops, [circle_op(0.0, 0.0, 4.0, WHITE)]);
        assert_eq!((full.glyph, full.cutout), (CLEAR, WHITE));
    }

    #[test]
    fn the_flash_replaces_the_icon_with_the_mark_and_dims_it() {
        let mut ops = Vec::new();
        push_flashed_icon(&mut ops, icon(1.0), || icon(2.0), (0.0, 0.0), 0.5);
        assert_eq!(ops, icon(1.0));
        ops.clear();
        push_flashed_icon(&mut ops, icon(1.0), || icon(2.0), (1.0, 0.0), 0.5);
        assert_eq!(ops, icon(2.0));
        ops.clear();
        push_flashed_icon(&mut ops, icon(1.0), || icon(2.0), (0.0, 1.0), 0.5);
        assert_eq!(ops, fade_ops(&icon(1.0), 0.5));
    }

    #[test]
    fn a_swap_builds_only_the_sides_that_show() {
        let mut ops = Vec::new();
        push_icon_swap(&mut ops, 0.0, || icon(1.0), || unreachable!("hidden"));
        assert_eq!(ops, icon(1.0));
        ops.clear();
        push_icon_swap(&mut ops, 1.0, || unreachable!("hidden"), || icon(2.0));
        assert_eq!(ops, icon(2.0));
        ops.clear();
        push_icon_swap(&mut ops, 0.5, || icon(1.0), || icon(2.0));
        assert_eq!(ops.len(), 2);
    }
}
