//! Radial tool wheel: segment and ring geometry, hit testing and the open and close shapes.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

pub const MARGIN: f32 = 18.0;
pub const CENTRE: f32 = 30.0;
pub const BAND_OFFSET: f32 = 4.0;
pub const RING_SLOT: f32 = 34.0;
pub const RING_GAP: f32 = 6.0;
pub const RING_STEP: f32 = 0.275;
pub const STAGGER: f32 = 0.025;
pub const CORE_SPAN: f32 = 0.28;
pub const RING_FROM: f32 = 0.6;
pub const RING_SPAN: f32 = 0.3;
pub const FACE_FROM: f32 = 0.9;
pub const FACE_SPAN: f32 = 0.1;
pub const SPLIT_END: f32 = 0.4;
pub const DRAW_FROM: f32 = 0.35;
pub const DRAW_SPAN: f32 = 0.5;
pub const NECK_FROM: f32 = 0.3;
pub const NECK_SPAN: f32 = 0.3;
pub const DRAWN_IN: f32 = 0.985;
pub const BLUR: f32 = 6.0;
pub const BLUR_RISE: f32 = 0.15;
pub const BLUR_FALL: f32 = 0.9;
pub const ARRIVE_SPAN: f32 = 0.3;
pub const SEAM: f32 = 0.015;
pub const PETAL_HALF_SWEEP: f32 = 0.33;
pub const PETAL_HALF_DEPTH: f32 = 34.0;
pub const PETAL_ROUNDING: f32 = 10.0;
pub const DROP_HALF_DEPTH: f32 = 4.0;
pub const DROP_HALF_WIDTH: f32 = 4.0;
pub const NECK_BASE: f32 = 16.0;
pub const NECK_PINCH: f32 = 8.0;
pub const NECK_ROOT: f32 = 3.0;
pub const NECK_TIP: f32 = 4.0;

#[derive(Clone, Copy)]
pub struct Geometry {
    pub count: usize,
    pub reach: f32,
}

impl Geometry {
    pub fn outer(self) -> f32 {
        79.5 + 6.0 * self.count.clamp(4, 8) as f32
    }

    pub fn side(self) -> f32 {
        2.0 * (self.outer() + self.reach) + 2.0 * MARGIN
    }

    pub fn sweep(self) -> f32 {
        TAU / self.count.max(1) as f32
    }

    pub fn start(self, index: usize) -> f32 {
        -FRAC_PI_2 - self.sweep() / 2.0 + index as f32 * self.sweep()
    }

    pub fn mid(self, index: usize) -> f32 {
        self.start(index) + self.sweep() / 2.0
    }

    pub fn ring(self) -> f32 {
        (CENTRE + self.outer()) / 2.0 + BAND_OFFSET
    }

    pub fn segment(self, x: f32, y: f32) -> Option<usize> {
        let distance = x.hypot(y);
        if self.count == 0 || distance < CENTRE || distance > self.outer() {
            return None;
        }
        let turn = (y.atan2(x) - self.start(0)).rem_euclid(TAU);
        Some(((turn / self.sweep()) as usize).min(self.count - 1))
    }

    pub fn is_centre(self, x: f32, y: f32) -> bool {
        x.hypot(y) < CENTRE
    }

    pub fn ring_centre(self, index: usize, count: usize, bearing: f32) -> (f32, f32) {
        let radius = self.outer() + RING_GAP + RING_SLOT / 2.0;
        let angle = bearing + (index as f32 - (count as f32 - 1.0) / 2.0) * RING_STEP;
        (angle.cos() * radius, angle.sin() * radius)
    }

    pub fn ring_slot(self, x: f32, y: f32, count: usize, bearing: f32) -> Option<usize> {
        (0..count).find(|&index| {
            let (sx, sy) = self.ring_centre(index, count, bearing);
            (x - sx).hypot(y - sy) <= RING_SLOT / 2.0 + 2.0
        })
    }

