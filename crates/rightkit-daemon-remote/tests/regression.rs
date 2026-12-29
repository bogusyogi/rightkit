#[test]
fn bundled_daemon_api_v1_schema_is_valid_json_with_expected_contract() {
    let raw = include_str!("../schemas/daemon-api.v1.schema.json");
    let doc: serde_json::Value =
        serde_json::from_str(raw).expect("daemon-api.v1.schema.json must be valid JSON");
    assert!(doc.is_object(), "schema root must be an object");
    assert!(
        doc.get("properties").is_some() || doc.get("$defs").is_some(),
        "schema must define properties or $defs"
    );
}

#[cfg(feature = "link")]
mod link_tests {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine as _;
    use rightkit_daemon_remote::link::frame::{
        c2s_line, open_c2s, open_s2c, s2c_line, split_line, FrameError,
    };
    use rightkit_daemon_remote::remote::client::{Client, ClientConfig, DeviceKey, Error};
    use rightkit_daemon_remote::remote::pairing::{
        pairing_code, pairing_commit, PairingInitiator, CODE_DIGITS, NONCE_BYTES,
    };
    use rightkit_daemon_remote::remote::signing::{
        canonical_request, chunk_digest, object_digest, object_hasher, parse_digest_key,
        sign_request, verify_request, webhook_signature,
    };
    use rightkit_daemon_remote::remote::{hex, sha256_hex, unhex};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;

    #[test]
    fn client_requires_explicit_pinned_roots_with_no_system_fallback() {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8443);
        let cfg = ClientConfig::new(addr);
        match Client::new(cfg) {
            Err(Error::NoRoots) => {}
            Err(other) => panic!("expected Error::NoRoots, got {other:?}"),
            Ok(_) => panic!("Client::new without roots must fail"),
        }
        assert!(ClientConfig::new(addr).root_pem(b"not a pem").is_err());
    }

    #[test]
    fn link_frame_authentication_binds_direction_link_id_and_payload() {
        let key = DeviceKey::from_seed(&[7u8; 32]).expect("device key");
        let pub_key = key.public_key();
        let session_key = [42u8; 32];
        let payload = json!({"n": 1, "t": "ping"});

        assert_eq!(split_line("no_space\n"), None);
        assert_eq!(split_line(" payload\n"), None);
        assert_eq!(split_line("tag \n"), None);

        let c2s = c2s_line(&key, "link-abc", &payload);
        assert_eq!(open_c2s(&pub_key, "link-abc", &c2s), Ok(payload.clone()));
        assert_eq!(
            open_c2s(&pub_key, "link-other", &c2s),
            Err(FrameError::BadTag),
            "c2s tag must be bound to link_id"
        );
        let tampered_c2s = c2s.replace("\"ping\"", "\"pong\"");
        assert_eq!(
            open_c2s(&pub_key, "link-abc", &tampered_c2s),
            Err(FrameError::BadTag)
        );
        assert_eq!(
            open_c2s(&pub_key, "link-abc", "malformed-line\n"),
            Err(FrameError::Malformed)
        );

        let s2c = s2c_line(&session_key, "link-abc", &payload);
        assert_eq!(open_s2c(&session_key, "link-abc", &s2c), Ok(payload));
        assert_eq!(
            open_s2c(&[99u8; 32], "link-abc", &s2c),
            Err(FrameError::BadTag)
        );
        assert_eq!(
            open_s2c(&session_key, "link-wrong", &s2c),
            Err(FrameError::BadTag)
        );
    }

    #[test]
    fn request_signing_webhook_hmac_and_blake3_upload_digests_are_consistent() {
        let canonical = canonical_request("post", "/v1/call/ping?x=1", 1_700_000_000, "n1", b"hi");
        let expected_body_hash = sha256_hex(b"hi");
        assert_eq!(
            canonical,
            format!("POST\n/v1/call/ping?x=1\n1700000000\nn1\n{expected_body_hash}")
        );

        let pair = Ed25519KeyPair::from_seed_unchecked(&[11u8; 32]).expect("ed25519");
        let sig_b64 = sign_request(
            &pair,
            "post",
            "/v1/call/ping",
            1_700_000_000,
            "nonce-1",
            b"{}",
        );
        let sig_raw = URL_SAFE_NO_PAD.decode(&sig_b64).expect("base64url sig");
        assert!(verify_request(
            pair.public_key().as_ref(),
            "POST",
            "/v1/call/ping",
            1_700_000_000,
            "nonce-1",
            b"{}",
            &sig_raw,
        ));
        assert!(!verify_request(
            pair.public_key().as_ref(),
            "POST",
            "/v1/call/ping",
            1_700_000_001,
            "nonce-1",
            b"{}",
            &sig_raw,
        ));

        let wh_a = webhook_signature(b"sec", 100, b"body");
        let wh_b = webhook_signature(b"sec", 100, b"body");
        let wh_c = webhook_signature(b"sec", 101, b"body");
        assert_eq!(wh_a, wh_b);
        assert_ne!(wh_a, wh_c);
        assert_eq!(wh_a.len(), 64);

        let key_hex = hex(&[0x5Au8; 32]);
        let key = parse_digest_key(&key_hex).expect("32-byte key");
        assert_eq!(parse_digest_key("abcd"), None);
        assert_eq!(unhex("zz"), None);

        let single = chunk_digest(&key, b"hello world");
        let mut hasher = object_hasher(&key);
        hasher.update(b"hello ");
        hasher.update(b"world");
        assert_eq!(single, object_digest(&hasher));
    }

    #[test]
    fn pairing_initiator_commit_reveal_and_sas_bind_host_certificate() {
        let key = DeviceKey::from_seed(&[19u8; 32]).expect("device key");
        let pub_key = key.public_key();
        let host_binding = b"tls-cert-sha256-a";
        let initiator = PairingInitiator::new(&pub_key, Some("MacBook"), host_binding);

        let begin = initiator.begin_body();
        let reveal = initiator.reveal_body();
        let nonce_d = unhex(reveal["nonce"].as_str().expect("nonce hex")).expect("valid hex");
        assert_eq!(nonce_d.len(), NONCE_BYTES);
        assert_eq!(
            begin["commit"].as_str(),
            Some(pairing_commit(&pub_key, &nonce_d, Some("MacBook")).as_str())
        );

        let nonce_h = [0x33u8; NONCE_BYTES];
        let nonce_h_hex = hex(&nonce_h);
        let code = initiator.code(&nonce_h_hex).expect("valid sas code");
        assert_eq!(code.len(), CODE_DIGITS);
        assert!(code.bytes().all(|b| b.is_ascii_digit()));
        assert_eq!(
            code,
            pairing_code(&pub_key, &nonce_d, &nonce_h, Some("MacBook"), host_binding)
        );
        assert_ne!(
            code,
            pairing_code(&pub_key, &nonce_d, &nonce_h, Some("MacBook"), b"mitm-cert")
        );
        assert_eq!(initiator.code("deadbeef"), None);
    }
}

