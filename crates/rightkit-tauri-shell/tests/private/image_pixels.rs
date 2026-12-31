use super::*;

fn encoded(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(width, height)
        .write_to(&mut out, format)
        .expect("encode");
    out.into_inner()
}

#[test]
fn a_png_decodes_to_rgba_and_junk_does_not() {
    let decoded = png(&encoded(3, 2, ImageFormat::Png)).expect("png");
    assert_eq!(
        (decoded.width, decoded.height, decoded.rgba.len()),
        (3, 2, 24)
    );
    assert_eq!(png(b"junk"), None);
}

#[test]
fn a_wide_jpeg_wallpaper_is_thumbnailed() {
    let uri = format!(
        "data:image/jpeg;base64,{}",
        crate::b64::encode(&encoded(40, 20, ImageFormat::Jpeg))
    );
    let decoded = jpeg_data_uri(&uri, 10).expect("jpeg");
    assert_eq!((decoded.width, decoded.height), (10, 5));
    assert_eq!(jpeg_data_uri("data:image/jpeg,nope", 10), None);
}
