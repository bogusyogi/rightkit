//! Behavioral regression tests for `rightkit-device-link`.

use rightkit_device_link::{
    decode, encode, DecodeError, Delivery, EnqueueError, Frame, Limits, ReceiveError, Receiver,
    SendError, SendQueue, SkipReason, PROTOCOL_VERSION,
};

fn small_limits() -> Limits {
    Limits {
        max_message_bytes: 32,
        fragment_bytes: 8,
        max_fragments: 8,
        max_unacked: 4,
        max_pending_bytes: 48,
        max_reassembly_bytes: 64,
    }
}

#[test]
fn wire_codec_round_trips_all_frames_and_fails_closed_on_version_or_corruption() {
    let frames = [
        Frame::Hello {
            stream_id: 0x0102_0304_0506_0708,
            base_seq: 42,
        },
        Frame::Data {
            stream_id: 99,
            seq: 7,
            index: 1,
            count: 3,
            text: "hello 🌍 café".into(),
        },
        Frame::Data {
            stream_id: 99,
            seq: 8,
            index: 0,
            count: 1,
            text: String::new(),
        },
        Frame::Ack {
            stream_id: 99,
            next_expected: 12,
        },
        Frame::Skip {
            stream_id: 99,
            seq: 13,
            reason: SkipReason::Failed,
        },
        Frame::Skip {
            stream_id: 99,
            seq: 14,
            reason: SkipReason::TimedOut,
        },
    ];

    for frame in &frames {
        let bytes = encode(frame);
        let decoded = decode(&bytes, 1024).expect("decode round-trip");
        assert_eq!(&decoded, frame);
    }

    // Plain legacy payload without RKDL magic -> NotAFrame.
    assert_eq!(
        decode(b"plain json payload", 1024),
        Err(DecodeError::NotAFrame)
    );
    assert_eq!(decode(b"RKD", 1024), Err(DecodeError::NotAFrame));

    // Version mismatch must fail closed, never fall back to NotAFrame.
    let mut wrong_version = encode(&frames[0]);
    wrong_version[4] = PROTOCOL_VERSION + 1;
    assert_eq!(
        decode(&wrong_version, 1024),
        Err(DecodeError::UnsupportedVersion(PROTOCOL_VERSION + 1))
    );

    // Truncated frame -> Malformed.
    let hello_bytes = encode(&frames[0]);
    assert_eq!(
        decode(&hello_bytes[..hello_bytes.len() - 1], 1024),
        Err(DecodeError::Malformed)
    );

    // Trailing garbage -> Malformed.
    let mut with_trailing = hello_bytes;
    with_trailing.push(0);
    assert_eq!(decode(&with_trailing, 1024), Err(DecodeError::Malformed));

    // Unknown frame type -> Malformed.
    assert_eq!(
        decode(&[b'R', b'K', b'D', b'L', PROTOCOL_VERSION, 99], 1024),
        Err(DecodeError::Malformed)
    );

    // Invalid skip reason byte -> Malformed.
    let mut bad_skip = encode(&Frame::Skip {
        stream_id: 1,
        seq: 0,
        reason: SkipReason::Failed,
    });
    *bad_skip.last_mut().unwrap() = 7;
    assert_eq!(decode(&bad_skip, 1024), Err(DecodeError::Malformed));

    // Data text exceeding max_text_bytes -> Malformed.
    let data_bytes = encode(&frames[1]);
    assert_eq!(decode(&data_bytes, 4), Err(DecodeError::Malformed));

    // Invalid UTF-8 inside Data payload -> Malformed.
    let mut bad_utf8 = encode(&Frame::Data {
        stream_id: 1,
        seq: 0,
        index: 0,
        count: 1,
        text: "abcd".into(),
    });
    let len = bad_utf8.len();
    bad_utf8[len - 1] = 0xFF;
    assert_eq!(decode(&bad_utf8, 1024), Err(DecodeError::Malformed));
}