#[cfg(feature = "relay")]
mod relay_tests {
    use rightkit_daemon_remote::relay::{
        code, issue_ticket, CircleId, Class, ClientError, ClientFrame, Event, MailboxId, Outgoing,
        RelayCore, RelayLimits, RelaySession, SealError, Sealer, ServerFrame,
    };
    use ring::signature::{Ed25519KeyPair, KeyPair};

    struct XorSealer(u8);

    impl Sealer for XorSealer {
        fn seal(&self, _to: &MailboxId, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
            Ok(plaintext.iter().map(|b| b ^ self.0).collect())
        }

        fn open(&self, _from: &MailboxId, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
            Ok(sealed.iter().map(|b| b ^ self.0).collect())
        }
    }

    fn key_and_pub(seed: u8) -> (Ed25519KeyPair, [u8; 32]) {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).expect("ed25519");
        let mut pk = [0u8; 32];
        pk.copy_from_slice(pair.public_key().as_ref());
        (pair, pk)
    }

    fn authenticate<S: Sealer>(
        core: &mut RelayCore,
        conn: u64,
        now: u64,
        session: &mut RelaySession<S>,
    ) {
        let challenge = core.connect(conn, now).expect("connect");
        let Event::Reply(auth_frame) = session.handle(challenge).expect("answer challenge") else {
            panic!("expected Reply(Auth)");
        };
        let outs = core.handle(conn, now, auth_frame);
        let Some(Outgoing::Send(_, authed @ ServerFrame::Authed { .. })) = outs.into_iter().next()
        else {
            panic!("expected Authed frame");
        };
        assert_eq!(
            session.handle(authed).expect("handle authed"),
            Event::Authed
        );
    }

    #[test]
    fn relay_store_and_forward_enforces_circle_isolation_dedup_caps_and_expiry() {
        let now = 1_700_000_000u64;
        let (owner_a, owner_a_pub) = key_and_pub(1);
        let (owner_b, _) = key_and_pub(2);
        let (dev_1, dev_1_pub) = key_and_pub(10);
        let (dev_2, dev_2_pub) = key_and_pub(20);
        let (stranger_dev, stranger_pub) = key_and_pub(30);

        let mb_1 = MailboxId::of_device(&dev_1_pub);
        let mb_2 = MailboxId::of_device(&dev_2_pub);
        assert_eq!(MailboxId::from_hex(&mb_1.to_hex()), Some(mb_1));
        let circle_a = CircleId::of_owner(&owner_a_pub);
        assert_eq!(CircleId::from_hex(&circle_a.to_hex()), Some(circle_a));

        let limits = RelayLimits {
            max_small: 64,
            ..RelayLimits::default()
        };

        // Mismatched credential and key is rejected immediately.
        let wrong_cred = issue_ticket(&owner_a, &dev_2_pub, now + 3600);
        let (dev_1_copy, _) = key_and_pub(10);
        assert!(matches!(
            RelaySession::new(dev_1_copy, wrong_cred, XorSealer(0xAA), limits.clone()),
            Err(ClientError::KeyMismatch)
        ));

        let mut sess_1 = RelaySession::new(
            dev_1,
            issue_ticket(&owner_a, &dev_1_pub, now + 3600),
            XorSealer(0xAA),
            limits.clone(),
        )
        .expect("session 1");
        let mut sess_2 = RelaySession::new(
            dev_2,
            issue_ticket(&owner_a, &dev_2_pub, now + 3600),
            XorSealer(0xAA),
            limits.clone(),
        )
        .expect("session 2");
        let mut sess_stranger = RelaySession::new(
            stranger_dev,
            issue_ticket(&owner_b, &stranger_pub, now + 3600),
            XorSealer(0xAA),
            limits.clone(),
        )
        .expect("stranger session");

        // Screen class is direct-only and refused before sealing.
        assert!(matches!(
            sess_1.put(&mb_2, Class::Screen, b"frame"),
            Err(ClientError::DirectOnly)
        ));
        // Over-cap small message is refused before sealing.
        assert!(matches!(
            sess_1.put(&mb_2, Class::Small, &[0u8; 65]),
            Err(ClientError::TooLarge { len: 65, cap: 64 })
        ));

        let mut core = RelayCore::new(limits);
        authenticate(&mut core, 1, now, &mut sess_1);
        authenticate(&mut core, 3, now, &mut sess_stranger);

        // Device 1 deposits a message while Device 2 is offline.
        let (_msg_id, put_frame) = sess_1
            .put(&mb_2, Class::Small, b"hello offline device")
            .expect("seal put");
        let outs = core.handle(1, now, put_frame);
        let stored_frame = match outs.into_iter().next() {
            Some(Outgoing::Send(1, frame @ ServerFrame::Stored { .. })) => frame,
            other => panic!("expected Stored, got {other:?}"),
        };
        assert!(matches!(
            sess_1.handle(stored_frame).expect("stored"),
            Event::Stored { .. }
        ));
        assert!(core.queued_bytes() > 0);

        // Stranger in circle B cannot fetch circle A's queued message.
        let stranger_outs = core.handle(3, now, sess_stranger.fetch(10));
        assert!(stranger_outs.is_empty());

        // Device 2 connects, fetches, receives plaintext, deduplicates a redelivery, and acks.
        authenticate(&mut core, 2, now, &mut sess_2);
        let deliver_outs = core.handle(2, now, sess_2.fetch(10));
        let deliver_frame = match deliver_outs.into_iter().next() {
            Some(Outgoing::Send(2, frame @ ServerFrame::Deliver { .. })) => frame,
            other => panic!("expected Deliver, got {other:?}"),
        };
        let dup_frame = deliver_frame.clone();
        match sess_2.handle(deliver_frame).expect("open delivery") {
            Event::Message(delivery) => {
                assert_eq!(delivery.from, mb_1);
                assert_eq!(delivery.class, Class::Small);
                assert_eq!(delivery.plaintext, b"hello offline device");
            }
            other => panic!("expected Message, got {other:?}"),
        }
        assert_eq!(sess_2.handle(dup_frame).expect("dedup"), Event::Duplicate);

        let ack_frame = sess_2.take_ack().expect("pending ack");
        let ack_outs = core.handle(2, now, ack_frame);
        assert!(matches!(
            ack_outs.as_slice(),
            [Outgoing::Send(2, ServerFrame::Acked { count: 1 })]
        ));
        assert_eq!(core.queued_bytes(), 0);

        // Once the ticket expires, subsequent operations return EXPIRED.
        let expired_outs = core.handle(1, now + 3601, ClientFrame::Fetch { limit: 1 });
        assert!(matches!(
            expired_outs.as_slice(),
            [Outgoing::Send(1, ServerFrame::Error { code: c, .. }), ..] if c == code::EXPIRED
        ));
    }
}
