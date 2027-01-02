use rightkit_theme::color::{
    contrast_ratio, delta_e76, ensure_contrast, is_hex, luminance, mix, parse_hex, readable_on,
    srgb_to_lab, to_hex, Rgb,
};
use rightkit_theme::porcelain;

#[test]
fn hex_parsing_and_formatting_invariants() {
    let white = parse_hex(" #fff ").expect("3-digit hex with whitespace");
    assert_eq!(to_hex(white), "#FFFFFF");

    let with_alpha = parse_hex("#12ab3480").expect("8-digit hex drops alpha");
    assert_eq!(to_hex(with_alpha), "#12AB34");

    assert!(is_hex("#000000"));
    assert!(!is_hex("FFFFFF"));
    assert!(!is_hex("#12345"));
    assert!(!is_hex("#12345G"));
    assert!(!is_hex(""));

    let clamped = to_hex(Rgb {
        r: -12.4,
        g: 127.6,
        b: 310.0,
    });
    assert_eq!(clamped, "#0080FF");
}

#[test]
fn contrast_ratio_and_lab_distance_invariants() {
    let black = Rgb {
        r: 0.0,
        g: 0.0,
        b: 0.0,
    };
    let white = Rgb {
        r: 255.0,
        g: 255.0,
        b: 255.0,
    };
    let mid = Rgb {
        r: 64.0,
        g: 128.0,
        b: 192.0,
    };

    assert!((contrast_ratio(black, white) - 21.0).abs() < 1e-6);
    assert!((contrast_ratio(white, black) - 21.0).abs() < 1e-6);
    assert!((contrast_ratio(mid, mid) - 1.0).abs() < 1e-6);
    assert!(luminance(black) < luminance(mid));
    assert!(luminance(mid) < luminance(white));

    let lab_black = srgb_to_lab(black);
    let lab_white = srgb_to_lab(white);
    assert!(lab_black.l.abs() < 1e-3);
    assert!((lab_white.l - 100.0).abs() < 1e-2);

    assert_eq!(delta_e76(mid, mid), 0.0);
    assert!((delta_e76(black, mid) - delta_e76(mid, black)).abs() < 1e-9);
    assert!(delta_e76(black, white) > 99.0);

    let nan_rgb = Rgb {
        r: f64::NAN,
        g: 0.0,
        b: 0.0,
    };
    assert!(srgb_to_lab(nan_rgb).l.is_nan());
    assert!(delta_e76(nan_rgb, white).is_nan());
}

#[test]
fn ensure_contrast_and_readable_on_repair_low_contrast() {
    let dark_bg = parse_hex("#17171A").expect("dark bg");
    let light_bg = parse_hex("#FFFCF5").expect("light bg");

    assert_eq!(to_hex(readable_on(dark_bg)), "#FFFFFF");
    assert_eq!(to_hex(readable_on(light_bg)), "#1A1208");

    let dark_blue = parse_hex("#1C2D6E").expect("dark blue");
    assert!(contrast_ratio(dark_blue, dark_bg) < 4.5);
    let lifted = ensure_contrast(dark_blue, dark_bg, 4.5);
    assert!(contrast_ratio(lifted, dark_bg) >= 4.5);

    let pale_yellow = parse_hex("#F4E8A0").expect("pale yellow");
    assert!(contrast_ratio(pale_yellow, light_bg) < 4.5);
    let darkened = ensure_contrast(pale_yellow, light_bg, 4.5);
    assert!(contrast_ratio(darkened, light_bg) >= 4.5);

    let already_ok = parse_hex("#1E7F3C").expect("green");
    assert_eq!(ensure_contrast(already_ok, light_bg, 4.5), already_ok);

    let impossible = ensure_contrast(
        parse_hex("#808080").expect("mid gray"),
        parse_hex("#808080").expect("mid gray"),
        21.0,
    );
    assert!(to_hex(impossible) == "#FFFFFF" || to_hex(impossible) == "#000000");

    let midpoint = mix(
        Rgb {
            r: 0.0,
            g: 100.0,
            b: 200.0,
        },
        Rgb {
            r: 100.0,
            g: 200.0,
            b: 0.0,
        },
        0.5,
    );
    assert_eq!(to_hex(midpoint), "#329664");
}

#[test]
fn porcelain_palettes_are_distinct_and_readable() {
    assert_eq!(porcelain::Palette::for_dark(false), &porcelain::LIGHT);
    assert_eq!(porcelain::Palette::for_dark(true), &porcelain::DARK);
    assert_ne!(porcelain::LIGHT.page, porcelain::DARK.page);
    assert_ne!(porcelain::LIGHT.ink, porcelain::DARK.ink);

    let to_rgb = |c: porcelain::Rgb| Rgb {
        r: f64::from((c >> 16) & 0xFF),
        g: f64::from((c >> 8) & 0xFF),
        b: f64::from(c & 0xFF),
    };
    assert!(contrast_ratio(to_rgb(porcelain::LIGHT.ink), to_rgb(porcelain::LIGHT.page)) >= 7.0);
    assert!(contrast_ratio(to_rgb(porcelain::DARK.ink), to_rgb(porcelain::DARK.page)) >= 7.0);
}