    pub fn in_ring_zone(self, x: f32, y: f32, count: usize, bearing: f32) -> bool {
        let distance = x.hypot(y);
        if distance <= self.outer() || distance > self.outer() + self.reach + 4.0 {
            return false;
        }
        let mut turn = (y.atan2(x) - bearing).rem_euclid(TAU);
        if turn > PI {
            turn -= TAU;
        }
        turn.abs() <= ((count as f32 - 1.0) / 2.0 + 1.0) * RING_STEP
    }
}

pub fn wedge(mid: f32, half: f32, inner: f32, outer: f32) -> Vec<(f32, f32)> {
    let low = inner.min(outer).max(0.5);
    let high = inner.max(outer).max(low + 0.5);
    let span = half.min(PI - 0.001);
    let mut points = Vec::new();
    let mut arc = |radius: f32, from: f32, to: f32| {
        let steps = ((to - from).abs() * radius / 2.0).ceil().clamp(2.0, 256.0) as usize;
        for step in 0..=steps {
            let angle = from + (to - from) * step as f32 / steps as f32;
            points.push((radius * angle.cos(), radius * angle.sin()));
        }
    };
    arc(high, mid - span, mid + span);
    arc(low, mid + span, mid - span);
    points
}

pub fn strand(
    a: (f32, f32),
    b: (f32, f32),
    (base, pinch, top): (f32, f32, f32),
) -> Vec<(f32, f32)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx.hypot(dy).max(0.001);
    let (px, py) = (-dy / length, dx / length);
    let side =
        |p: (f32, f32), half: f32, sign: f32| (p.0 + px * half * sign, p.1 + py * half * sign);
    let middle = (a.0 + dx / 2.0, a.1 + dy / 2.0);
    let mut points = Vec::new();
    let mut quad = |p0: (f32, f32), c: (f32, f32), p1: (f32, f32)| {
        const STEPS: usize = 10;
        for i in 0..=STEPS {
            let t = i as f32 / STEPS as f32;
            let m = 1.0 - t;
            points.push((
                m * m * p0.0 + 2.0 * m * t * c.0 + t * t * p1.0,
                m * m * p0.1 + 2.0 * m * t * c.1 + t * t * p1.1,
            ));
        }
    };
    quad(
        side(a, base / 2.0, 1.0),
        side(middle, pinch / 2.0, 1.0),
        side(b, top / 2.0, 1.0),
    );
    quad(
        side(b, top / 2.0, -1.0),
        side(middle, pinch / 2.0, -1.0),
        side(a, base / 2.0, -1.0),
    );
    points
}

pub fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub fn smooth(x: f32) -> f32 {
    let t = clamp01(x);
    t * t * (3.0 - 2.0 * t)
}

pub fn ease_in(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let (x1, y1, x2, y2) = (0.4f32, 0.0f32, 1.0f32, 1.0f32);
    let cx = 3.0 * x1;
    let bx = 3.0 * (x2 - x1) - cx;
    let ax = 1.0 - cx - bx;
    let cy = 3.0 * y1;
    let by = 3.0 * (y2 - y1) - cy;
    let ay = 1.0 - cy - by;
    let mut t = x;
    for _ in 0..8 {
        let error = ((ax * t + bx) * t + cx) * t - x;
        if error.abs() < 1e-5 {
            break;
        }
        let slope = (3.0 * ax * t + 2.0 * bx) * t + cx;
        if slope.abs() < 1e-6 {
            break;
        }
        t -= error / slope;
    }
    let t = clamp01(t);
    ((ay * t + by) * t + cy) * t
}

pub fn sector_q(index: usize, count: usize, t: f32, closing: bool) -> f32 {
    let order = index.min(count - index) as f32;
    let last = (count / 2) as f32;
    let clock = clamp01(t);
    if closing {
        let run = 1.0 - clock;
        let delay = STAGGER * (last - order);
        clamp01((run - delay) / (1.0 - delay))
    } else {
        let delay = STAGGER * order;
        1.0 - clamp01((clock - delay) / (1.0 - delay))
    }
}