#[test]
fn fragmented_utf8_and_out_of_order_delivery_ack_only_on_handler_accept() {
    let limits = small_limits();
    let mut sender = SendQueue::new(77, limits);
    let mut receiver = Receiver::new(limits);

    // Multi-byte UTF-8 message split across multiple <=8-byte fragments without breaking codepoints.
    let msg0 = "a🌍b🌍c🌍";
    let seq0 = sender.enqueue(msg0, 100).expect("enqueue utf8");
    let seq1 = sender.enqueue("", 101).expect("enqueue empty message");
    assert_eq!(seq0, 0);
    assert_eq!(seq1, 1);
    assert_eq!(sender.unacked(), 2);

    let frames = sender.transmit();
    assert!(matches!(
        frames[0],
        Frame::Hello {
            stream_id: 77,
            base_seq: 0
        }
    ));

    // Deliver Hello first, then deliver data frames in reverse order.
    let hello_acks = receiver.on_frame(frames[0].clone()).expect("hello");
    assert_eq!(
        hello_acks,
        vec![Frame::Ack {
            stream_id: 77,
            next_expected: 0
        }]
    );

    for frame in frames[1..].iter().rev() {
        let acks = receiver.on_frame(frame.clone()).expect("data");
        // Receiver must NEVER ACK before handler calls accept() or fail().
        assert!(acks.is_empty());
    }

    // Message 0 arrives first, reassembled intact; message 1 waits behind it until seq 0 is accepted.
    let d0 = receiver.poll_delivery().expect("deliver seq 0");
    assert_eq!(
        d0,
        Delivery {
            seq: 0,
            message: msg0.to_string(),
        }
    );
    assert_eq!(receiver.poll_delivery(), None);
    assert_eq!(receiver.accept(1), Err(ReceiveError::NotDelivered));

    let ack0 = receiver.accept(0).expect("accept seq 0");
    assert_eq!(
        ack0,
        Frame::Ack {
            stream_id: 77,
            next_expected: 1
        }
    );
    sender.on_frame(&ack0).expect("sender processes ack0");
    assert_eq!(sender.unacked(), 1);
    assert_eq!(sender.base_seq(), 1);

    // Empty message 1 is now deliverable and advances on fail() as well as accept().
    let d1 = receiver.poll_delivery().expect("deliver seq 1");
    assert_eq!(
        d1,
        Delivery {
            seq: 1,
            message: String::new(),
        }
    );
    let ack1 = receiver.fail(1).expect("fail seq 1 advances stream");
    assert_eq!(
        ack1,
        Frame::Ack {
            stream_id: 77,
            next_expected: 2
        }
    );
    sender.on_frame(&ack1).expect("sender processes ack1");
    assert_eq!(sender.unacked(), 0);
    assert_eq!(sender.pending_bytes(), 0);
    assert_eq!(receiver.reassembly_bytes(), 0);

    // Duplicate delivery of an already-accepted sequence re-emits cumulative Ack.
    let dup_acks = receiver.on_frame(frames[1].clone()).expect("dup frame");
    assert_eq!(
        dup_acks,
        vec![Frame::Ack {
            stream_id: 77,
            next_expected: 2
        }]
    );
}

#[test]
fn reconnect_replays_unacked_messages_and_skip_expire_prevents_head_of_line_stall() {
    let limits = small_limits();
    let mut sender = SendQueue::resume(55, 10, limits);
    let mut receiver = Receiver::new(limits);

    assert_eq!(sender.enqueue("first", 1000), Ok(10));
    assert_eq!(sender.enqueue("second", 2000), Ok(11));
    assert_eq!(sender.enqueue("third", 5000), Ok(12));

    let first_tx = sender.transmit();
    for frame in &first_tx {
        receiver.on_frame(frame.clone()).expect("initial rx");
    }

    // Poll and accept seq 10, then simulate the Ack being lost before reconnect.
    let d10 = receiver.poll_delivery().expect("deliver seq 10");
    assert_eq!(d10.seq, 10);
    let _lost_ack = receiver.accept(10).expect("accept 10");
    // Expire messages older than 2500ms at t=4000 -> seq 10 (still unacked at sender) and seq 11 expire.
    let expired = sender.expire(4000, 2000);
    assert_eq!(expired, vec![10, 11]);
    // Re-skipping an already skipped seq returns false.
    assert!(!sender.skip(11, SkipReason::Failed));

    // Reconnect replays Hello(base_seq=10) + Skip(10) + Skip(11) + Data(12).
    sender.reconnect();
    let replay = sender.transmit();
    assert!(matches!(
        replay[0],
        Frame::Hello {
            stream_id: 55,
            base_seq: 10
        }
    ));

    let mut last_ack = None;
    for frame in replay {
        for ack in receiver.on_frame(frame).expect("replay rx") {
            last_ack = Some(ack);
        }
    }
    // Receiver already accepted 10 and skipped 11, so next_expected is now 12.
    assert_eq!(
        last_ack,
        Some(Frame::Ack {
            stream_id: 55,
            next_expected: 12
        })
    );
    sender
        .on_frame(last_ack.as_ref().unwrap())
        .expect("sender ack 12");
    assert_eq!(sender.base_seq(), 12);
    assert_eq!(sender.unacked(), 1);

    let d12 = receiver.poll_delivery().expect("deliver seq 12");
    assert_eq!(
        d12,
        Delivery {
            seq: 12,
            message: "third".into()
        }
    );
    let ack13 = receiver.accept(12).expect("accept 12");
    sender.on_frame(&ack13).expect("sender ack 13");
    assert_eq!(sender.unacked(), 0);
}

