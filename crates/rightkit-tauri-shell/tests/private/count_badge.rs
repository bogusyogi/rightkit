use super::*;

fn alpha(image: &Image<'_>, x: u32, y: u32) -> u8 {
    image.rgba()[((y * image.width() + x) * 4 + 3) as usize]
}

#[test]
fn a_count_reads_as_nothing_a_number_or_99_plus() {
    assert_eq!(label(0), None);
    assert_eq!(label(1).as_deref(), Some("1"));
    assert_eq!(label(99).as_deref(), Some("99"));
    assert_eq!(label(100).as_deref(), Some("99+"));
}

#[test]
fn zero_has_no_overlay_and_leaves_the_icon_alone() {
    assert!(overlay(0).unwrap().is_none());
    let icon = Image::new_owned(vec![7; 32 * 32 * 4], 32, 32);
    assert_eq!(on_icon(&icon, 0).unwrap().rgba(), icon.rgba());
}

#[test]
fn the_overlay_has_white_digits_clear_corners_and_the_app_s_colour() {
    for count in [1, 8, 42, 250] {
        let image = overlay(count).unwrap().unwrap();
        assert_eq!(alpha(&image, 0, 0), 0, "{count}");
        assert_eq!(alpha(&image, 32, 32), 255, "{count}");
        assert!(image.rgba().chunks(4).any(|p| p == [255; 4]), "{count}");
        assert!(
            image.rgba().chunks(4).any(|p| p == [200, 50, 43, 255]),
            "{count}"
        );
    }
    assert_ne!(
        overlay(3).unwrap().unwrap().rgba(),
        overlay(8).unwrap().unwrap().rgba()
    );
    // The colour is one for the process, so it is changed and put back here, not in a test beside this one.
    set_fill([16, 16, 17]);
    let black = overlay(42).unwrap().unwrap();
    set_fill([200, 50, 43]);
    assert!(black.rgba().chunks(4).any(|p| p == [16, 16, 17, 255]));
    assert!(black.rgba().chunks(4).any(|p| p == [255; 4]));
}

#[test]
fn a_count_on_an_icon_keeps_the_upper_left_of_the_icon() {
    let icon = Image::new_owned([9, 9, 9, 255].repeat(32 * 32), 32, 32);
    let image = on_icon(&icon, 4).unwrap();
    assert_eq!(&image.rgba()[..4], &[9, 9, 9, 255]);
    assert_ne!(image.rgba(), icon.rgba());
    assert!(on_icon(&Image::new_owned(vec![0; 8], 2, 1), 4).is_err());
}
