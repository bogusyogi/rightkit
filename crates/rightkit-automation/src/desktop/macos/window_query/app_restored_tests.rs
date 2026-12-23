use super::*;

#[test]
fn preserves_window_server_ids_order_and_metadata() {
    use core_foundation::{dictionary::CFDictionary, number::CFNumber, string::CFString};
    let first = CFDictionary::from_CFType_pairs(&[
        (
            CFString::from_static_string("kCGWindowNumber"),
            CFNumber::from(123i32).as_CFType(),
        ),
        (
            CFString::from_static_string("kCGWindowOwnerPID"),
            CFNumber::from(456i32).as_CFType(),
        ),
    ]);
    let second = CFDictionary::from_CFType_pairs(&[(
        CFString::from_static_string("kCGWindowNumber"),
        CFNumber::from(789i32).as_CFType(),
    )]);
    let original = CFArray::from_CFTypes(&[first.as_CFType(), second.as_CFType()]);
    let bytes = propertylist::create_data(
        original.as_CFTypeRef(),
        propertylist::kCFPropertyListBinaryFormat_v1_0,
    )
    .unwrap();
    let restored = decode_metadata(bytes.bytes()).unwrap();
    assert_eq!(original.as_CFType(), restored.as_CFType());
}

#[test]
fn hung_helper_obeys_total_deadline() {
    let (mut client, _hung) = UnixStream::pair().unwrap();
    let started = Instant::now();
    let error = request(&mut client, started + Duration::from_millis(30)).unwrap_err();
    assert!(matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ));
    assert!(started.elapsed() < Duration::from_millis(150));
}

#[test]
fn partial_reply_cannot_extend_deadline_or_become_identity() {
    let (mut client, mut server) = UnixStream::pair().unwrap();
    server.write_all(&20u32.to_le_bytes()).unwrap();
    server.write_all(&[1, 2]).unwrap();
    assert!(request(&mut client, Instant::now() + Duration::from_millis(30)).is_err());
}

#[test]
fn malformed_oversized_and_closed_replies_fail() {
    for bytes in [vec![255; 4], vec![1, 0, 0, 0, 9], vec![]] {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        server.write_all(&bytes).unwrap();
        // Keep peer's read half open so request write succeeds.
        server.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(request(&mut client, Instant::now() + QUERY_BUDGET).is_err());
    }
}

#[test]
fn empty_reply_preserves_unavailable_identity() {
    let (mut client, mut server) = UnixStream::pair().unwrap();
    server.write_all(&0u32.to_le_bytes()).unwrap();
    assert!(request(&mut client, Instant::now() + QUERY_BUDGET)
        .unwrap()
        .is_none());
}
