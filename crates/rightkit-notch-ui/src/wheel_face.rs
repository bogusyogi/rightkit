//! The painted face of a [`crate::wheel`] tool wheel: liquid opening, lit sector, names, the ring
//! of slots and the centre words. The application supplies every colour and size, its text as
//! rendered masks, and its own icons.

use crate::blur::{blur, coverage};
use crate::wheel::{
    CENTRE, Geometry, RING_SLOT, arrive, circle, core_radius, face_alpha, lerp, petal, ring_alpha,
    sector_q, smooth, strand, wedge,
};
use rightkit_win_ui::canvas::{Canvas, Mask, Rgb};

pub struct Style {
    pub ink: Rgb,
    pub lit_inset: f32,
    pub lit_fill: f32,
    pub ring_icon: f32,
    pub ring_lift_growth: f32,
    pub ring_rim: (f32, f32),
    pub ring_rim_width: f32,
    pub ring_icon_ink: (f32, f32),
    pub ring_pin_at: (f32, f32),
    pub ring_pin_unit: f32,
    pub icon: f32,
    pub icon_rise: f32,
    pub name_drop: f32,
    pub name_line: f32,
    pub two_line_rise: f32,
    pub name_opacity: f32,
    pub unavailable: f32,
    pub dulled: f32,
    pub lit_icon: f32,
    pub lit_name: f32,
    pub centre_fill: f32,
    pub centre_rim: f32,
    pub centre_rim_width: f32,
    pub cross_size: f32,
    pub cross_weight: f32,
    pub cross_opacity: f32,
    pub cross_rise: f32,
    pub close_y: f32,
    pub title_y: f32,
    pub hint_y: f32,
    pub hint_line: f32,
    pub hint_opacity: f32,
    pub arrive_scale: f32,
    pub shadow_alpha: f32,
    pub shadow_blur: f32,
    pub shadow_drop: f32,
    pub field_scale: f32,
}

pub struct CentreWords {
    pub title: Mask,
    pub hints: Vec<Mask>,
}

pub struct Tool<'a> {
    pub enabled: bool,
    pub lift: f32,
    pub dull: f32,
    pub names: &'a [Mask],
    pub lifted: &'a [Mask],
}

pub struct Ring<'a> {
    /// One entry per slot: whether it carries the pin badge.
    pub pinned: &'a [bool],
    pub bearing: f32,
    pub open: f32,
    pub lift: &'a [f32],
}

pub struct Frame<'a> {
    pub geometry: Geometry,
    pub scale: f32,
    pub t: f32,
    pub closing: bool,
    pub tools: &'a [Tool<'a>],
    pub lit: Option<usize>,
    pub centre_hovered: bool,
    pub centre: Option<&'a CentreWords>,
    pub close: Option<&'a Mask>,
    pub centre_fade: f32,
    pub ring: Ring<'a>,
}

fn ring_disc(
    style: &Style,
    geometry: Geometry,
    ring: &Ring<'_>,
    index: usize,
) -> ((f32, f32), f32) {
    let spot = geometry.ring_centre(index, ring.pinned.len(), ring.bearing);
    let anchor = (
        ring.bearing.cos() * 0.25 * geometry.side(),
        ring.bearing.sin() * 0.25 * geometry.side(),
    );
    let grow = lerp(0.5, 1.0, ring.open.clamp(0.0, 1.0));
    let lift = ring.lift.get(index).copied().unwrap_or(0.0).clamp(0.0, 1.0);
    let at = (
        anchor.0 + (spot.0 - anchor.0) * grow,
        anchor.1 + (spot.1 - anchor.1) * grow,
    );
    (
        at,
        RING_SLOT / 2.0 * grow * lerp(1.0, 1.0 + style.ring_lift_growth, lift),
    )
}

fn ring_body(
    style: &Style,
    geometry: Geometry,
    ring: &Ring<'_>,
    side: usize,
    centre: f32,
    scale: f32,
) -> Canvas {
    let mut canvas = Canvas::new(side, side);
    let alpha = ring.open.clamp(0.0, 1.0);
    for index in 0..ring.pinned.len() {
        let (at, radius) = ring_disc(style, geometry, ring, index);
        let disc = circle(centre + at.0 * scale, centre + at.1 * scale, radius * scale);
        canvas.fill_polygon(&[disc], style.ink, alpha);
    }
    canvas
}

