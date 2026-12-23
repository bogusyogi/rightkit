//! Which Windows file attributes mark a link that a settings file must not be read through.

use rightkit_app_settings::fields::is_reparse_attributes;

#[test]
fn reparse_attribute_detection() {
    assert!(is_reparse_attributes(0x400 | 0x10));
    assert!(!is_reparse_attributes(0x10));
}
