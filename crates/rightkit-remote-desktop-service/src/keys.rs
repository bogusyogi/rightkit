//! USB HID keyboard usages, as the session carries keys, to macOS virtual key codes.

const FROM_A: [u16; 54] = [
    0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6,
    18, 19, 20, 21, 23, 22, 26, 28, 25, 29, 36, 53, 51, 48, 49, 27, 24, 33, 30, 42, 42, 41, 39, 50,
    43, 47, 44, 57,
];
const F1_TO_F12: [u16; 12] = [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111];
const NAVIGATION: [u16; 9] = [115, 116, 117, 119, 121, 124, 123, 125, 126];
const MODIFIERS: [u16; 8] = [59, 56, 58, 55, 62, 60, 61, 54];

/// The macOS key code for a HID usage, or none when a Mac keyboard has no such key.
pub(crate) fn mac_key_code(usage: u16) -> Option<u16> {
    let at = |table: &[u16], first: u16| {
        usage
            .checked_sub(first)
            .and_then(|i| table.get(usize::from(i)).copied())
    };
    at(&FROM_A, 0x04)
        .or_else(|| at(&F1_TO_F12, 0x3A))
        .or_else(|| at(&NAVIGATION, 0x4A))
        .or_else(|| at(&MODIFIERS, 0xE0))
}

const SCAN_FROM_A: [u8; 54] = [
    0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19,
    0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07,
    0x08, 0x09, 0x0A, 0x0B, 0x1C, 0x01, 0x0E, 0x0F, 0x39, 0x0C, 0x0D, 0x1A, 0x1B, 0x2B, 0x2B, 0x27,
    0x28, 0x29, 0x33, 0x34, 0x35, 0x3A,
];
const SCAN_F1_TO_F12: [u8; 12] = [
    0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58,
];
const SCAN_NAVIGATION: [u8; 9] = [0x47, 0x49, 0x53, 0x4F, 0x51, 0x4D, 0x4B, 0x50, 0x48];
const SCAN_MODIFIERS: [(u8, bool); 8] = [
    (0x1D, false),
    (0x2A, false),
    (0x38, false),
    (0x5B, true),
    (0x1D, true),
    (0x36, false),
    (0x38, true),
    (0x5C, true),
];

/// The Windows scan code and extended-key bit for a HID usage.
pub(crate) fn scan_code(usage: u16) -> Option<(u16, bool)> {
    let at = |table: &[u8], first: u16| {
        usage
            .checked_sub(first)
            .and_then(|i| table.get(usize::from(i)).copied())
            .map(u16::from)
    };
    at(&SCAN_FROM_A, 0x04)
        .or_else(|| at(&SCAN_F1_TO_F12, 0x3A))
        .map(|scan| (scan, false))
        .or_else(|| at(&SCAN_NAVIGATION, 0x4A).map(|scan| (scan, true)))
        .or_else(|| {
            usage
                .checked_sub(0xE0)
                .and_then(|i| SCAN_MODIFIERS.get(usize::from(i)))
                .map(|&(scan, extended)| (u16::from(scan), extended))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_editing_arrows_and_modifiers_land_on_the_mac_keys() {
        let usages = [0x04, 0x1D, 0x27, 0x28, 0x2A, 0x39, 0x4F, 0x52, 0xE1, 0xE3];
        let codes = [0, 6, 29, 36, 51, 57, 124, 126, 56, 55];
        assert_eq!(usages.map(|u| mac_key_code(u).unwrap_or(u16::MAX)), codes);
        assert_eq!(mac_key_code(0x46), None);
    }
}
