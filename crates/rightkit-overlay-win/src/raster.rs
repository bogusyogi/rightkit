//! A small straight-alpha float raster for artwork drawn once and cached: CSS-style gradients, a
//! cover-fitted image, a frosted backdrop, a blurred glow and rounded corners. Everything composites
//! source-over; [`Img::to_rgba8`] gives the bytes [`crate::PaintCtx::blit_rgba`] takes.

/// A straight-alpha RGBA image with `0.0..=1.0` channels, row by row from the top left.
#[derive(Clone, Debug, PartialEq)]
pub struct Img {
    pub w: usize,
    pub h: usize,
    /// `w * h` pixels.
    pub px: Vec<[f32; 4]>,
}

/// One gradient stop at `at` (`0.0..=1.0`), with a straight-alpha colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    pub at: f32,
    pub rgba: [f32; 4],
}

/// A [`Stop`] from 8-bit channels and a float alpha.
pub const fn stop(at: f32, r: u8, g: u8, b: u8, a: f32) -> Stop {
    Stop {
        at,
        rgba: [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a],
    }
}

impl Img {
    /// A transparent image.
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            px: vec![[0.0; 4]; w * h],
        }
    }

    fn over(&mut self, i: usize, src: [f32; 4]) {
        let d = self.px[i];
        let a = src[3] + d[3] * (1.0 - src[3]);
        if a <= 0.0 {
            self.px[i] = [0.0; 4];
            return;
        }
        let mix = |s: f32, dc: f32| (s * src[3] + dc * d[3] * (1.0 - src[3])) / a;
        self.px[i] = [mix(src[0], d[0]), mix(src[1], d[1]), mix(src[2], d[2]), a];
    }

    /// CSS `linear-gradient` over the whole image: 0 degrees points up, 90 right.
    pub fn linear_gradient(&mut self, angle_deg: f32, stops: &[Stop]) {
        let a = angle_deg.to_radians();
        let (dx, dy) = (a.sin(), -a.cos());
        let (w, h) = (self.w as f32, self.h as f32);
        let half = (w * dx.abs() + h * dy.abs()) / 2.0;
        for y in 0..self.h {
            for x in 0..self.w {
                let px = x as f32 + 0.5 - w / 2.0;
                let py = y as f32 + 0.5 - h / 2.0;
                let t = if half > 0.0 {
                    ((px * dx + py * dy) / half + 1.0) / 2.0
                } else {
                    0.0
                };
                let c = sample(stops, t);
                let i = y * self.w + x;
                self.over(i, c);
            }
        }
    }

    /// CSS `radial-gradient` ellipse with radii `rx`, `ry` centred on (`cx`, `cy`), in pixels.
    pub fn radial_gradient(&mut self, rx: f32, ry: f32, cx: f32, cy: f32, stops: &[Stop]) {
        if rx <= 0.0 || ry <= 0.0 {
            return;
        }
        for y in 0..self.h {
            for x in 0..self.w {
                let nx = (x as f32 + 0.5 - cx) / rx;
                let ny = (y as f32 + 0.5 - cy) / ry;
                let c = sample(stops, (nx * nx + ny * ny).sqrt());
                if c[3] > 0.0 {
                    let i = y * self.w + x;
                    self.over(i, c);
                }
            }
        }
    }

    /// An `sw` by `sh` RGBA8 image scaled to cover this one and centred (CSS `cover`). Draws nothing
    /// when `src` is shorter than its size says.
    pub fn cover(&mut self, src: &[u8], sw: usize, sh: usize) {
        if sw == 0 || sh == 0 || src.len() < sw * sh * 4 || self.w == 0 || self.h == 0 {
            return;
        }
        let k = (self.w as f32 / sw as f32).max(self.h as f32 / sh as f32);
        let (vw, vh) = (self.w as f32 / k, self.h as f32 / k);
        let (ox, oy) = ((sw as f32 - vw) / 2.0, (sh as f32 - vh) / 2.0);
        for y in 0..self.h {
            for x in 0..self.w {
                let fx = (ox + (x as f32 + 0.5) / k - 0.5).clamp(0.0, (sw - 1) as f32);
                let fy = (oy + (y as f32 + 0.5) / k - 0.5).clamp(0.0, (sh - 1) as f32);
                let c = bilinear(src, sw, sh, fx, fy);
                let i = y * self.w + x;
                self.over(i, c);
            }
        }
    }

    /// A rectangle with antialiased edges.
    pub fn fill_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, rgba: [f32; 4]) {
        let xs = x0.max(0.0).floor() as usize;
        let ys = y0.max(0.0).floor() as usize;
        let xe = (x1.min(self.w as f32).ceil() as usize).min(self.w);
        let ye = (y1.min(self.h as f32).ceil() as usize).min(self.h);
        for y in ys..ye {
            let cov_y = coverage(y as f32, y0, y1);
            for x in xs..xe {
                let cov = cov_y * coverage(x as f32, x0, x1);
                if cov > 0.0 {
                    let i = y * self.w + x;
                    self.over(i, [rgba[0], rgba[1], rgba[2], rgba[3] * cov]);
                }
            }
        }
    }

    /// Replaces rows `y0..y1` with the blurred, saturated and dimmed image (CSS `backdrop-filter`).
    pub fn backdrop(&mut self, y0: usize, y1: usize, sigma: f32, saturate: f32, brightness: f32) {
        let blurred = blur(self, sigma);
        for y in y0.min(self.h)..y1.min(self.h) {
            for x in 0..self.w {
                let i = y * self.w + x;
                let [r, g, b, a] = blurred.px[i];
                let (r, g, b) = saturate_rgb(r, g, b, saturate);
                self.px[i] = [
                    (r * brightness).clamp(0.0, 1.0),
                    (g * brightness).clamp(0.0, 1.0),
                    (b * brightness).clamp(0.0, 1.0),
                    a,
                ];
            }
        }
    }

    /// An antialiased disc.
    pub fn disc(&mut self, cx: f32, cy: f32, r: f32, rgba: [f32; 4]) {
        for y in 0..self.h {
            for x in 0..self.w {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                let cov = (r - d + 0.5).clamp(0.0, 1.0);
                if cov > 0.0 && rgba[3] > 0.0 {
                    let i = y * self.w + x;
                    self.over(i, [rgba[0], rgba[1], rgba[2], rgba[3] * cov]);
                }
            }
        }
    }

    /// Clears the corners outside radius `r`, antialiased.
    pub fn round_corners(&mut self, r: f32) {
        let (w, h) = (self.w as f32, self.h as f32);
        for y in 0..self.h {
            for x in 0..self.w {
                let qx = (x as f32 + 0.5 - w / 2.0).abs() - (w / 2.0 - r);
                let qy = (y as f32 + 0.5 - h / 2.0).abs() - (h / 2.0 - r);
                if qx > 0.0 && qy > 0.0 {
                    let d = (qx * qx + qy * qy).sqrt() - r;
                    self.px[y * self.w + x][3] *= (0.5 - d).clamp(0.0, 1.0);
                }
            }
        }
    }

    /// Multiplies every alpha by `k`.
    pub fn fade(&mut self, k: f32) {
        for p in &mut self.px {
            p[3] *= k;
        }
    }

    /// Straight-alpha RGBA8 bytes.
    pub fn to_rgba8(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.px.len() * 4);
        for p in &self.px {
            for c in p {
                out.push((c.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }
        out
    }
}

fn coverage(p: f32, lo: f32, hi: f32) -> f32 {
    ((p + 1.0).min(hi) - p.max(lo)).clamp(0.0, 1.0)
}

fn sample(stops: &[Stop], t: f32) -> [f32; 4] {
    let Some(first) = stops.first() else {
        return [0.0; 4];
    };
    if t <= first.at {
        return first.rgba;
    }
    for pair in stops.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if t <= b.at {
            let k = if b.at > a.at {
                (t - a.at) / (b.at - a.at)
            } else {
                1.0
            };
            let alpha = a.rgba[3] + (b.rgba[3] - a.rgba[3]) * k;
            let channel = |ca: f32, cb: f32| {
                let pa = ca * a.rgba[3];
                let pb = cb * b.rgba[3];
                let p = pa + (pb - pa) * k;
                if alpha > 0.0 {
                    p / alpha
                } else {
                    0.0
                }
            };
            return [
                channel(a.rgba[0], b.rgba[0]),
                channel(a.rgba[1], b.rgba[1]),
                channel(a.rgba[2], b.rgba[2]),
                alpha,
            ];
        }
    }
    stops.last().map_or([0.0; 4], |s| s.rgba)
}

