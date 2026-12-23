//! Known vectors of the standard base64 encoder.

use crate::base64_encode;

#[test]
fn thirty_two_bytes_encode_to_forty_four_chars() {
    let encoded = base64_encode(&[0u8; 32]);
    assert_eq!(encoded.len(), 44);
    assert!(encoded.ends_with('='));
}
