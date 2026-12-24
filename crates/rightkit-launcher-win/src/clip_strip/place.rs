//! Where the strip and its preview go: their size on this monitor, hanging from the notch or
//! sitting at the bottom of the work area, always held inside it.

use super::{NotchSpot, StripState};
use rightkit_clipboard_history::strip::StripGeometry;
use rightkit_notch_ui::card::Tail;
use rightkit_notch_ui::layout::{self, Edge};
use rightkit_notch_ui::render;
use rightkit_win_ui::canvas::Canvas;

/// The least length, unscaled, the strip is given on a screen too small for its margins.
const LEAST_ROOM: f32 = 120.0;
/// How far the notch's own scale may make the strip smaller or larger.
const NOTCH_SCALE: (f32, f32) = (0.8, 1.25);

/// The application's unscaled sizes for the strip.
#[derive(Clone, Copy, Debug)]
pub struct StripMetrics {
    pub pad: f32,
    pub header: f32,
    pub header_gap: f32,
    pub footer: f32,
    /// The gap between cards.
    pub spacing: f32,
    /// The least room left at each end of the screen.
    pub edge_margin: f32,
    /// The shortest a strip along the top or bottom is.
    pub min_length: f32,
    /// How far above the bottom of the work area an unattached strip sits.
    pub bottom_gap: f32,
    /// The room past each end of a body hanging from the notch.
    pub slack: f32,
    /// How far a preview stands off the strip.
    pub preview_lead: f32,
}

/// The strip's size along the screen edge and across it.
struct Extent {
    length: f32,
    across: f32,
}

struct Scale {
    /// The monitor's.
    screen: f32,
    /// The monitor's times the notch's.
    strip: f32,
}

fn extent(
    metrics: &StripMetrics,
    scale: Scale,
    vertical: bool,
    card: f32,
    cards: usize,
    footer_shown: bool,
    screen_length: f32,
) -> Extent {
    let k = scale.strip;
    let footer = if footer_shown {
        metrics.footer * k
    } else {
        0.0
    };
    let (pad, header, gap, spacing) = (
        metrics.pad * k,
        metrics.header * k,
        metrics.header_gap * k,
        metrics.spacing * k,
    );
    let across = (if vertical {
        2.0 * pad + card
    } else {
        2.0 * pad + header + gap + card + footer
    })
    .round();
    let margin = (metrics.edge_margin * scale.screen).round();
    let available = (screen_length - 2.0 * margin).max(LEAST_ROOM * scale.screen);
    let n = cards as f32;
    let natural = 2.0 * pad + n * card + (n - 1.0).max(0.0) * spacing;
    let length = (if vertical {
        available
    } else {
        natural.max(metrics.min_length * k).min(available)
    })
    .round();
    Extent { length, across }
}

/// The first and last centre that keep `length` at least `margin` inside `span`.
fn centre_range((lo, hi): (f32, f32), margin: f32, length: f32) -> (f32, f32) {
    (lo + margin + length / 2.0, hi - margin - length / 2.0)
}

/// Where along the screen the strip is centred. One longer than its room is held by the far end.
fn strip_centre(wanted: f32, span: (f32, f32), margin: f32, length: f32) -> f32 {
    let (first, last) = centre_range(span, margin, length);
    wanted.max(first).min(last)
}

/// Where along the screen the preview is centred. One longer than its room is held by the near
/// end.
fn preview_centre(wanted: f32, span: (f32, f32), margin: f32, length: f32) -> f32 {
    let (first, last) = centre_range(span, margin, length);
    wanted.max(first).min(last.max(first))
}

/// Sets scale, card side, edge, size, pose and position for this monitor. `card_side` is the
/// unscaled side of a card of the state's size class.
pub fn place(
    state: &mut StripState,
    metrics: &StripMetrics,
    card_side: f32,
    spot: Option<NotchSpot>,
    work: (i32, i32, i32, i32),
    bottom: bool,
) {
    let dpi = state.dpi;
    let s = layout::scale(dpi);
    let attached = spot.filter(|_| !bottom);
    let notch_scale = attached
        .map_or(1.0, |spot| spot.scale)
        .clamp(NOTCH_SCALE.0, NOTCH_SCALE.1);
    let k = s * notch_scale;
    state.k = k;
    state.card_px = (card_side * k).round();
    let edge = attached.map(|spot| spot.edge);
    state.edge = edge;
    state.vertical = matches!(edge, Some(Edge::Left | Edge::Right));
    let margin = (metrics.edge_margin * s).round();
    let (wl, wt, wr, wb) = work;
    let Extent { length, across } = extent(
        metrics,
        Scale {
            screen: s,
            strip: k,
        },
        state.vertical,
        state.card_px,
        state.browse.cards.len(),
        state.footer_shown(),
        (if state.vertical { wb - wt } else { wr - wl }) as f32,
    );
    state.size = if state.vertical {
        (across.max(1.0) as usize, length.max(1.0) as usize)
    } else {
        (length.max(1.0) as usize, across.max(1.0) as usize)
    };
    let (lo, hi) = if state.vertical {
        (wt as f32, wb as f32)
    } else {
        (wl as f32, wr as f32)
    };
    let middle = match attached {
        Some(spot) if state.vertical => (spot.notch.1 + spot.notch.3) as f32 / 2.0,
        Some(spot) => (spot.notch.0 + spot.notch.2) as f32 / 2.0,
        None => (lo + hi) / 2.0,
    };
    let centre = strip_centre(middle, (lo, hi), margin, length);
    match attached {
        Some(spot) => {
            let slack = (metrics.slack * s).ceil() as i32;
            let pose = render::emerging_body(
                spot.edge,
                spot.notch,
                (centre, length, across),
                middle,
                slack,
                dpi,
            );
            let tail = Tail {
                edge: spot.edge,
                offset: 0,
            };
            let at = render::picture_origin(tail, &pose, state.size, dpi);
            state.pose = Some(pose);
            state.origin = at;
        }
        None => {
            state.pose = None;
            state.origin = (0, 0);
            let (w, h) = (state.size.0 as i32, state.size.1 as i32);
            state.place = (
                (centre - w as f32 / 2.0).round() as i32,
                wb - h - (metrics.bottom_gap * s).round() as i32,
            );
        }
    }
}

