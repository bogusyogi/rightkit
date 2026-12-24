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
