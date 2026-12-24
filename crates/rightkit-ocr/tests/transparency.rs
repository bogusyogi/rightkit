//! A transparent picture must keep its text visible once alpha is gone.
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use rightkit_ocr::decode_encoded;

/// One opaque `ink` pixel and one fully transparent pixel stored as black, as PNG exporters write.
fn decoded(ink: u8) -> [u8; 2] {
    let mut img = RgbaImage::from_pixel(2, 1, Rgba([0, 0, 0, 0]));
    img.put_pixel(0, 0, Rgba([ink, ink, ink, 255]));
    let mut png = Vec::new();
    DynamicImage::from(img)
        .write_to(&mut std::io::Cursor::new(&mut png), ImageFormat::Png)
        .unwrap();
    let rgb = decode_encoded(&png).unwrap();
    [rgb.get_pixel(0, 0).0[0], rgb.get_pixel(1, 0).0[0]]
}

#[test]
fn dark_ink_is_laid_on_white() {
    assert_eq!(decoded(0), [0, 255]);
}

#[test]
fn light_ink_is_laid_on_black() {
    assert_eq!(decoded(255), [255, 0]);
}

/// A filled box of one colour and thin strokes of the other on transparency; returns the background
/// and a stroke pixel. The box has more pixels than the strokes, the strokes have more edge.
fn box_and_labels(fill: u8, ink: u8) -> [u8; 2] {
    let mut img = RgbaImage::from_pixel(30, 24, Rgba([0, 0, 0, 0]));
    for y in 2..12 {
        for x in 2..12 {
            img.put_pixel(x, y, Rgba([fill, fill, fill, 255]));
        }
    }
    for y in [16, 18, 20] {
        for x in 2..22 {
            img.put_pixel(x, y, Rgba([ink, ink, ink, 255]));
        }
    }
    let mut png = Vec::new();
    DynamicImage::from(img)
        .write_to(&mut std::io::Cursor::new(&mut png), ImageFormat::Png)
        .unwrap();
    let rgb = decode_encoded(&png).unwrap();
    [rgb.get_pixel(0, 0).0[0], rgb.get_pixel(2, 16).0[0]]
}

#[test]
fn a_filled_box_does_not_decide_the_background_for_the_labels_beside_it() {
    assert_eq!(box_and_labels(255, 0), [255, 0]);
    assert_eq!(box_and_labels(0, 255), [0, 255]);
}