fn drawn_up(field: &[f32], from: usize, to: usize) -> Vec<f32> {
    if from == to || from == 0 {
        return field.to_vec();
    }
    let ratio = from as f32 / to as f32;
    let taps: Vec<(usize, usize, f32)> = (0..to)
        .map(|at| {
            let source = ((at as f32 + 0.5) * ratio - 0.5).max(0.0);
            let low = (source as usize).min(from - 1);
            (low, (low + 1).min(from - 1), source - low as f32)
        })
        .collect();
    let mut out = vec![0.0f32; to * to];
    for (y, &(y0, y1, wy)) in taps.iter().enumerate() {
        let row0 = &field[y0 * from..(y0 + 1) * from];
        let row1 = &field[y1 * from..(y1 + 1) * from];
        for (value, &(x0, x1, wx)) in out[y * to..(y + 1) * to].iter_mut().zip(&taps) {
            let top = row0[x0] + (row0[x1] - row0[x0]) * wx;
            let bottom = row1[x0] + (row1[x1] - row1[x0]) * wx;
            *value = top + (bottom - top) * wy;
        }
    }
    out
}

fn goo(field: &mut [f32], side: usize, sigma: f32) {
    blur(field, side, side, sigma);
    let edge = (sigma * 1.2).max(1.0);
    for value in field.iter_mut() {
        *value = ((*value - 0.5) * edge + 0.5).clamp(0.0, 1.0);
    }
}

fn merge(into: &mut [f32], from: &[f32]) {
    for (a, b) in into.iter_mut().zip(from) {
        *a = a.max(*b);
    }
}

fn mask_at(canvas: &mut Canvas, mask: &Mask, (x, y): (f32, f32), ink: Rgb, alpha: f32) {
    if alpha <= 0.003 {
        return;
    }
    let left = (x - mask.width as f32 / 2.0).round() as i32;
    let top = (y - mask.height as f32 / 2.0).round() as i32;
    canvas.draw_mask(mask, left, top, ink, alpha.clamp(0.0, 1.0));
}

type DrawIcon<'a> = dyn FnMut(&mut Canvas, usize, (f32, f32), f32, f32) + 'a;
type DrawMark<'a> = dyn FnMut(&mut Canvas, usize, (f32, f32), f32, (Rgb, f32)) + 'a;
type DrawPin<'a> = dyn FnMut(&mut Canvas, (f32, f32), f32, f32) + 'a;

