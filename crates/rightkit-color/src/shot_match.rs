//! Shot matching: make clip B look like reference clip A.
//!
//! The old CutRight algorithm (`ShotMatchTarget`: a target mean luma and saturation scale
//! applied with `eq`) is kept as [`ShotMatch::LumaSaturation`]. The new default is a per-channel
//! mean/std transfer on the gamma-encoded SDR signal: `out = in * gain + offset` with
//! `gain = std_A / std_B`, `offset = mean_A - gain * mean_B`, both clamped and scaled by a
//! `strength` in 0..=1, rendered as `lutrgb` so no frame buffer logic lives in Rust.

use serde::{Deserialize, Serialize};

use crate::{clamp_or, sample::FrameStats};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShotMatchLimits {
    pub min_gain: f64,
    pub max_gain: f64,
    pub max_offset: f64,
    pub strength: f64,
}

impl Default for ShotMatchLimits {
    fn default() -> Self {
        ShotMatchLimits {
            min_gain: 0.75,
            max_gain: 1.33,
            max_offset: 0.12,
            strength: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ShotMatch {
    /// Per-channel affine transform on 0..1 gamma-encoded RGB.
    ChannelTransfer { gain: [f64; 3], offset: [f64; 3] },
    /// Legacy target: mean luma (0..1) and a saturation multiplier (old `ShotMatchTarget`).
    LumaSaturation {
        mean_luma: f64,
        saturation_scale: f64,
    },
}

impl ShotMatch {
    fn bounded(&self) -> ShotMatch {
        match *self {
            ShotMatch::ChannelTransfer { gain, offset } => {
                let l = ShotMatchLimits::default();
                let mut g = [1.0; 3];
                let mut o = [0.0; 3];
                for i in 0..3 {
                    g[i] = clamp_or(gain[i], l.min_gain, l.max_gain, 1.0);
                    o[i] = clamp_or(offset[i], -l.max_offset, l.max_offset, 0.0);
                }
                ShotMatch::ChannelTransfer { gain: g, offset: o }
            }
            ShotMatch::LumaSaturation {
                mean_luma,
                saturation_scale,
            } => ShotMatch::LumaSaturation {
                mean_luma: clamp_or(mean_luma, 0.0, 1.0, 0.5),
                saturation_scale: clamp_or(saturation_scale, 0.0, 3.0, 1.0),
            },
        }
    }

    pub fn is_identity(&self) -> bool {
        match self.bounded() {
            ShotMatch::ChannelTransfer { gain, offset } => {
                gain.iter().all(|g| (g - 1.0).abs() < 1e-3) && offset.iter().all(|o| o.abs() < 1e-3)
            }
            ShotMatch::LumaSaturation {
                mean_luma,
                saturation_scale,
            } => (mean_luma - 0.5).abs() < 1e-4 && (saturation_scale - 1.0).abs() < 1e-4,
        }
    }

    /// Filter fragment, or `None` when the transform is the identity.
    pub fn filter(&self) -> Option<String> {
        if self.is_identity() {
            return None;
        }
        Some(match self.bounded() {
            ShotMatch::ChannelTransfer { gain, offset } => {
                let ch = |i: usize| {
                    format!(
                        "clip(val*{:.5}+({:.5})*maxval,0,maxval)",
                        gain[i], offset[i]
                    )
                };
                format!("lutrgb=r='{}':g='{}':b='{}'", ch(0), ch(1), ch(2))
            }
            // Brightness offset on luma and a saturation scale on chroma about mid-grey,
            // with `lutyuv`: the same arithmetic as the GPL-only `eq` filter this replaced.
            ShotMatch::LumaSaturation {
                mean_luma,
                saturation_scale,
            } => {
                let chroma =
                    format!("clip((val-maxval/2)*{saturation_scale:.4}+maxval/2,0,maxval)");
                format!(
                    "lutyuv=y='clip(val+({:.4})*maxval,0,maxval)':u='{chroma}':v='{chroma}'",
                    (mean_luma - 0.5).clamp(-0.5, 0.5),
                )
            }
        })
    }
}

/// Transform that makes `clip` statistically resemble `reference` (both measured on the same
/// SDR space, see [`crate::sample_stats`]). The limits only narrow the default range (gain 0.75 to
/// 1.33, offset +-0.12), which is the range `filter()` renders, so the value and its filter agree.
pub fn match_clip_to_reference(
    reference: &FrameStats,
    clip: &FrameStats,
    limits: &ShotMatchLimits,
) -> ShotMatch {
    let d = ShotMatchLimits::default();
    let strength = clamp_or(limits.strength, 0.0, 1.0, 1.0);
    let lo = clamp_or(limits.min_gain, d.min_gain, 1.0, d.min_gain);
    let hi = clamp_or(limits.max_gain, 1.0, d.max_gain, d.max_gain);
    let max_off = clamp_or(limits.max_offset, 0.0, d.max_offset, d.max_offset);
    let a = [reference.r, reference.g, reference.b];
    let b = [clip.r, clip.g, clip.b];
    let mut gain = [1.0; 3];
    let mut offset = [0.0; 3];
    if reference.pixels > 0 && clip.pixels > 0 {
        for i in 0..3 {
            let g = if b[i].std > 1e-3 {
                (a[i].std / b[i].std).clamp(lo, hi)
            } else {
                1.0
            };
            let o = (a[i].mean - g * b[i].mean).clamp(-max_off, max_off);
            gain[i] = 1.0 + (g - 1.0) * strength;
            offset[i] = o * strength;
        }
    }
    ShotMatch::ChannelTransfer { gain, offset }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::stats_from_rgb24;

    fn two_tone(lo: u8, hi: u8) -> FrameStats {
        let mut d = [lo, lo, lo].repeat(50);
        d.extend([hi, hi, hi].repeat(50));
        stats_from_rgb24(&d)
    }

    #[test]
    fn identical_clips_need_no_filter() {
        let s = two_tone(60, 180);
        let m = match_clip_to_reference(&s, &s, &ShotMatchLimits::default());
        assert!(m.is_identity() && m.filter().is_none());
    }

    #[test]
    fn darker_clip_gets_lifted_and_is_bounded() {
        let a = two_tone(80, 200);
        let b = two_tone(60, 160);
        let m = match_clip_to_reference(&a, &b, &ShotMatchLimits::default());
        let ShotMatch::ChannelTransfer { gain, offset } = m else {
            panic!()
        };
        assert!(
            gain[0] > 1.0 && gain[0] <= 1.33 && offset[0].abs() <= 0.12,
            "{gain:?} {offset:?}"
        );
        // Applying the transform to B's mean lands closer to A's mean than before.
        let (ma, mb) = (a.r.mean, b.r.mean);
        let mapped = b.r.mean * gain[0] + offset[0];
        assert!((mapped - ma).abs() < (mb - ma).abs());
        assert!(m.filter().unwrap().starts_with("lutrgb=r='clip(val*"));
    }

    #[test]
    fn wider_limits_cannot_make_the_value_differ_from_the_filter() {
        let a = two_tone(80, 200);
        let b = two_tone(40, 100);
        let wide = ShotMatchLimits {
            max_gain: 2.0,
            ..Default::default()
        };
        let ShotMatch::ChannelTransfer { gain, .. } = match_clip_to_reference(&a, &b, &wide) else {
            panic!()
        };
        assert!((gain[0] - 1.33).abs() < 1e-9, "{gain:?}");
        assert!(match_clip_to_reference(&a, &b, &wide)
            .filter()
            .unwrap()
            .contains("val*1.33000"));
    }

    #[test]
    fn strength_zero_is_identity_and_nonsense_is_clamped() {
        let a = two_tone(10, 250);
        let b = two_tone(100, 120);
        let l = ShotMatchLimits {
            strength: 0.0,
            ..Default::default()
        };
        assert!(match_clip_to_reference(&a, &b, &l).is_identity());
        let wild = ShotMatch::ChannelTransfer {
            gain: [9.0, f64::NAN, 0.0],
            offset: [5.0, 0.0, -5.0],
        };
        let f = wild.filter().unwrap();
        assert!(
            f.contains("val*1.33000+(0.12000)") && f.contains("val*0.75000+(-0.12000)"),
            "{f}"
        );
    }

    #[test]
    fn legacy_luma_saturation_uses_lutyuv() {
        let m = ShotMatch::LumaSaturation {
            mean_luma: 0.6,
            saturation_scale: 1.2,
        };
        assert_eq!(
            m.filter().unwrap(),
            "lutyuv=y='clip(val+(0.1000)*maxval,0,maxval)':u='clip((val-maxval/2)*1.2000+maxval/2,0,maxval)':v='clip((val-maxval/2)*1.2000+maxval/2,0,maxval)'"
        );
        assert!(ShotMatch::LumaSaturation {
            mean_luma: 0.5,
            saturation_scale: 1.0
        }
        .filter()
        .is_none());
    }
}