/// How the cards scroll in the strip as placed.
pub fn geometry(state: &StripState, metrics: &StripMetrics) -> StripGeometry {
    let k = state.k;
    let along = if state.vertical {
        state.size.1 as f32
    } else {
        state.size.0 as f32
    };
    let footer = if state.footer_shown() {
        metrics.footer * k
    } else {
        0.0
    };
    let room = if state.vertical {
        along - (metrics.pad * 2.0 + metrics.header + metrics.header_gap) * k - footer
    } else {
        along - 2.0 * metrics.pad * k
    };
    StripGeometry {
        count: state.browse.cards.len(),
        card: state.card_px,
        gap: metrics.spacing * k,
        room,
    }
}

/// The part of the strip its preview hangs from: the strip less `lead` on the side it grows to.
fn preview_anchor(
    edge: Edge,
    (x, y): (i32, i32),
    (width, height): (i32, i32),
    lead: i32,
) -> (i32, i32, i32, i32) {
    match edge {
        Edge::Top => (x, y, x + width, y + height - lead),
        Edge::Bottom => (x, y + lead, x + width, y + height),
        Edge::Left => (x, y, x + width - lead, y + height),
        Edge::Right => (x + lead, y, x + width, y + height),
    }
}

/// Where the preview window hangs beside the strip, for a picture of it.
pub fn preview_pose(
    state: &StripState,
    metrics: &StripMetrics,
    picture: &Canvas,
    work: (i32, i32, i32, i32),
) -> (render::Body, Edge) {
    let s = layout::scale(state.dpi);
    let (sx, sy) = state.screen_origin();
    let (sw, sh) = (state.size.0 as i32, state.size.1 as i32);
    let edge = state.edge.unwrap_or(Edge::Bottom);
    let lead = (metrics.preview_lead * s).round() as i32;
    let notch = preview_anchor(edge, (sx, sy), (sw, sh), lead);
    let vertical = matches!(edge, Edge::Left | Edge::Right);
    let (across, length) = if vertical {
        (picture.width as f32, picture.height as f32)
    } else {
        (picture.height as f32, picture.width as f32)
    };
    let middle = if vertical {
        sy as f32 + sh as f32 / 2.0
    } else {
        sx as f32 + sw as f32 / 2.0
    };
    let (wl, wt, wr, wb) = work;
    let span = if vertical {
        (wt as f32, wb as f32)
    } else {
        (wl as f32, wr as f32)
    };
    let margin = (metrics.edge_margin * s).round();
    let centre = preview_centre(middle, span, margin, length);
    let slack = (metrics.slack * s).ceil() as i32;
    let pose = render::emerging_body(
        edge,
        notch,
        (centre, length, across),
        middle,
        slack,
        state.dpi,
    );
    (pose, edge)
}

#[cfg(test)]
mod tests {
    use super::*;

    const METRICS: StripMetrics = StripMetrics {
        pad: 10.0,
        header: 30.0,
        header_gap: 5.0,
        footer: 20.0,
        spacing: 10.0,
        edge_margin: 24.0,
        min_length: 400.0,
        bottom_gap: 8.0,
        slack: 12.0,
        preview_lead: 4.0,
    };

    fn one() -> Scale {
        Scale {
            screen: 1.0,
            strip: 1.0,
        }
    }

    #[test]
    fn a_strip_is_as_long_as_its_cards_between_the_shortest_and_the_screen() {
        let long = |cards| extent(&METRICS, one(), false, 100.0, cards, false, 1000.0).length;
        assert_eq!(long(1), 400.0);
        assert_eq!(long(5), 560.0);
        assert_eq!(long(50), 952.0);
    }

    #[test]
    fn the_footer_adds_to_the_depth_of_a_level_strip_only() {
        let level = |footer| extent(&METRICS, one(), false, 100.0, 3, footer, 1000.0).across;
        assert_eq!((level(false), level(true)), (155.0, 175.0));
        let upright = extent(&METRICS, one(), true, 100.0, 3, true, 1000.0);
        assert_eq!((upright.across, upright.length), (120.0, 952.0));
    }

    #[test]
    fn a_centre_is_held_inside_the_work_area() {
        for held in [strip_centre, preview_centre] {
            let at = |wanted| held(wanted, (0.0, 1000.0), 24.0, 200.0);
            assert_eq!((at(500.0), at(0.0), at(990.0)), (500.0, 124.0, 876.0));
        }
    }

    #[test]
    fn what_is_longer_than_the_work_area_is_held_by_one_end() {
        assert_eq!(strip_centre(50.0, (0.0, 100.0), 10.0, 120.0), 30.0);
        assert_eq!(preview_centre(50.0, (0.0, 100.0), 10.0, 120.0), 70.0);
    }

    #[test]
    fn a_preview_hangs_clear_of_the_side_it_grows_to() {
        let anchor = |edge| preview_anchor(edge, (10, 20), (100, 50), 4);
        assert_eq!(anchor(Edge::Top), (10, 20, 110, 66));
        assert_eq!(anchor(Edge::Bottom), (10, 24, 110, 70));
        assert_eq!(anchor(Edge::Left), (10, 20, 106, 70));
        assert_eq!(anchor(Edge::Right), (14, 20, 110, 70));
    }
}