fn bilinear(src: &[u8], w: usize, h: usize, fx: f32, fy: f32) -> [f32; 4] {
    let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let at = |x: usize, y: usize| {
        let i = (y * w + x) * 4;
        [
            f32::from(src[i]) / 255.0,
            f32::from(src[i + 1]) / 255.0,
            f32::from(src[i + 2]) / 255.0,
            f32::from(src[i + 3]) / 255.0,
        ]
    };
    let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    let lerp = |k: usize| {
        let top = a[k] + (b[k] - a[k]) * tx;
        let bottom = c[k] + (d[k] - c[k]) * tx;
        top + (bottom - top) * ty
    };
    [lerp(0), lerp(1), lerp(2), lerp(3)]
}

fn saturate_rgb(r: f32, g: f32, b: f32, s: f32) -> (f32, f32, f32) {
    (
        ((0.213 + 0.787 * s) * r + (0.715 - 0.715 * s) * g + (0.072 - 0.072 * s) * b)
            .clamp(0.0, 1.0),
        ((0.213 - 0.213 * s) * r + (0.715 + 0.285 * s) * g + (0.072 - 0.072 * s) * b)
            .clamp(0.0, 1.0),
        ((0.213 - 0.213 * s) * r + (0.715 - 0.715 * s) * g + (0.072 + 0.928 * s) * b)
            .clamp(0.0, 1.0),
    )
}

