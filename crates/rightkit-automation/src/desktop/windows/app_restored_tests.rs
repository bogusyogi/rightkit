//! Paste chord modifier handling and clipboard format synthesis. Pure: nothing reads or writes
//! the clipboard and no key is sent.

mod paste_chord_modifier_tests {
    use crate::desktop::windows::*;
    use std::cell::Cell;

    const ALL: HeldModifiers = HeldModifiers {
        ctrl: true,
        shift: true,
        alt: false,
        win: false,
    };

    fn run(states: Vec<HeldModifiers>, cap_ms: u32) -> (u32, HeldModifiers, usize) {
        let polls = Cell::new(0usize);
        let clock = Cell::new(0u32);
        let (waited, last) = settle_physical_modifiers(
            &mut || {
                let i = polls.get();
                polls.set(i + 1);
                states[i.min(states.len() - 1)]
            },
            &mut || clock.get(),
            &mut |ms| clock.set(clock.get() + ms),
            cap_ms,
            5,
        );
        (waited, last, polls.get())
    }

    #[test]
    fn settle_returns_immediately_when_nothing_held() {
        let (waited, last, polls) = run(vec![HeldModifiers::default()], 400);
        assert_eq!((waited, last.any(), polls), (0, false, 1));
    }

    #[test]
    fn settle_waits_until_physical_release() {
        let (waited, last, _) = run(vec![ALL, ALL, ALL, HeldModifiers::default()], 400);
        assert_eq!(waited, 15);
        assert!(!last.any());
    }

    #[test]
    fn settle_is_capped_and_reports_still_held() {
        let (waited, last, _) = run(vec![ALL], 400);
        assert_eq!(waited, 400);
        assert_eq!(last, ALL);
    }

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
    fn chord_releases_only_held_and_represses_them_after() {
        let held = HeldModifiers {
            ctrl: true,
            shift: true,
            alt: false,
            win: false,
        };
        let inputs = build_paste_chord(held, 0x2F, 0x1D, 0x56);
        assert_eq!(
            inputs,
            vec![
                RawInput::scan(0x1D, false, false),
                RawInput::key_up(VK_SHIFT),
                RawInput::scan(0x2F, false, false),
                RawInput::scan(0x2F, true, false),
                RawInput::scan(0x1D, true, false),
                RawInput::key_down(VK_CONTROL),
                RawInput::key_down(VK_SHIFT),
            ]
        );
        assert!(!inputs.contains(&RawInput::key_up(VK_MENU)));
    }

    #[test]
    fn chord_masks_alt_release_and_falls_back_to_vk_without_scan() {
        let held = HeldModifiers {
            ctrl: false,
            shift: false,
            alt: true,
            win: false,
        };
        let inputs = build_paste_chord(held, 0, 0, 0x56);
        assert_eq!(inputs[0], RawInput::key_down(VK_CONTROL));
        assert_eq!(inputs[1], RawInput::key_down(VK_DUMMY_MASK));
        assert_eq!(inputs[3], RawInput::key_up(VK_MENU));
        assert_eq!(*inputs.last().unwrap(), RawInput::key_down(VK_MENU));
    }

    #[test]
    fn enter_release_is_empty_when_nothing_held() {
        assert!(build_enter_release(HeldModifiers::default()).is_empty());
        assert!(repress_inputs(HeldModifiers::default()).is_empty());
    }
}

mod synthesized_formats {
    use crate::desktop::windows::*;

    fn drop_of(format: u32) -> DroppedClipboardFormat {
        DroppedClipboardFormat {
            format,
            reason: ClipboardDropReason::UnsupportedFormat,
        }
    }

    fn lost(formats: &[u32], captured: &[u32]) -> Vec<u32> {
        let dropped = formats.iter().copied().map(drop_of).collect();
        unsynthesized_drops(dropped, captured)
            .into_iter()
            .map(|drop| drop.format)
            .collect()
    }

    #[test]
    fn metafile_picture_is_synthesized_from_a_captured_enhanced_metafile() {
        assert!(lost(&[CF_METAFILEPICT], &[CF_ENHMETAFILE, 13]).is_empty());
    }

    #[test]
    fn metafile_picture_alone_is_lossy() {
        assert_eq!(lost(&[CF_METAFILEPICT], &[13]), vec![CF_METAFILEPICT]);
    }

    #[test]
    fn dib_synthesizes_bitmap_palette_and_dibv5() {
        assert!(lost(&[CF_BITMAP, CF_PALETTE, CF_DIBV5], &[CF_DIB]).is_empty());
    }

    #[test]
    fn palette_without_a_captured_dib_is_lossy() {
        assert_eq!(lost(&[CF_PALETTE], &[CF_BITMAP]), vec![CF_PALETTE]);
    }

    #[test]
    fn private_format_is_always_lossy() {
        assert_eq!(lost(&[0x0200], &[CF_ENHMETAFILE, CF_DIB]), vec![0x0200]);
    }

    #[test]
    fn enhanced_metafile_and_bitmap_have_their_own_capture_path() {
        assert!(!format_is_copyable(CF_ENHMETAFILE));
        assert!(!format_is_copyable(CF_BITMAP));
        assert!(format_is_copyable(CF_DIB));
    }
}
