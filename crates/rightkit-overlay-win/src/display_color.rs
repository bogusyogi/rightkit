//! Colour management for layered windows: an ICC monitor profile turned into a pixel transform.

const SRGB_TO_XYZ_D50: [[f32; 3]; 3] = [
    [0.436_074_7, 0.385_064_9, 0.143_080_4],
    [0.222_504_5, 0.716_878_6, 0.060_616_9],
    [0.013_932_2, 0.097_104_5, 0.714_173_3],
];

const ENCODE_STEPS: usize = 4096;

/// Maps sRGB pixels to one monitor. Layered windows are not colour managed, so an overlay beside
/// managed content needs this to match it.
pub struct DisplayTransform {
    decode: [f32; 256],
    matrix: [[f32; 3]; 3],
    encode: [Vec<u8>; 3],
}

enum Curve {
    Srgb,
    Gamma(f32),
    Table(Vec<f32>),
    Parametric(u16, [f32; 7]),
}

impl Curve {
    fn eval(&self, x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        let y = match self {
            Curve::Srgb => srgb_decode(x),
            Curve::Gamma(g) => x.powf(*g),
            Curve::Table(t) => {
                let last = t.len().saturating_sub(1);
                if last == 0 {
                    return t.first().copied().unwrap_or(x).clamp(0.0, 1.0);
                }
                let pos = x * last as f32;
                let i = (pos.floor() as usize).min(last - 1);
                let k = pos - i as f32;
                t[i] + (t[i + 1] - t[i]) * k
            }
            Curve::Parametric(kind, params) => {
                let [g, a, b, c, d, e, f] = *params;
                let pow = |v: f32| v.max(0.0).powf(g);
                let on = a != 0.0 && x >= -b / a;
                match *kind {
                    0 => x.powf(g),
                    1 => {
                        if on {
                            pow(a * x + b)
                        } else {
                            0.0
                        }
                    }
                    2 => {
                        if on {
                            pow(a * x + b) + c
                        } else {
                            c
                        }
                    }
                    3 => {
                        if x >= d {
                            pow(a * x + b)
                        } else {
                            c * x
                        }
                    }
                    _ => {
                        if x >= d {
                            pow(a * x + b) + e
                        } else {
                            c * x + f
                        }
                    }
                }
            }
        };
        y.clamp(0.0, 1.0)
    }

    fn encode_table(&self) -> Vec<u8> {
        let last = (ENCODE_STEPS - 1) as f32;
        let forward: Vec<f32> = (0..ENCODE_STEPS)
            .map(|i| self.eval(i as f32 / last))
            .collect();
        (0..ENCODE_STEPS)
            .map(|j| {
                let y = j as f32 / last;
                let i = forward.partition_point(|v| *v < y).min(ENCODE_STEPS - 1);
                let x = if i == 0 {
                    0.0
                } else {
                    let (lo, hi) = (forward[i - 1], forward[i]);
                    let k = if hi > lo { (y - lo) / (hi - lo) } else { 0.0 };
                    (i as f32 - 1.0 + k) / last
                };
                (x * 255.0).round().clamp(0.0, 255.0) as u8
            })
            .collect()
    }
}

fn be_u32(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn be_u16(b: &[u8], at: usize) -> Option<u16> {
    let s = b.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([s[0], s[1]]))
}

fn s15(b: &[u8], at: usize) -> Option<f32> {
    Some(be_u32(b, at)? as i32 as f32 / 65536.0)
}

fn tag<'a>(profile: &'a [u8], sig: &[u8; 4]) -> Option<&'a [u8]> {
    let count = be_u32(profile, 128)? as usize;
    (0..count.min(256)).find_map(|i| {
        let entry = 132 + i * 12;
        if profile.get(entry..entry + 4)? != sig {
            return None;
        }
        let offset = be_u32(profile, entry + 4)? as usize;
        let size = be_u32(profile, entry + 8)? as usize;
        profile.get(offset..offset.checked_add(size)?)
    })
}

fn colorant(profile: &[u8], sig: &[u8; 4]) -> Option<[f32; 3]> {
    let t = tag(profile, sig)?;
    if t.get(0..4)? != b"XYZ " {
        return None;
    }
    Some([s15(t, 8)?, s15(t, 12)?, s15(t, 16)?])
}

