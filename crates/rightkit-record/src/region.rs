//! Screen region arithmetic and still downscaling for a capture picker.

#[cfg(windows)]
use windows::Win32::Foundation::RECT;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RectI {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

impl RectI {
    #[cfg(windows)]
    pub fn from_rect(rect: RECT) -> Self {
        Self {
            l: rect.left,
            t: rect.top,
            r: rect.right,
            b: rect.bottom,
        }
    }
    pub fn between(a: (i32, i32), b: (i32, i32)) -> Self {
        Self {
            l: a.0.min(b.0),
            t: a.1.min(b.1),
            r: a.0.max(b.0),
            b: a.1.max(b.1),
        }
    }
    pub fn w(self) -> i32 {
        self.r - self.l
    }
    pub fn h(self) -> i32 {
        self.b - self.t
    }
    pub fn shifted(self, dx: i32, dy: i32) -> Self {
        Self {
            l: self.l + dx,
            t: self.t + dy,
            r: self.r + dx,
            b: self.b + dy,
        }
    }
    pub fn inflate(self, n: i32) -> Self {
        Self {
            l: self.l - n,
            t: self.t - n,
            r: self.r + n,
            b: self.b + n,
        }
    }
    pub fn contains(self, x: i32, y: i32) -> bool {
        (self.l..self.r).contains(&x) && (self.t..self.b).contains(&y)
    }
    pub fn intersect(self, other: Self) -> Option<Self> {
        let out = Self {
            l: self.l.max(other.l),
            t: self.t.max(other.t),
            r: self.r.min(other.r),
            b: self.b.min(other.b),
        };
        (out.w() > 0 && out.h() > 0).then_some(out)
    }
}

/// Box-samples `source` (pixels, width, height) into the `target` (x, y, width, height) area of
/// `out`, a `0xAARRGGBB` buffer `out_width` wide. The written pixels are opaque.
pub fn scale_into(
    out: &mut [u32],
    out_width: usize,
    source: (&[u32], usize, usize),
    target: (usize, usize, usize, usize),
) {
    let (pixels, source_w, source_h) = source;
    let (x0, y0, target_w, target_h) = target;
    const SAMPLES: usize = 3;
    for y in 0..target_h {
        for x in 0..target_w {
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let fx = (x as f32 + (sx as f32 + 0.5) / SAMPLES as f32) * source_w as f32
                        / target_w as f32;
                    let fy = (y as f32 + (sy as f32 + 0.5) / SAMPLES as f32) * source_h as f32
                        / target_h as f32;
                    let px = pixels[(fy as usize).min(source_h - 1) * source_w
                        + (fx as usize).min(source_w - 1)];
                    r += (px >> 16) & 0xFF;
                    g += (px >> 8) & 0xFF;
                    b += px & 0xFF;
                }
            }
            let n = (SAMPLES * SAMPLES) as u32;
            out[(y0 + y) * out_width + x0 + x] =
                0xFF00_0000 | ((r / n) << 16) | ((g / n) << 8) | (b / n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_in_any_direction_gives_the_same_region() {
        let rect = RectI::between((10, 2), (4, 8));
        assert_eq!((rect.l, rect.t, rect.w(), rect.h()), (4, 2, 6, 6));
        assert!(rect.contains(4, 2) && !rect.contains(10, 8));
    }

    #[test]
    fn regions_that_only_touch_do_not_intersect() {
        let a = RectI::between((0, 0), (5, 5));
        assert!(a.intersect(a.shifted(5, 0)).is_none());
        assert_eq!(a.intersect(a.inflate(1)).map(RectI::w), Some(5));
    }

    #[test]
    fn scaling_averages_into_the_target_area_only() {
        let mut out = [0u32; 2];
        scale_into(&mut out, 2, (&[0x0010_2030; 4], 2, 2), (1, 0, 1, 1));
        assert_eq!(out, [0, 0xFF10_2030]);
    }
}