/// A CSS-style Gaussian blur approximated by three box passes, on premultiplied colour.
pub fn blur(img: &Img, sigma: f32) -> Img {
    let mut pre: Vec<[f32; 4]> = img
        .px
        .iter()
        .map(|p| [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]])
        .collect();
    if sigma > 0.0 {
        let d = (sigma * 3.0 * (2.0 * std::f32::consts::PI).sqrt() / 4.0 + 0.5).floor() as usize;
        let d = d.max(1);
        for _ in 0..3 {
            pre = box_pass(&pre, img.w, img.h, d, true);
            pre = box_pass(&pre, img.w, img.h, d, false);
        }
    }
    let px = pre
        .into_iter()
        .map(|p| {
            if p[3] > 0.0 {
                [p[0] / p[3], p[1] / p[3], p[2] / p[3], p[3]]
            } else {
                [0.0; 4]
            }
        })
        .collect();
    Img {
        w: img.w,
        h: img.h,
        px,
    }
}

fn box_pass(src: &[[f32; 4]], w: usize, h: usize, d: usize, horizontal: bool) -> Vec<[f32; 4]> {
    let mut out = vec![[0.0f32; 4]; src.len()];
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let idx = |line: usize, k: usize| {
        if horizontal {
            line * w + k
        } else {
            k * w + line
        }
    };
    if lines == 0 || len == 0 {
        return out;
    }
    let left = d / 2;
    let right = d - 1 - left;
    for line in 0..lines {
        let mut acc = [0.0f32; 4];
        let clamp = |k: isize| k.clamp(0, len as isize - 1) as usize;
        for k in -(left as isize)..=(right as isize) {
            let p = src[idx(line, clamp(k))];
            for (sum, v) in acc.iter_mut().zip(p) {
                *sum += v;
            }
        }
        for k in 0..len {
            let o = idx(line, k);
            for (dst, sum) in out[o].iter_mut().zip(acc) {
                *dst = sum / d as f32;
            }
            let add = src[idx(line, clamp(k as isize + right as isize + 1))];
            let sub = src[idx(line, clamp(k as isize - left as isize))];
            for ((sum, a), s) in acc.iter_mut().zip(add).zip(sub) {
                *sum += a - s;
            }
        }
    }
    out
}