fn curve(profile: &[u8], sig: &[u8; 4]) -> Option<Curve> {
    let t = tag(profile, sig)?;
    match t.get(0..4)? {
        b"curv" => match be_u32(t, 8)? {
            0 => Some(Curve::Gamma(1.0)),
            1 => Some(Curve::Gamma(f32::from(be_u16(t, 12)?) / 256.0)),
            n => (0..n as usize)
                .map(|i| Some(f32::from(be_u16(t, 12 + 2 * i)?) / 65535.0))
                .collect::<Option<Vec<f32>>>()
                .map(Curve::Table),
        },
        b"para" => {
            let kind = be_u16(t, 8)?;
            let count = match kind {
                0 => 1,
                1 => 3,
                2 => 4,
                3 => 5,
                4 => 7,
                _ => return None,
            };
            let mut p = [0.0f32; 7];
            for (i, slot) in p.iter_mut().enumerate().take(count) {
                *slot = s15(t, 12 + 4 * i)?;
            }
            Some(Curve::Parametric(kind, p))
        }
        _ => None,
    }
}

fn invert(m: [[f32; 3]; 3]) -> Option<[[f32; 3]; 3]> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-9 || !det.is_finite() {
        return None;
    }
    let k = 1.0 / det;
    Some([
        [
            (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * k,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * k,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * k,
        ],
        [
            (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * k,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * k,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * k,
        ],
        [
            (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * k,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * k,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * k,
        ],
    ])
}

fn multiply(a: [[f32; 3]; 3], b: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let mut out = [[0.0f32; 3]; 3];
    for (r, row) in out.iter_mut().enumerate() {
        for (c, cell) in row.iter_mut().enumerate() {
            *cell = (0..3).map(|k| a[r][k] * b[k][c]).sum();
        }
    }
    out
}

fn srgb_decode(v: f32) -> f32 {
    if v <= 0.040_45 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

impl DisplayTransform {
    /// Reads the ICC file at `path`. `None` when it cannot be read or [`Self::from_icc`] gives none.
    pub fn from_profile_file(path: &std::path::Path) -> Option<Self> {
        Self::from_icc(&std::fs::read(path).ok()?)
    }

    /// Parses an RGB matrix/TRC monitor profile. `None` for any other or a malformed profile, and
    /// when the profile would change no probe colour by more than one step, so a caller can skip the
    /// work. A profile with an `MHC2` tag is applied by Windows itself, so only its gamut is used.
    pub fn from_icc(profile: &[u8]) -> Option<Self> {
        if profile.get(12..16)? != b"mntr" || profile.get(16..20)? != b"RGB " {
            return None;
        }
        let (r, g, b) = (
            colorant(profile, b"rXYZ")?,
            colorant(profile, b"gXYZ")?,
            colorant(profile, b"bXYZ")?,
        );
        let display_to_xyz = [[r[0], g[0], b[0]], [r[1], g[1], b[1]], [r[2], g[2], b[2]]];
        let matrix = multiply(invert(display_to_xyz)?, SRGB_TO_XYZ_D50);
        let curves = if tag(profile, b"MHC2").is_some() {
            [Curve::Srgb, Curve::Srgb, Curve::Srgb]
        } else {
            [
                curve(profile, b"rTRC")?,
                curve(profile, b"gTRC")?,
                curve(profile, b"bTRC")?,
            ]
        };
        let mut decode = [0.0f32; 256];
        for (i, slot) in decode.iter_mut().enumerate() {
            *slot = srgb_decode(i as f32 / 255.0);
        }
        let transform = Self {
            decode,
            matrix,
            encode: curves.map(|c| c.encode_table()),
        };
        let probes = [
            0x00FF_0000u32,
            0x0000_FF00,
            0x0000_00FF,
            0x00FF_FFFF,
            0x0080_8080,
            0x00FF_5630,
            0x00F3_EEEA,
            0x0012_100F,
        ];
        let changes = probes.iter().any(|rgb| {
            let out = transform.rgb(*rgb);
            (0..3).any(|k| {
                let shift = 8 * k;
                (((rgb >> shift) & 0xFF) as i32 - ((out >> shift) & 0xFF) as i32).abs() > 1
            })
        });
        changes.then_some(transform)
    }

    /// Maps one `0xRRGGBB` colour.
    pub fn rgb(&self, rgb: u32) -> u32 {
        let lin = [
            self.decode[((rgb >> 16) & 0xFF) as usize],
            self.decode[((rgb >> 8) & 0xFF) as usize],
            self.decode[(rgb & 0xFF) as usize],
        ];
        let mut out = 0u32;
        for (k, row) in self.matrix.iter().enumerate() {
            let v = (row[0] * lin[0] + row[1] * lin[1] + row[2] * lin[2]).clamp(0.0, 1.0);
            let index = (v * (ENCODE_STEPS - 1) as f32).round() as usize;
            let byte = self.encode[k]
                .get(index.min(ENCODE_STEPS - 1))
                .copied()
                .unwrap_or(0);
            out |= u32::from(byte) << (16 - 8 * k);
        }
        out
    }

    /// Maps premultiplied `0xAARRGGBB` pixels in place. Alpha is unchanged.
    pub fn apply(&self, pixels: &mut [u32]) {
        let (mut last_in, mut last_out) = (0u32, 0u32);
        for px in pixels.iter_mut() {
            let v = *px;
            if v == last_in {
                *px = last_out;
                continue;
            }
            let a = v >> 24;
            let out = if a == 0 {
                v
            } else {
                let unpremultiply = |c: u32| ((c * 255 + a / 2) / a).min(255);
                let rgb = (unpremultiply((v >> 16) & 0xFF) << 16)
                    | (unpremultiply((v >> 8) & 0xFF) << 8)
                    | unpremultiply(v & 0xFF);
                let mapped = self.rgb(rgb);
                let premultiply = |c: u32| (c * a + 127) / 255;
                (a << 24)
                    | (premultiply((mapped >> 16) & 0xFF) << 16)
                    | (premultiply((mapped >> 8) & 0xFF) << 8)
                    | premultiply(mapped & 0xFF)
            };
            last_in = v;
            last_out = out;
            *px = out;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRGB: [[f32; 3]; 3] = SRGB_TO_XYZ_D50;
    const WIDE: [[f32; 3]; 3] = [
        [0.515_1, 0.292_0, 0.157_1],
        [0.241_2, 0.692_2, 0.066_6],
        [-0.001_1, 0.041_9, 0.784_1],
    ];

    fn fixed(v: f32) -> [u8; 4] {
        ((v * 65536.0).round() as i32).to_be_bytes()
    }

    fn profile(space: &[u8; 4], m: [[f32; 3]; 3], extra: Option<&[u8; 4]>) -> Vec<u8> {
        let mut tags: Vec<([u8; 4], Vec<u8>)> = Vec::new();
        for (c, sig) in [b"rXYZ", b"gXYZ", b"bXYZ"].into_iter().enumerate() {
            let mut t = b"XYZ \0\0\0\0".to_vec();
            for row in m {
                t.extend(fixed(row[c]));
            }
            tags.push((*sig, t));
        }
        for sig in [b"rTRC", b"gTRC", b"bTRC"] {
            let mut t = b"para\0\0\0\0\0\x03\0\0".to_vec();
            for v in [2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.040_45] {
                t.extend(fixed(v));
            }
            tags.push((*sig, t));
        }
        if let Some(sig) = extra {
            tags.push((*sig, vec![0; 8]));
        }
        let mut out = vec![0u8; 128];
        out[12..16].copy_from_slice(b"mntr");
        out[16..20].copy_from_slice(space);
        out.extend((tags.len() as u32).to_be_bytes());
        let mut at = 132 + tags.len() * 12;
        for (sig, t) in &tags {
            out.extend(sig);
            out.extend((at as u32).to_be_bytes());
            out.extend((t.len() as u32).to_be_bytes());
            at += t.len();
        }
        for (_, t) in tags {
            out.extend(t);
        }
        out
    }

    #[test]
    fn an_srgb_monitor_needs_no_transform() {
        assert!(DisplayTransform::from_icc(&profile(b"RGB ", SRGB, None)).is_none());
    }

    #[test]
    fn a_wide_gamut_monitor_softens_a_saturated_colour_and_keeps_white() {
        let t = DisplayTransform::from_icc(&profile(b"RGB ", WIDE, None)).expect("transform");
        let red = t.rgb(0x00FF_0000);
        assert!((red >> 16) < 0xFF && (red & 0xFF00) != 0, "{red:06X}");
        let white = t.rgb(0x00FF_FFFF);
        for shift in [0, 8, 16] {
            assert!(((white >> shift) & 0xFF) >= 0xFD, "{white:06X}");
        }
    }

    #[test]
    fn apply_leaves_alpha_and_transparent_pixels_alone() {
        let t =
            DisplayTransform::from_icc(&profile(b"RGB ", WIDE, Some(b"MHC2"))).expect("transform");
        let mut px = [0x0000_0000, 0xFFFF_0000, 0xFFFF_0000, 0x8080_0000];
        t.apply(&mut px);
        assert_eq!(px[0], 0);
        assert_eq!(px[1], 0xFF00_0000 | t.rgb(0x00FF_0000));
        assert_eq!(px[1], px[2]);
        assert_eq!(px[3] >> 24, 0x80);
    }

    #[test]
    fn a_profile_of_another_kind_or_cut_short_is_refused() {
        assert!(DisplayTransform::from_icc(&profile(b"CMYK", WIDE, None)).is_none());
        let whole = profile(b"RGB ", WIDE, None);
        for len in [0, 16, 131, 140, whole.len() - 1] {
            assert!(DisplayTransform::from_icc(&whole[..len]).is_none(), "{len}");
        }
    }
}
