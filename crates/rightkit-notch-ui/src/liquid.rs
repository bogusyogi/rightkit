//! The liquid form, drawn in code on the software canvas.
//!
//! One form carries five states: resting (slow and still), working (quicker, turning over), needs you (warm
//! amber, always drawn with a count and a label by the host), listening (a soft ring) and done (a brief settle,
//! then resting). Reduced motion draws every state as a steady form at time zero: the shape does not move, the
//! listening ring stays at its first frame, there is no settle, and the host's label carries the state. The form is not an image or a
//! video; the palette is `rightkit_theme::porcelain`.

use std::f32::consts::TAU;
use std::time::Duration;

use rightkit_theme::porcelain::{Palette, Rgb};
use rightkit_win_ui::canvas::Canvas;

/// Edge of the square the form is drawn in, in pixels, at 1x.
pub const FORM_SIZE: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiquidState {
    Resting,
    Working,
    NeedsYou(u32),
    Listening,
    Done,
}

impl LiquidState {
    pub const fn count(self) -> Option<u32> {
        match self {
            Self::NeedsYou(count) => Some(count),
            _ => None,
        }
    }

    pub const fn animates(self, reduce_motion: bool) -> bool {
        !reduce_motion
    }
}

fn blend_rgb(from: Rgb, to: Rgb, progress: f32, alpha: u32) -> u32 {
    let channel = |shift: u32| {
        let start = ((from >> shift) & 0xff) as f32;
        let end = ((to >> shift) & 0xff) as f32;
        ((start + (end - start) * progress) * alpha as f32 / 255.0).round() as u32
    };
    (alpha << 24) | (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

/// Draw the form centred on `center` at `size` pixels (use [`FORM_SIZE`] times the display scale). `elapsed` is
/// the time since the state began; the host redraws on its frame timer while the state animates.
pub fn paint(
    canvas: &mut Canvas,
    center: (f32, f32),
    size: usize,
    state: LiquidState,
    palette: &Palette,
    elapsed: Duration,
    reduce_motion: bool,
) {
    let time = if reduce_motion {
        0.0
    } else {
        elapsed.as_secs_f32()
    };
    let (period, turn, scale) = match state {
        LiquidState::Resting => (8.0, 0.0, 1.0),
        LiquidState::Working => (1.8, TAU * (time % 6.0) / 6.0, 1.0),
        LiquidState::NeedsYou(_) => (5.0, 0.0, 1.0 + 0.04 * (1.0 - (TAU * time / 1.6).cos())),
        LiquidState::Listening => (3.0, 0.0, 1.0),
        LiquidState::Done if !reduce_motion => {
            (8.0, 0.0, 1.0 + 0.08 * (1.0 - time).max(0.0).powi(2))
        }
        LiquidState::Done => (8.0, 0.0, 1.0),
    };
    let (cx, cy) = center;
    let half = size as f32 / 2.0;
    if matches!(state, LiquidState::Listening) {
        let ring = (time % 1.4) / 1.4;
        canvas.stroke_arc(
            cx,
            cy,
            half + ring * size as f32 / 4.0,
            2.0,
            1.0,
            palette.liquid[1],
            0.45 * (1.0 - ring),
        );
    }
    let phase = if matches!(state, LiquidState::Done) {
        0.0
    } else {
        TAU * (time % period) / period
    };
    let points = (0..72)
        .map(|index| {
            let angle = index as f32 * TAU / 72.0;
            let contour =
                1.0 + 0.075 * (3.0 * angle - phase).cos() + 0.035 * (2.0 * angle + phase).sin();
            let radius = 0.4 * size as f32 * scale * contour;
            (
                half + radius * (angle + turn).cos(),
                half + radius * (angle + turn).sin(),
            )
        })
        .collect();
    let mut form = Canvas::new(size, size);
    form.fill_polygon(&[points], 0xffffff, 1.0);

    let [highlight, middle, edge] = match state {
        LiquidState::NeedsYou(_) => palette.amber,
        _ => palette.liquid,
    };
    for (index, pixel) in form.pixels.iter_mut().enumerate() {
        let alpha = *pixel >> 24;
        if alpha == 0 {
            continue;
        }
        let dx = (index % size) as f32 / size as f32 - 0.35;
        let dy = (index / size) as f32 / size as f32 - 0.30;
        let distance = (dx.hypot(dy) / 0.9).min(1.0);
        *pixel = if distance < 0.55 {
            blend_rgb(highlight, middle, distance / 0.55, alpha)
        } else {
            blend_rgb(middle, edge, (distance - 0.55) / 0.45, alpha)
        };
    }
    canvas.draw_image(
        &form.pixels,
        (size, size),
        cx - half,
        cy - half,
        size as f32,
        size as f32,
    );
}
