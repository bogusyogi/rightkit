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