pub fn draw(
    frame: &Frame,
    style: &Style,
    icon: &mut DrawIcon<'_>,
    mark: &mut DrawMark<'_>,
    pin: &mut DrawPin<'_>,
) -> Canvas {
    let Frame {
        geometry,
        scale,
        closing,
        ..
    } = *frame;
    let side = (geometry.side() * scale).round().max(1.0) as usize;
    let centre = side as f32 / 2.0;
    let t = frame.t;
    let place = |(x, y): (f32, f32)| (centre + x * scale, centre + y * scale);

    let field_scale = scale.min(style.field_scale);
    let field_side = (geometry.side() * field_scale).round().max(1.0) as usize;
    let field_centre = field_side as f32 / 2.0;
    let place_field = |(x, y): (f32, f32)| {
        (
            field_centre + x * field_scale,
            field_centre + y * field_scale,
        )
    };

    let (mut solid, mut cast) = if t >= 1.0 {
        let mut body = Canvas::new(side, side);
        body.fill_polygon(
            &[circle(centre, centre, geometry.outer() * scale)],
            style.ink,
            1.0,
        );
        let mut disc = Canvas::new(field_side, field_side);
        disc.fill_polygon(
            &[circle(
                field_centre,
                field_centre,
                geometry.outer() * field_scale,
            )],
            style.ink,
            1.0,
        );
        (coverage(&body), coverage(&disc))
    } else {
        let core = core_radius(t, closing);
        let disc = |canvas: &mut Canvas, centre: f32, scale: f32| {
            if core > 0.05 {
                canvas.fill_polygon(&[circle(centre, centre, core * scale)], style.ink, 1.0);
            }
        };
        let mut sharp = Canvas::new(side, side);
        disc(&mut sharp, centre, scale);
        let mut cast = Canvas::new(field_side, field_side);
        disc(&mut cast, field_centre, field_scale);
        let mut soft: Option<Vec<f32>> = None;
        for index in 0..geometry.count {
            let q = sector_q(index, geometry.count, t, closing);
            let Some(petal) = petal(q, geometry, core) else {
                continue;
            };
            let bearing = geometry.mid(index);
            let (dx, dy) = (bearing.cos(), bearing.sin());
            let neck = petal.neck.map(|neck| {
                strand(
                    (dx * neck.from, dy * neck.from),
                    (dx * neck.to, dy * neck.to),
                    (neck.base, neck.pinch, neck.top),
                )
            });
            let wedge = wedge(bearing, petal.half, petal.inner, petal.outer);
            let shape = |canvas: &mut Canvas,
                         place: &dyn Fn((f32, f32)) -> (f32, f32),
                         scale: f32| {
                if let Some(neck) = &neck {
                    let points: Vec<(f32, f32)> = neck.iter().copied().map(place).collect();
                    canvas.fill_polygon(&[points], style.ink, 1.0);
                }
                let points: Vec<(f32, f32)> = wedge.iter().copied().map(place).collect();
                if petal.rounding > 0.05 {
                    canvas.stroke_polyline(&points, petal.rounding * scale, true, style.ink, 1.0);
                }
                canvas.fill_polygon(&[points], style.ink, 1.0);
            };
            if petal.blur > 0.25 {
                let mut layer = Canvas::new(field_side, field_side);
                disc(&mut layer, field_centre, field_scale);
                shape(&mut layer, &place_field, field_scale);
                let mut field = coverage(&layer);
                goo(&mut field, field_side, petal.blur * field_scale);
                soft = Some(match soft.take() {
                    Some(mut soft) => {
                        merge(&mut soft, &field);
                        soft
                    }
                    None => field,
                });
            } else {
                shape(&mut sharp, &place, scale);
                shape(&mut cast, &place_field, field_scale);
            }
        }
        let mut solid = coverage(&sharp);
        let mut cast = coverage(&cast);
        if let Some(soft) = soft {
            merge(&mut solid, &drawn_up(&soft, field_side, side));
            merge(&mut cast, &soft);
        }
        (solid, cast)
    };

    if frame.ring.open > 0.003 && !frame.ring.pinned.is_empty() {
        merge(
            &mut solid,
            &coverage(&ring_body(
                style,
                geometry,
                &frame.ring,
                side,
                centre,
                scale,
            )),
        );
        merge(
            &mut cast,
            &coverage(&ring_body(
                style,
                geometry,
                &frame.ring,
                field_side,
                field_centre,
                field_scale,
            )),
        );
    }
    blur(
        &mut cast,
        field_side,
        field_side,
        style.shadow_blur * field_scale,
    );
    let shadow = drawn_up(&cast, field_side, side);
    let drop = (style.shadow_drop * scale).round() as usize;
    let mut canvas = Canvas::new(side, side);
    for y in 0..side {
        for x in 0..side {
            let index = y * side + x;
            let under = if y >= drop {
                shadow[index - drop * side] * style.shadow_alpha
            } else {
                0.0
            };
            let alpha = solid[index] + under * (1.0 - solid[index]);
            canvas.pixels[index] = ((alpha * 255.0).round() as u32) << 24;
        }
    }

    let face = face_alpha(t, closing);
    for (index, tool) in frame.tools.iter().enumerate() {
        let lift = tool.lift.clamp(0.0, 1.0);
        if lift * face <= 0.003 {
            continue;
        }
        let points: Vec<(f32, f32)> = wedge(
            geometry.mid(index),
            geometry.sweep() / 2.0,
            CENTRE + style.lit_inset,
            geometry.outer(),
        )
        .into_iter()
        .map(place)
        .collect();
        canvas.fill_polygon(&[points], style.ink, style.lit_fill * lift * face);
    }

    let ring = ring_alpha(t, closing);
    if ring > 0.0 {
        let hairline = circle(centre, centre, CENTRE * scale);
        canvas.fill_polygon(
            std::slice::from_ref(&hairline),
            style.ink,
            style.centre_fill * ring,
        );
        canvas.stroke_polyline(
            &hairline,
            style.centre_rim_width * scale,
            true,
            style.ink,
            style.centre_rim * ring,
        );
    }

    for (index, tool) in frame.tools.iter().enumerate() {
        let arrived = arrive(sector_q(index, geometry.count, t, closing));
        let own = if tool.enabled { 1.0 } else { style.unavailable };
        let opacity = own * lerp(1.0, style.dulled, smooth(tool.dull)) * arrived;
        if opacity <= 0.003 {
            continue;
        }
        let mid = geometry.mid(index);
        let (ax, ay) = (mid.cos() * geometry.ring(), mid.sin() * geometry.ring());
        let lines = if tool.lift > 0.5 {
            tool.lifted
        } else {
            tool.names
        };
        let top = ay
            - if lines.len() > 1 {
                style.two_line_rise
            } else {
                0.0
            };
        let size = style.icon
            * scale
            * lerp(style.arrive_scale, 1.0, arrived)
            * lerp(1.0, style.lit_icon, tool.lift);
        icon(
            &mut canvas,
            index,
            place((ax, top - style.icon_rise)),
            size,
            opacity,
        );
        let ink = opacity * lerp(style.name_opacity, 1.0, tool.lift.clamp(0.0, 1.0));
        let line = style.name_line * lerp(1.0, style.lit_name, tool.lift);
        for (row, mask) in lines.iter().enumerate() {
            mask_at(
                &mut canvas,
                mask,
                place((ax, top + style.name_drop + row as f32 * line)),
                style.ink,
                ink,
            );
        }
    }

    let open = frame.ring.open.clamp(0.0, 1.0);
    if open > 0.003 {
        for (index, &pinned) in frame.ring.pinned.iter().enumerate() {
            let (at, radius) = ring_disc(style, geometry, &frame.ring, index);
            let lift = frame
                .ring
                .lift
                .get(index)
                .copied()
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let zoom = radius / (RING_SLOT / 2.0);
            let spot = place(at);
            let rim = circle(spot.0, spot.1, radius * scale);
            canvas.stroke_polyline(
                &rim,
                style.ring_rim_width * scale,
                true,
                style.ink,
                lerp(style.ring_rim.0, style.ring_rim.1, lift) * open,
            );
            mark(
                &mut canvas,
                index,
                spot,
                style.ring_icon * zoom * scale,
                (
                    style.ink,
                    lerp(style.ring_icon_ink.0, style.ring_icon_ink.1, lift) * open,
                ),
            );
            if pinned {
                let badge = place((
                    at.0 + style.ring_pin_at.0 * zoom,
                    at.1 + style.ring_pin_at.1 * zoom,
                ));
                pin(&mut canvas, badge, style.ring_pin_unit * zoom * scale, open);
            }
        }
    }

    if face > 0.0 {
        let fade = frame.centre_fade.clamp(0.0, 1.0);
        match (frame.lit, frame.centre) {
            (Some(_), Some(words)) => {
                let alpha = face * fade;
                mask_at(
                    &mut canvas,
                    &words.title,
                    place((0.0, style.title_y)),
                    style.ink,
                    alpha,
                );
                for (row, hint) in words.hints.iter().enumerate() {
                    let y = style.hint_y + style.hint_line * row as f32;
                    mask_at(
                        &mut canvas,
                        hint,
                        place((0.0, y)),
                        style.ink,
                        alpha * style.hint_opacity,
                    );
                }
            }
            _ => {
                let hovered = frame.centre_hovered;
                let cy = if hovered { -style.cross_rise } else { 0.0 };
                let reach = style.cross_size * 0.3;
                let alpha = face * if hovered { 1.0 } else { style.cross_opacity };
                for (from, to) in [
                    ((-reach, -reach), (reach, reach)),
                    ((reach, -reach), (-reach, reach)),
                ] {
                    let line = [place((from.0, cy + from.1)), place((to.0, cy + to.1))];
                    canvas.stroke_polyline(
                        &line,
                        style.cross_weight * scale,
                        false,
                        style.ink,
                        alpha,
                    );
                }
                if hovered && let Some(close) = frame.close {
                    mask_at(
                        &mut canvas,
                        close,
                        place((0.0, style.close_y)),
                        style.ink,
                        face * fade,
                    );
                }
            }
        }
    }
    canvas
}
