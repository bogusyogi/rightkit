use std::net::{TcpListener, TcpStream};

use rightkit_device_link_core::DevicePlatform;

use super::*;

const NOW: u64 = 1_000;
const LINE: usize = 4096;
const PEER: [u8; 32] = [7; 32];
const HOST: [u8; 32] = [8; 32];

fn identity(seed: u8) -> DeviceIdentity {
    DeviceIdentity::from_seed(&[seed; 32], DevicePlatform::Linux, None).unwrap()
}

fn token() -> JoinToken {
    JoinToken {
        endpoint: HOST,
        pairing_id: [1; 16],
        secret: [2; 32],
        relay: None,
        addrs: Vec::new(),
    }
}

fn slots(expires_ms: u64) -> Mutex<Vec<EnrolSlot>> {
    Mutex::new(vec![EnrolSlot {
        pairing_id: hex(&token().pairing_id),
        bootstrap: PEER,
        expires_ms,
        lease_until_ms: expires_ms,
        guest: None,
    }])
}

fn loopback() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let guest = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (host, _) = listener.accept().unwrap();
    for stream in [&guest, &host] {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
    }
    (guest, host)
}

fn answer(
    slots: &Mutex<Vec<EnrolSlot>>,
    peer: &[u8; 32],
    stream: &mut TcpStream,
) -> Result<Enrolment, EnrolRefusal> {
    take(stream, peer, slots, NOW, LINE, || Ok(hex(&HOST)))
}

/// Send what `make` builds from the nonce, and keep it.
fn exchange(
    slots: &Mutex<Vec<EnrolSlot>>,
    make: impl FnOnce(&str) -> Value + Send,
) -> (Result<Enrolment, EnrolRefusal>, Value) {
    let (mut guest, mut host) = loopback();
    std::thread::scope(|scope| {
        let sent = scope.spawn(move || {
            let first = read_request(&mut guest, LINE as u64).unwrap().unwrap();
            let request = make(first["nonce"].as_str().unwrap());
            rightkit_sidecar::write_json_line_flush(&mut guest, &request, LINE).unwrap();
            request
        });
        let outcome = answer(slots, &PEER, &mut host);
        (outcome, sent.join().unwrap())
    })
}

fn proof(who: &DeviceIdentity, nonce: &str) -> Value {
    let pairing_id = hex(&token().pairing_id);
    let signature = relay_admit::sign_enrol(who, &pairing_id, nonce, &hex(&PEER), &hex(&HOST));
    json!({
        "pairingId": pairing_id,
        "guestKey": who.public_key_hex(),
        "signature": signature,
    })
}

#[test]
fn a_replayed_proof_is_refused() {
    let slots = slots(NOW + 1);
    let who = identity(1);
    let (first, sent) = exchange(&slots, |nonce| proof(&who, nonce));
    first.unwrap();
    let (again, _) = exchange(&slots, move |_| sent);
    assert!(matches!(again, Err(EnrolRefusal::BadProof)));
}

#[test]
fn a_wrong_caller_binds_nothing() {
    let slots = slots(NOW + 1);
    let (other, _) = exchange(&slots, |nonce| {
        let mut request = proof(&identity(1), nonce);
        request["pairingId"] = json!(hex(&[3; 16]));
        request
    });
    assert!(matches!(other, Err(EnrolRefusal::OtherLink)));
    let (forged, _) = exchange(&slots, |nonce| {
        let mut request = proof(&identity(1), nonce);
        request["guestKey"] = json!(identity(2).public_key_hex());
        request
    });
    assert!(matches!(forged, Err(EnrolRefusal::BadProof)));
    assert!(lock(&slots)[0].guest.is_none());
}

#[test]
fn an_expired_or_unknown_link_gets_no_nonce() {
    for (slots, peer) in [(slots(NOW), PEER), (slots(NOW + 1), [9; 32])] {
        let (_guest, mut host) = loopback();
        assert!(matches!(
            answer(&slots, &peer, &mut host),
            Err(EnrolRefusal::NoSlot)
        ));
    }
}

#[test]
fn a_link_takes_one_guest_key() {
    let slots = slots(NOW + 1);
    let (first, _) = exchange(&slots, |nonce| proof(&identity(1), nonce));
    first.unwrap();
    let (second, _) = exchange(&slots, |nonce| proof(&identity(2), nonce));
    assert!(matches!(second, Err(EnrolRefusal::OtherKey)));
}

#[test]
fn the_guest_reads_a_refusal() {
    let (mut guest, mut host) = loopback();
    let refusal = json!({ "ok": false, "code": "revoked", "message": "no" });
    rightkit_sidecar::write_json_line_flush(&mut host, &refusal, LINE).unwrap();
    let outcome = prove(&mut guest, &identity(1), &token(), &hex(&PEER), LINE);
    assert_eq!(outcome.unwrap_err().code, "revoked");
}

#[test]
fn the_guest_and_the_minter_agree() {
    let slots = slots(NOW + 1);
    let (mut guest, mut host) = loopback();
    let who = identity(1);
    let (result, enrolment) = std::thread::scope(|scope| {
        let asked = scope.spawn(|| prove(&mut guest, &who, &token(), &hex(&PEER), LINE));
        let enrolment = answer(&slots, &PEER, &mut host).unwrap();
        let reply = json!({ "ok": true, "result": { "relay": "admitted" } });
        rightkit_sidecar::write_json_line_flush(&mut host, &reply, LINE).unwrap();
        (asked.join().unwrap(), enrolment)
    });
    assert_eq!(result.unwrap(), "admitted");
    assert_eq!(enrolment.guest, who.public_key_hex());
}
