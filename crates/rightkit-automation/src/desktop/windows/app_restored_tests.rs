//! Paste chord with nothing held. Pure: no key is sent.

use super::*;

#[test]
fn chord_with_nothing_held_is_plain_ctrl_v() {
    let inputs = build_paste_chord(HeldModifiers::default(), 0x2F, 0x1D, 0x56);
    assert_eq!(
        inputs,
        vec![
            RawInput::scan(0x1D, false, false),
            RawInput::scan(0x2F, false, false),
            RawInput::scan(0x2F, true, false),
            RawInput::scan(0x1D, true, false),
        ]
    );
}

#[test]
fn enter_release_is_empty_when_nothing_held() {
    assert!(build_enter_release(HeldModifiers::default()).is_empty());
    assert!(repress_inputs(HeldModifiers::default()).is_empty());
}
