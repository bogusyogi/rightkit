//! Known vectors of the standard base64 encoder.

use crate::base64_encode;

#[test]
fn base64_known_vectors() {
    assert_eq!(base64_encode(b""), "");
    assert_eq!(base64_encode(b"f"), "Zg==");
    assert_eq!(base64_encode(b"fo"), "Zm8=");
    assert_eq!(base64_encode(b"foo"), "Zm9v");
    assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
    assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
    assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
}

#[test]
fn thirty_two_bytes_encode_to_forty_four_chars() {
    let encoded = base64_encode(&[0u8; 32]);
    assert_eq!(encoded.len(), 44);
    assert!(encoded.ends_with('='));
}