#[test]
fn sender_and_receiver_enforce_limits_and_reject_protocol_violations() {
    let limits = small_limits();
    let mut sender = SendQueue::new(1, limits);

    // Exceeds max_message_bytes (32).
    assert_eq!(
        sender.enqueue(&"x".repeat(33), 0),
        Err(EnqueueError::TooLarge)
    );

    // Fill pending bytes (48) before hitting window (4).
    assert_eq!(sender.enqueue(&"a".repeat(24), 0), Ok(0));
    assert_eq!(sender.enqueue(&"b".repeat(24), 0), Ok(1));
    assert_eq!(sender.enqueue("c", 0), Err(EnqueueError::PendingBytesFull));

    // Ack from another stream is ignored; ack beyond next_seq is rejected.
    assert_eq!(
        sender.on_frame(&Frame::Ack {
            stream_id: 999,
            next_expected: 999
        }),
        Ok(())
    );
    assert_eq!(
        sender.on_frame(&Frame::Ack {
            stream_id: 1,
            next_expected: 3
        }),
        Err(SendError::AckBeyondSent)
    );

    // Fill window limit (max_unacked = 4).
    let mut win_sender = SendQueue::new(2, limits);
    for i in 0..4 {
        assert_eq!(win_sender.enqueue("ok", i), Ok(i));
    }
    assert_eq!(win_sender.enqueue("over", 4), Err(EnqueueError::WindowFull));

    // Receiver protocol violations.
    let mut rx = Receiver::new(limits);
    assert_eq!(
        rx.on_frame(Frame::Data {
            stream_id: 1,
            seq: 0,
            index: 0,
            count: 1,
            text: "hi".into(),
        }),
        Err(ReceiveError::HelloRequired)
    );

    rx.on_frame(Frame::Hello {
        stream_id: 1,
        base_seq: 0,
    })
    .expect("hello");

    assert_eq!(
        rx.on_frame(Frame::Data {
            stream_id: 2,
            seq: 0,
            index: 0,
            count: 1,
            text: "hi".into(),
        }),
        Err(ReceiveError::StreamMismatch)
    );

    // Out of window (seq 4 when next_expected=0 and max_unacked=4).
    assert_eq!(
        rx.on_frame(Frame::Data {
            stream_id: 1,
            seq: 4,
            index: 0,
            count: 1,
            text: "hi".into(),
        }),
        Err(ReceiveError::OutOfWindow)
    );

    // Bad fragments: count=0, index>=count, fragment larger than fragment_bytes.
    assert_eq!(
        rx.on_frame(Frame::Data {
            stream_id: 1,
            seq: 0,
            index: 0,
            count: 0,
            text: "a".into(),
        }),
        Err(ReceiveError::BadFragment)
    );
    assert_eq!(
        rx.on_frame(Frame::Data {
            stream_id: 1,
            seq: 0,
            index: 2,
            count: 2,
            text: "a".into(),
        }),
        Err(ReceiveError::BadFragment)
    );
    assert_eq!(
        rx.on_frame(Frame::Data {
            stream_id: 1,
            seq: 0,
            index: 0,
            count: 1,
            text: "123456789".into(),
        }),
        Err(ReceiveError::BadFragment)
    );

    // Contradictory fragment count on an in-progress message -> BadFragment.
    rx.on_frame(Frame::Data {
        stream_id: 1,
        seq: 0,
        index: 0,
        count: 2,
        text: "abcd".into(),
    })
    .expect("first fragment");
    assert_eq!(
        rx.on_frame(Frame::Data {
            stream_id: 1,
            seq: 0,
            index: 1,
            count: 3,
            text: "efgh".into(),
        }),
        Err(ReceiveError::BadFragment)
    );

    // Reassembled message exceeding max_message_bytes (32) drops slot and frees reassembly_bytes.
    let mut size_rx = Receiver::new(Limits {
        max_message_bytes: 10,
        fragment_bytes: 8,
        max_fragments: 4,
        max_unacked: 4,
        max_pending_bytes: 64,
        max_reassembly_bytes: 32,
    });
    size_rx
        .on_frame(Frame::Hello {
            stream_id: 1,
            base_seq: 0,
        })
        .unwrap();
    size_rx
        .on_frame(Frame::Data {
            stream_id: 1,
            seq: 0,
            index: 0,
            count: 2,
            text: "123456".into(),
        })
        .unwrap();
    assert_eq!(size_rx.reassembly_bytes(), 6);
    assert_eq!(
        size_rx.on_frame(Frame::Data {
            stream_id: 1,
            seq: 0,
            index: 1,
            count: 2,
            text: "78901".into(),
        }),
        Err(ReceiveError::MessageTooLarge)
    );
    assert_eq!(size_rx.reassembly_bytes(), 0);

    // Non-head messages leave max_message_bytes headroom for the head message (BufferFull).
    let mut cap_rx = Receiver::new(Limits {
        max_message_bytes: 16,
        fragment_bytes: 8,
        max_fragments: 4,
        max_unacked: 4,
        max_pending_bytes: 64,
        max_reassembly_bytes: 20, // Non-head cap = 20 - 16 = 4 bytes.
    });
    cap_rx
        .on_frame(Frame::Hello {
            stream_id: 1,
            base_seq: 0,
        })
        .unwrap();
    assert_eq!(
        cap_rx.on_frame(Frame::Data {
            stream_id: 1,
            seq: 1,
            index: 0,
            count: 1,
            text: "12345".into(),
        }),
        Err(ReceiveError::BufferFull)
    );
    // Head message (seq 0) is still admitted up to full max_reassembly_bytes.
    assert!(cap_rx
        .on_frame(Frame::Data {
            stream_id: 1,
            seq: 0,
            index: 0,
            count: 1,
            text: "12345678".into(),
        })
        .is_ok());
}