/// A blurred `w` by `h` rounded rectangle, with the padding added on each side for the blur.
pub fn glow(w: f32, h: f32, r: f32, sigma: f32, rgba: [f32; 4]) -> (Img, f32) {
    let pad = (sigma * 3.0).ceil();
    let iw = (w + pad * 2.0).ceil() as usize;
    let ih = (h + pad * 2.0).ceil() as usize;
    let mut img = Img::new(iw.max(1), ih.max(1));
    let r = r.min(w / 2.0).min(h / 2.0);
    for y in 0..img.h {
        for x in 0..img.w {
            let px = x as f32 + 0.5 - pad;
            let py = y as f32 + 0.5 - pad;
            let qx = (px - w / 2.0).abs() - (w / 2.0 - r);
            let qy = (py - h / 2.0).abs() - (h / 2.0 - r);
            let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
            let dist = outside + qx.max(qy).min(0.0) - r;
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                img.px[y * img.w + x] = [rgba[0], rgba[1], rgba[2], rgba[3] * cov];
            }
        }
    }
    (blur(&img, sigma), pad)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

    #[test]
    fn a_vertical_gradient_runs_from_the_first_stop_at_the_top_to_the_last_at_the_bottom() {
        let mut img = Img::new(1, 101);
        img.linear_gradient(
            180.0,
            &[stop(0.0, 0, 0, 0, 1.0), stop(1.0, 255, 255, 255, 1.0)],
        );
        assert!(img.px[0][0] < 0.01 && img.px[100][0] > 0.99);
        assert!((img.px[50][0] - 0.5).abs() < 0.01);
    }

    #[test]
    fn a_gradient_to_transparent_keeps_the_colour_of_the_opaque_stop() {
        let c = sample(&[stop(0.0, 255, 0, 0, 1.0), stop(1.0, 0, 0, 0, 0.0)], 0.5);
        assert_eq!(c, [1.0, 0.0, 0.0, 0.5]);
    }

    #[test]
    fn cover_ignores_a_buffer_shorter_than_its_size() {
        let mut img = Img::new(4, 4);
        img.cover(&[255; 12], 2, 2);
        assert_eq!(img, Img::new(4, 4));
        img.cover(&[255; 16], 2, 2);
        assert!(img.px.iter().all(|p| *p == [1.0; 4]));
    }

    #[test]
    fn a_blur_keeps_a_flat_image_and_accepts_an_empty_one() {
        let mut img = Img::new(9, 5);
        img.fill_rect(0.0, 0.0, 9.0, 5.0, RED);
        let out = blur(&img, 2.0);
        assert!(out
            .px
            .iter()
            .all(|p| (p[0] - 1.0).abs() < 1e-4 && (p[3] - 1.0).abs() < 1e-4));
        assert!(blur(&Img::new(0, 5), 2.0).px.is_empty());
    }

    #[test]
    fn a_glow_is_strongest_in_the_middle_and_gone_at_its_padded_edge() {
        let (img, pad) = glow(20.0, 10.0, 5.0, 3.0, RED);
        assert_eq!((pad, img.w, img.h), (9.0, 38, 28));
        let middle = img.px[14 * img.w + 19][3];
        assert!(middle > 0.5 && img.px[0][3] < 0.01);
    }

    #[test]
    fn rounding_clears_the_corners_only() {
        let mut img = Img::new(20, 20);
        img.fill_rect(0.0, 0.0, 20.0, 20.0, RED);
        img.round_corners(8.0);
        assert_eq!(img.px[0][3], 0.0);
        assert_eq!((img.px[10][3], img.px[10 * 20 + 10][3]), (1.0, 1.0));
    }

    #[test]
    fn a_disc_covers_its_centre_and_not_beyond_its_radius() {
        let mut img = Img::new(11, 11);
        img.disc(5.5, 5.5, 3.0, RED);
        assert_eq!((img.px[5 * 11 + 5][3], img.px[5 * 11][3]), (1.0, 0.0));
        img.fade(0.5);
        assert_eq!(img.px[5 * 11 + 5][3], 0.5);
    }
}
