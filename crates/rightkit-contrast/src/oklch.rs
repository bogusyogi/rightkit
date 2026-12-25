//! OKLCH (Björn Ottosson's OKLab in polar form, CSS Color 4) to and from 8-bit sRGB, with a gamut
//! check. Ported from an app's brand-identity colour script.

use crate::{linear, Rgb};

/// Linear-light slack before a converted colour counts as outside sRGB.
const GAMUT_SLACK: f64 = 0.001;

/// A colour in OKLCH: lightness 0.0 to 1.0, chroma from 0.0, hue in degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Oklch {
    pub l: f64,
    pub c: f64,
    pub h: f64,
}

/// An OKLCH colour rendered to sRGB: each channel clipped to 0..=255, and whether the colour was
/// inside sRGB before clipping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gamut {
    pub rgb: Rgb,
    pub in_gamut: bool,
}

/// sRGB to OKLCH; the hue is 0.0 (inclusive) to 360.0 (exclusive).
pub fn to_oklch(colour: Rgb) -> Oklch {
    // The WCAG threshold `linear` uses (0.03928) and the sRGB one (0.04045) split no 8-bit value.
    let (r, g, b) = (linear(colour.r), linear(colour.g), linear(colour.b));
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let lightness = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
    let a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
    let b = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
    let mut h = b.atan2(a).to_degrees();
    if h < 0.0 {
        h += 360.0;
    }
    Oklch {
        l: lightness,
        c: a.hypot(b),
        h,
    }
}

/// OKLCH to sRGB. A colour outside sRGB is clipped per channel and reported with `in_gamut: false`.
pub fn from_oklch(colour: Oklch) -> Gamut {
    let (sin, cos) = colour.h.to_radians().sin_cos();
    let (a, b) = (colour.c * cos, colour.c * sin);
    let l = (colour.l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m = (colour.l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s = (colour.l - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    let channels = [
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    ];
    let in_gamut = channels
        .iter()
        .all(|v| (-GAMUT_SLACK..=1.0 + GAMUT_SLACK).contains(v));
    let [r, g, b] = channels.map(encode);
    Gamut {
        rgb: Rgb::new(r, g, b),
        in_gamut,
    }
}

/// Linear light back to one 8-bit sRGB channel, clipped.
fn encode(x: f64) -> u8 {
    let c = if x <= 0.0031308 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (c * 255.0).round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    // Reference values printed by the script this module replaces.
    #[test]
    fn srgb_to_oklch_matches_the_reference() {
        let c = to_oklch(Rgb::from_hex("#B87333").unwrap());
        assert!((c.l - 0.618).abs() < 5e-5, "{c:?}");
        assert!((c.c - 0.1171).abs() < 5e-5, "{c:?}");
        assert!((c.h - 60.4).abs() < 5e-3, "{c:?}");
    }

    #[test]
    fn oklch_to_srgb_clips_and_reports_the_gamut() {
        let inside = from_oklch(Oklch {
            l: 0.6,
            c: 0.1,
            h: 60.0,
        });
        assert_eq!(inside.rgb.to_hex(), "#AC713E");
        assert!(inside.in_gamut);
        let outside = from_oklch(Oklch {
            l: 0.7,
            c: 0.4,
            h: 150.0,
        });
        assert_eq!(outside.rgb.to_hex(), "#00D600");
        assert!(!outside.in_gamut);
    }
}