pub fn core_radius(t: f32, closing: bool) -> f32 {
    let clock = clamp01(t);
    if closing {
        let run = 1.0 - clock;
        CENTRE * (1.0 - smooth((run - (1.0 - CORE_SPAN)) / CORE_SPAN))
    } else {
        CENTRE * smooth(clock / CORE_SPAN)
    }
}

pub fn arrive(q: f32) -> f32 {
    1.0 - smooth(q / ARRIVE_SPAN)
}

pub fn ring_alpha(t: f32, closing: bool) -> f32 {
    if closing {
        0.0
    } else {
        smooth((clamp01(t) - RING_FROM) / RING_SPAN)
    }
}

pub fn face_alpha(t: f32, closing: bool) -> f32 {
    if closing {
        0.0
    } else {
        smooth((clamp01(t) - FACE_FROM) / FACE_SPAN)
    }
}

#[derive(Clone, Copy)]
pub struct Neck {
    pub from: f32,
    pub to: f32,
    pub base: f32,
    pub pinch: f32,
    pub top: f32,
}

pub struct Petal {
    pub half: f32,
    pub inner: f32,
    pub outer: f32,
    pub rounding: f32,
    pub neck: Option<Neck>,
    pub blur: f32,
}

pub fn petal(q: f32, geometry: Geometry, core: f32) -> Option<Petal> {
    if q >= DRAWN_IN {
        return None;
    }
    let split = ease_in(clamp01(q / SPLIT_END));
    let draw = smooth((q - DRAW_FROM) / DRAW_SPAN);
    let band = geometry.outer() - CENTRE;
    let half = lerp(geometry.sweep() / 2.0 + SEAM, PETAL_HALF_SWEEP, split);
    let thick = lerp(band / 2.0, PETAL_HALF_DEPTH, split);
    let place = lerp((geometry.outer() + CENTRE) / 2.0, geometry.ring(), split);
    let rounding = PETAL_ROUNDING * split;
    let drawn = lerp(place, core - 2.0, ease_in(draw));
    let depth = lerp(thick, DROP_HALF_DEPTH, draw);
    let width = lerp(half, DROP_HALF_WIDTH / drawn.max(1.0), draw);
    let reach = smooth((q - NECK_FROM) / NECK_SPAN);
    let neck = (reach > 0.02 && draw < 0.95).then(|| {
        let from = core - NECK_ROOT;
        let tip = drawn - depth + NECK_TIP;
        Neck {
            from,
            to: from + (tip - from) * reach,
            base: NECK_BASE,
            pinch: NECK_PINCH,
            top: depth,
        }
    });
    Some(Petal {
        half: width.max(0.02),
        inner: drawn - depth + rounding / 2.0,
        outer: drawn + depth - rounding / 2.0,
        rounding,
        neck,
        blur: BLUR * smooth(q / BLUR_RISE) * (1.0 - smooth((q - BLUR_FALL) / (1.0 - BLUR_FALL))),
    })
}

/// A circle as a polygon.
pub fn circle(cx: f32, cy: f32, radius: f32) -> Vec<(f32, f32)> {
    (0..48)
        .map(|step| {
            let angle = step as f32 / 48.0 * std::f32::consts::TAU;
            (cx + radius * angle.cos(), cy + radius * angle.sin())
        })
        .collect()
}

/// What a built-in tool depends on; [`ToolNeed::of`] says which tool is which.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolNeed {
    /// A screen capture, taken through the capture keys' thread.
    Capture,
    /// The clipboard history.
    Clipboard,
    Launcher,
    /// The launcher's notes.
    Notes,
    Nothing,
}

impl ToolNeed {
    /// What the built-in tool `id` depends on.
    pub fn of(id: &str) -> Self {
        match id {
            "snip" | "screen" | "window" => Self::Capture,
            "clip" => Self::Clipboard,
            "launcher" => Self::Launcher,
            "notes" => Self::Notes,
            _ => Self::Nothing,
        }
    }
}

/// The tools a card lists out of `tools` (id and the host's own row): those switched `on` and
/// offered, each with whether its button can be pressed.
pub fn card_tools<T>(
    tools: impl IntoIterator<Item = (&'static str, T)>,
    on: impl Fn(&str) -> bool,
    switches: impl Fn(ToolNeed) -> ToolSwitches,
) -> Vec<(T, bool)> {
    tools
        .into_iter()
        .filter_map(|(id, row)| {
            let need = ToolNeed::of(id);
            let switches = switches(need);
            (on(id) && switches.listed(need)).then(|| (row, switches.pressable(need)))
        })
        .collect()
}

/// The host's switches that decide which tools are offered and which work.
#[derive(Clone, Copy, Debug, Default)]
pub struct ToolSwitches {
    /// The capture keys are on and their thread runs.
    pub capture: bool,
    /// Clipboard history is on.
    pub clipboard_history: bool,
    /// Some view of the history can open.
    pub clipboard_view: bool,
    pub launcher: bool,
    pub notes: bool,
}

impl ToolSwitches {
    /// Whether a tool is offered at all.
    pub fn listed(&self, need: ToolNeed) -> bool {
        match need {
            ToolNeed::Clipboard => self.clipboard_history,
            ToolNeed::Launcher => self.launcher,
            ToolNeed::Notes => self.launcher && self.notes,
            ToolNeed::Capture | ToolNeed::Nothing => true,
        }
    }

    /// Whether an offered tool can be used now.
    pub fn enabled(&self, need: ToolNeed) -> bool {
        match need {
            ToolNeed::Capture => self.capture,
            ToolNeed::Clipboard => self.clipboard_view,
            ToolNeed::Launcher | ToolNeed::Notes | ToolNeed::Nothing => true,
        }
    }

    /// Whether a tool's button on a card can be pressed: only the clipboard's is held back, since
    /// a capture asked for by a click does not need the capture keys.
    pub fn pressable(&self, need: ToolNeed) -> bool {
        need != ToolNeed::Clipboard || self.clipboard_view
    }

    /// Whether the wheel shows its clipboard ring, when the person wants one.
    pub fn ring_shown(&self, wanted: bool) -> bool {
        wanted && self.enabled(ToolNeed::Clipboard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOUR: Geometry = Geometry {
        count: 4,
        reach: 0.0,
    };

    #[test]
    fn a_card_lists_the_tools_on_and_offered_and_holds_back_only_the_clipboard() {
        let tools = ["snip", "lock", "clip", "notes"].map(|id| (id, id));
        let switches = |_| ToolSwitches {
            clipboard_history: true,
            ..ToolSwitches::default()
        };
        let listed = card_tools(tools, |id| id != "lock", switches);
        assert_eq!(listed, [("snip", true), ("clip", false)]);
        assert_eq!(ToolNeed::of("window"), ToolNeed::Capture);
        assert_eq!(ToolNeed::of("launcher"), ToolNeed::Launcher);
        assert_eq!(ToolNeed::of("lock"), ToolNeed::Nothing);
    }

    #[test]
    fn the_first_segment_is_centred_at_the_top() {
        assert_eq!(FOUR.segment(0.0, -FOUR.ring()), Some(0));
        assert_eq!(FOUR.segment(FOUR.ring(), 0.0), Some(1));
        assert_eq!(FOUR.segment(0.0, 0.0), None);
        assert!(FOUR.is_centre(0.0, 0.0));
        assert_eq!(FOUR.segment(0.0, -FOUR.outer() - 1.0), None);
    }

    #[test]
    fn a_petal_is_gone_once_drawn_in() {
        assert!(petal(DRAWN_IN, FOUR, CENTRE).is_none());
        assert!(petal(0.0, FOUR, CENTRE).is_some());
    }
}
