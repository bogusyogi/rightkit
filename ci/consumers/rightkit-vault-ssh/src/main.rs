// rightkit-vault-ssh 0.1.0 consumed outside the workspace. See README.md for what is and is not proved.
//
// Synthetic keys only (fixed seeds below). State: none. No socket, no process, no network, no file.
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ed25519_dalek::{Signer as _, SigningKey as EdSk, VerifyingKey as EdVk};
use p256::ecdsa::signature::Verifier as _;
use p256::ecdsa::{Signature as P256Sig, SigningKey as P256Sk, VerifyingKey as P256Vk};
use rightkit_vault_ssh as ssh;
use sha2::{Digest, Sha256};

// ---------- independent wire helpers (not the crate's) ----------

fn put_string(out: &mut Vec<u8>, b: &[u8]) {
    out.extend_from_slice(&(b.len() as u32).to_be_bytes());
    out.extend_from_slice(b);
}

fn frame(body: &[u8]) -> Vec<u8> {
    let mut v = (body.len() as u32).to_be_bytes().to_vec();
    v.extend_from_slice(body);
    v
}

struct Rd<'a>(&'a [u8]);

impl<'a> Rd<'a> {
    fn u8(&mut self) -> u8 {
        let b = self.0[0];
        self.0 = &self.0[1..];
        b
    }
    fn u32(&mut self) -> u32 {
        let v = u32::from_be_bytes([self.0[0], self.0[1], self.0[2], self.0[3]]);
        self.0 = &self.0[4..];
        v
    }
    fn string(&mut self) -> &'a [u8] {
        let n = self.u32() as usize;
        let s = &self.0[..n];
        self.0 = &self.0[n..];
        s
    }
}

fn split_frames(mut bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    while !bytes.is_empty() {
        let n = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        out.push(bytes[4..4 + n].to_vec());
        bytes = &bytes[4 + n..];
    }
    out
}

// ---------- request builders ----------

fn identities_request() -> Vec<u8> {
    vec![11]
}

fn sign_request(blob: &[u8], data: &[u8], flags: u32) -> Vec<u8> {
    let mut v = vec![13];
    put_string(&mut v, blob);
    put_string(&mut v, data);
    v.extend_from_slice(&flags.to_be_bytes());
    v
}

fn bind_request(
    host_blob: &[u8],
    session_id: &[u8],
    signature_wire: &[u8],
    forwarding: bool,
) -> Vec<u8> {
    let mut v = vec![27];
    put_string(&mut v, b"session-bind@openssh.com");
    put_string(&mut v, host_blob);
    put_string(&mut v, session_id);
    put_string(&mut v, signature_wire);
    v.push(u8::from(forwarding));
    v
}

fn ed_signature_wire(sig: &[u8; 64]) -> Vec<u8> {
    let mut v = Vec::new();
    put_string(&mut v, b"ssh-ed25519");
    put_string(&mut v, sig);
    v
}

fn userauth(
    session_id: &[u8],
    user: &str,
    service: &str,
    key_blob: &[u8],
    hostbound: Option<&[u8]>,
) -> Vec<u8> {
    let mut v = Vec::new();
    put_string(&mut v, session_id);
    v.push(50);
    put_string(&mut v, user.as_bytes());
    put_string(&mut v, service.as_bytes());
    put_string(
        &mut v,
        if hostbound.is_some() {
            b"publickey-hostbound-v00@openssh.com".as_slice()
        } else {
            b"publickey".as_slice()
        },
    );
    v.push(1);
    put_string(&mut v, b"ssh-ed25519");
    put_string(&mut v, key_blob);
    if let Some(host) = hostbound {
        put_string(&mut v, host);
    }
    v
}

// ---------- the engine's side: a synthetic key store, an approver, a clock ----------

#[derive(Clone)]
struct Stored {
    id: &'static str,
    public: Vec<u8>,
    secret: Vec<u8>,
    comment: &'static str,
    exposable: bool,
    constraints: ssh::KeyConstraints,
}

struct Store {
    keys: Vec<Stored>,
    locked: Arc<AtomicBool>,
}

impl ssh::KeySource for Store {
    fn keys(&self) -> Result<Vec<ssh::KeyEntry>, ssh::Refusal> {
        if self.locked.load(Ordering::SeqCst) {
            return Err(ssh::Refusal::Locked);
        }
        Ok(self
            .keys
            .iter()
            .map(|k| ssh::KeyEntry {
                key_id: k.id.to_string(),
                public_blob: k.public.clone(),
                comment: k.comment.to_string(),
                exposable: k.exposable,
                constraints: k.constraints.clone(),
            })
            .collect())
    }

    fn with_secret(
        &self,
        key_id: &str,
        f: &mut dyn FnMut(&[u8]) -> Result<ssh::Signature, ssh::Refusal>,
    ) -> Result<ssh::Signature, ssh::Refusal> {
        if self.locked.load(Ordering::SeqCst) {
            return Err(ssh::Refusal::Locked);
        }
        let key = self
            .keys
            .iter()
            .find(|k| k.id == key_id)
            .ok_or(ssh::Refusal::UnknownKey)?;
        f(&key.secret)
    }
}

struct Gate {
    outcome: Mutex<ssh::ApprovalOutcome>,
    prompts: Mutex<Vec<ssh::ApprovalPrompt>>,
}

struct GateRef(Arc<Gate>);

impl ssh::Approver for GateRef {
    fn approve(&self, prompt: &ssh::ApprovalPrompt) -> ssh::ApprovalOutcome {
        self.0.prompts.lock().expect("prompts").push(prompt.clone());
        *self.0.outcome.lock().expect("outcome")
    }
}

fn ed_key(seed: u8) -> (EdSk, Vec<u8>) {
    let sk = EdSk::from_bytes(&[seed; 32]);
    let blob = ssh::public_blob_ed25519(sk.verifying_key().as_bytes()).expect("blob");
    (sk, blob)
}

fn p256_key(byte: u8) -> (Vec<u8>, Vec<u8>) {
    let sk = P256Sk::from_slice(&[byte; 32]).expect("p256 scalar");
    let point = sk.verifying_key().to_sec1_point(false);
    let blob = ssh::public_blob_p256(point.as_bytes()).expect("blob");
    (vec![byte; 32], blob)
}

fn rsa_shaped_blob() -> Vec<u8> {
    let mut v = Vec::new();
    put_string(&mut v, b"ssh-rsa");
    put_string(&mut v, &[1, 0, 1]);
    put_string(
        &mut v,
        &[0x00, 0xC3, 0x5A, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77],
    );
    v
}

fn nistp384_shaped_blob() -> Vec<u8> {
    let mut v = Vec::new();
    put_string(&mut v, b"ecdsa-sha2-nistp384");
    put_string(&mut v, b"nistp384");
    put_string(&mut v, &[4u8; 97]);
    v
}

// ---------- checks ----------

fn run(signer: &dyn ssh::SshSigner, requests: &[Vec<u8>]) -> (Vec<Vec<u8>>, ssh::ServeStats) {
    let mut input = Vec::new();
    for r in requests {
        input.extend_from_slice(&frame(r));
    }
    let mut output = Vec::new();
    let stats = ssh::serve(
        &mut Cursor::new(input),
        &mut output,
        signer,
        &ssh::PeerInfo::default(),
        &ssh::Limits::default(),
    )
    .expect("serve ends cleanly");
    let replies = split_frames(&output);
    assert_eq!(replies.len(), requests.len(), "one reply per request");
    (replies, stats)
}

fn is_failure(reply: &[u8]) -> bool {
    reply == [5]
}

fn listed(reply: &[u8]) -> Vec<(Vec<u8>, String)> {
    let mut r = Rd(reply);
    assert_eq!(r.u8(), 12, "IDENTITIES_ANSWER");
    let n = r.u32();
    (0..n)
        .map(|_| {
            let blob = r.string().to_vec();
            let comment = String::from_utf8(r.string().to_vec()).expect("comment is text");
            (blob, comment)
        })
        .collect()
}

/// The signature wire string of a SIGN_RESPONSE, or None if the reply is not one.
fn sign_response(reply: &[u8]) -> Option<Vec<u8>> {
    if reply.first() != Some(&14) {
        return None;
    }
    let mut r = Rd(&reply[1..]);
    Some(r.string().to_vec())
}

fn assert_ed_verifies(blob: &[u8], data: &[u8], wire: &[u8]) {
    let mut pk = Rd(blob);
    assert_eq!(pk.string(), b"ssh-ed25519");
    let key: [u8; 32] = pk.string().try_into().expect("32-byte key");
    let vk = EdVk::from_bytes(&key).expect("valid point");
    let mut sw = Rd(wire);
    assert_eq!(sw.string(), b"ssh-ed25519");
    let sig: [u8; 64] = sw.string().try_into().expect("64-byte signature");
    vk.verify_strict(data, &ed25519_dalek::Signature::from_bytes(&sig))
        .expect("ed25519 signature verifies under the public key");
}

fn mpint_to_32(m: &[u8]) -> [u8; 32] {
    assert!(m.is_empty() || m[0] & 0x80 == 0, "mpint is non-negative");
    let m = if m.first() == Some(&0) { &m[1..] } else { m };
    assert!(m.len() <= 32);
    let mut out = [0u8; 32];
    out[32 - m.len()..].copy_from_slice(m);
    out
}

fn assert_p256_verifies(blob: &[u8], data: &[u8], wire: &[u8]) {
    let mut pk = Rd(blob);
    assert_eq!(pk.string(), b"ecdsa-sha2-nistp256");
    assert_eq!(pk.string(), b"nistp256");
    let vk = P256Vk::from_sec1_bytes(pk.string()).expect("valid point");
    let mut sw = Rd(wire);
    assert_eq!(sw.string(), b"ecdsa-sha2-nistp256");
    let mut inner = Rd(sw.string());
    let mut rs = [0u8; 64];
    rs[..32].copy_from_slice(&mpint_to_32(inner.string()));
    rs[32..].copy_from_slice(&mpint_to_32(inner.string()));
    let sig = P256Sig::from_slice(&rs).expect("signature");
    vk.verify(data, &sig)
        .expect("ecdsa signature verifies under the public key");
}

fn main() {
    let clock = Arc::new(AtomicU64::new(100));
    let locked = Arc::new(AtomicBool::new(false));

    // Host keys the "servers" sign session identifiers with.
    let (h1_sk, h1_blob) = ed_key(0x21);
    let (h2_sk, h2_blob) = ed_key(0x22);
    let h1_fp = ssh::fingerprint(&h1_blob);
    assert!(
        h1_fp.starts_with("SHA256:") && h1_fp.len() == 50,
        "fingerprint shape"
    );
    assert!(ssh::fingerprint_is_well_formed(&h1_fp));
    assert!(!ssh::fingerprint_is_well_formed("SHA256:short"));
    assert!(!ssh::fingerprint_is_well_formed(
        &h1_fp.replace("SHA256:", "MD5:")
    ));

    // The owner's keys.
    let (a_sk, a_blob) = ed_key(1);
    let (_b_sk, b_blob) = ed_key(2);
    let (_c_sk, c_blob) = ed_key(3);
    let (_e_sk, e_blob) = ed_key(4);
    let (_f_sk, f_blob) = ed_key(5);
    let (_x_sk, x_blob) = ed_key(7);
    let (d_secret, d_blob) = p256_key(0x11);
    let _ = &a_sk;

    let pinned = ssh::KeyConstraints {
        allowed_host_key_fingerprints: Some(vec![h1_fp.clone()]),
        require_session_bind: true,
        confirm_each_use: false,
        expires_at: None,
        allow_forwarded: false,
        sshsig_namespaces: Vec::new(),
    };
    let confirm = ssh::KeyConstraints {
        confirm_each_use: true,
        ..ssh::KeyConstraints::unconstrained()
    };
    let store = Store {
        locked: locked.clone(),
        keys: vec![
            Stored {
                id: "open",
                public: a_blob.clone(),
                secret: vec![1; 32],
                comment: "open key",
                exposable: true,
                constraints: ssh::KeyConstraints::unconstrained(),
            },
            Stored {
                id: "pinned",
                public: b_blob.clone(),
                secret: vec![2; 32],
                comment: "pinned key",
                exposable: true,
                constraints: pinned,
            },
            Stored {
                id: "hidden",
                public: c_blob.clone(),
                secret: vec![3; 32],
                comment: "hidden key",
                exposable: false,
                constraints: ssh::KeyConstraints::unconstrained(),
            },
            Stored {
                id: "p256",
                public: d_blob.clone(),
                secret: d_secret,
                comment: "p256 key",
                exposable: true,
                constraints: ssh::KeyConstraints::unconstrained(),
            },
            Stored {
                id: "soon",
                public: e_blob.clone(),
                secret: vec![4; 32],
                comment: "soon expired",
                exposable: true,
                constraints: ssh::KeyConstraints {
                    expires_at: Some(150),
                    ..ssh::KeyConstraints::unconstrained()
                },
            },
            Stored {
                id: "confirm",
                public: f_blob.clone(),
                secret: vec![5; 32],
                comment: "conf\nirm\x07",
                exposable: true,
                constraints: confirm,
            },
            Stored {
                id: "stale",
                public: x_blob.clone(),
                secret: vec![7; 32],
                comment: "stale key",
                exposable: true,
                constraints: ssh::KeyConstraints {
                    expires_at: Some(50),
                    ..ssh::KeyConstraints::unconstrained()
                },
            },
            Stored {
                id: "rsa",
                public: rsa_shaped_blob(),
                secret: vec![9; 32],
                comment: "rsa key",
                exposable: true,
                constraints: ssh::KeyConstraints::unconstrained(),
            },
        ],
    };
    let gate = Arc::new(Gate {
        outcome: Mutex::new(ssh::ApprovalOutcome::Denied),
        prompts: Mutex::new(Vec::new()),
    });
    let now = clock.clone();
    let signer = ssh::GuardedSigner::new(store, GateRef(gate.clone()))
        .with_clock(move || now.load(Ordering::SeqCst));
    let prompts = || gate.prompts.lock().expect("prompts").len();

    // 1. Identities: only exposable, unexpired, signable keys, with cleaned comments.
    let (replies, _) = run(&signer, &[identities_request()]);
    let ids = listed(&replies[0]);
    let blobs: Vec<&Vec<u8>> = ids.iter().map(|(b, _)| b).collect();
    for want in [&a_blob, &b_blob, &d_blob, &e_blob, &f_blob] {
        assert!(blobs.contains(&want), "an exposable key is listed");
    }
    for never in [&c_blob, &x_blob, &rsa_shaped_blob()] {
        assert!(
            !blobs.contains(&never),
            "hidden, expired and RSA keys are not listed"
        );
    }
    assert_eq!(ids.len(), 5, "exactly the five");
    let comment_of = |blob: &[u8]| {
        ids.iter()
            .find(|(b, _)| b == blob)
            .map(|(_, c)| c.clone())
            .expect("listed")
    };
    assert_eq!(comment_of(&a_blob), "open key");
    assert_eq!(
        comment_of(&f_blob),
        "conf?irm?",
        "control characters never reach the client"
    );
    let first_list = ids.clone();

    // 2. ed25519 and ecdsa signatures verify independently.
    let payload = b"synthetic payload to sign";
    let (replies, stats) = run(
        &signer,
        &[
            sign_request(&a_blob, payload, 0),
            sign_request(&d_blob, payload, 0),
        ],
    );
    assert_eq!(stats.signs_ok, 2);
    assert_ed_verifies(
        &a_blob,
        payload,
        &sign_response(&replies[0]).expect("ed25519 signed"),
    );
    assert_p256_verifies(
        &d_blob,
        payload,
        &sign_response(&replies[1]).expect("p256 signed"),
    );
    // A signature under one key does not verify under another.
    let wire = sign_response(&replies[0]).expect("signed");
    let other: [u8; 32] = *EdSk::from_bytes(&[9; 32]).verifying_key().as_bytes();
    let mut sw = Rd(&wire);
    sw.string();
    let sig: [u8; 64] = sw.string().try_into().expect("sig");
    assert!(EdVk::from_bytes(&other)
        .expect("vk")
        .verify_strict(payload, &ed25519_dalek::Signature::from_bytes(&sig))
        .is_err());

    // 3. Everything that would change the agent gets FAILURE, and the connection and the list are unchanged.
    let mut add = vec![17];
    put_string(&mut add, b"ssh-ed25519");
    put_string(&mut add, &[7; 32]);
    put_string(&mut add, &[8; 64]);
    put_string(&mut add, b"attacker key");
    let mut remove = vec![18];
    put_string(&mut remove, &a_blob);
    let mut lock = vec![22];
    put_string(&mut lock, b"password");
    let mut unlock = vec![23];
    put_string(&mut unlock, b"password");
    let mut unknown_ext = vec![27];
    put_string(&mut unknown_ext, b"query");
    let requests = vec![
        add,
        remove,
        vec![19],
        vec![20],
        vec![21],
        lock,
        unlock,
        vec![25],
        vec![26],
        unknown_ext,
        vec![99],
        vec![1],
        identities_request(),
    ];
    let (replies, stats) = run(&signer, &requests);
    let n = replies.len();
    for reply in &replies[..n - 1] {
        assert!(
            is_failure(reply),
            "every add, remove, lock, unlock and unknown request is FAILURE"
        );
    }
    assert_eq!(stats.mutations_refused, 9);
    assert_eq!(stats.binds_refused, 1, "an unknown extension");
    assert_eq!(stats.others_refused, 2);
    assert_eq!(
        listed(&replies[n - 1]),
        first_list,
        "the key list did not change"
    );

    // 4. Host-constrained key.
    let sid1 = [0xA1u8; 32];
    let sid2 = [0xA2u8; 32];
    let sid3 = [0xA3u8; 32];
    let sid9 = [0xA9u8; 32];
    let host1_sig = ed_signature_wire(&h1_sk.sign(&sid1).to_bytes());
    let data1 = userauth(&sid1, "alice", "ssh-connection", &b_blob, None);

    // 4a. no session-bind at all
    let (r, _) = run(&signer, &[sign_request(&b_blob, &data1, 0)]);
    assert!(
        is_failure(&r[0]),
        "unbound request for a host-constrained key is refused"
    );

    // 4b. bound to the allowed host: signs, and the signature verifies
    let (r, stats) = run(
        &signer,
        &[
            bind_request(&h1_blob, &sid1, &host1_sig, false),
            sign_request(&b_blob, &data1, 0),
        ],
    );
    assert_eq!(r[0], [6], "a valid bind is SUCCESS");
    assert_eq!(stats.binds_ok, 1);
    assert_ed_verifies(
        &b_blob,
        &data1,
        &sign_response(&r[1]).expect("bound request signs"),
    );

    // 4c. bound to a wrong host: the bind verifies, the policy refuses
    let host2_sig = ed_signature_wire(&h2_sk.sign(&sid2).to_bytes());
    let data2 = userauth(&sid2, "alice", "ssh-connection", &b_blob, None);
    let (r, _) = run(
        &signer,
        &[
            bind_request(&h2_blob, &sid2, &host2_sig, false),
            sign_request(&b_blob, &data2, 0),
        ],
    );
    assert_eq!(r[0], [6]);
    assert!(
        is_failure(&r[1]),
        "a key pinned to host 1 is refused for host 2"
    );

    // 4d. a bind whose signature is not the host key's: FAILURE, and no host is recorded
    let forged = ed_signature_wire(&h2_sk.sign(&sid3).to_bytes());
    let data3 = userauth(&sid3, "alice", "ssh-connection", &b_blob, None);
    let (r, stats) = run(
        &signer,
        &[
            bind_request(&h1_blob, &sid3, &forged, false),
            sign_request(&b_blob, &data3, 0),
        ],
    );
    assert!(
        is_failure(&r[0]),
        "a bind with the wrong host's signature is refused"
    );
    assert!(is_failure(&r[1]), "and the key stays unbound");
    assert_eq!(stats.binds_refused, 1);
    // the same signature over a different session identifier is also not a bind
    let (r, _) = run(&signer, &[bind_request(&h1_blob, &sid2, &host1_sig, false)]);
    assert!(
        is_failure(&r[0]),
        "a signature over another session identifier is not a bind"
    );

    // 4e. after a good bind: non-userauth data, an unbound session, and another key embedded are all refused
    let (r, _) = run(
        &signer,
        &[
            bind_request(&h1_blob, &sid1, &host1_sig, false),
            sign_request(&b_blob, b"not a userauth request", 0),
            sign_request(
                &b_blob,
                &userauth(&sid9, "alice", "ssh-connection", &b_blob, None),
                0,
            ),
            sign_request(
                &b_blob,
                &userauth(&sid1, "alice", "ssh-connection", &a_blob, None),
                0,
            ),
            sign_request(
                &b_blob,
                &userauth(
                    &sid1,
                    "alice",
                    "ssh-connection",
                    &b_blob,
                    Some(h2_blob.as_slice()),
                ),
                0,
            ),
            sign_request(
                &b_blob,
                &userauth(
                    &sid1,
                    "alice",
                    "ssh-connection",
                    &b_blob,
                    Some(h1_blob.as_slice()),
                ),
                0,
            ),
        ],
    );
    assert_eq!(r[0], [6]);
    assert!(
        is_failure(&r[1]),
        "data that is not a user-authentication request cannot satisfy a host constraint"
    );
    assert!(
        is_failure(&r[2]),
        "a session this connection never bound is refused"
    );
    assert!(is_failure(&r[3]), "data that names another key is refused");
    assert!(
        is_failure(&r[4]),
        "a host-bound hostkey that contradicts the bind is refused"
    );
    let hostbound = userauth(
        &sid1,
        "alice",
        "ssh-connection",
        &b_blob,
        Some(h1_blob.as_slice()),
    );
    assert_ed_verifies(
        &b_blob,
        &hostbound,
        &sign_response(&r[5]).expect("matching host-bound data signs"),
    );

    // 4f. an unconstrained key: an old client that never binds still works; one that binds and then asks about
    // another session does not.
    let open_data = userauth(&sid9, "bob", "ssh-connection", &a_blob, None);
    let (r, _) = run(&signer, &[sign_request(&a_blob, &open_data, 0)]);
    assert!(
        sign_response(&r[0]).is_some(),
        "an unbound request for an unconstrained key is signed"
    );
    let (r, _) = run(
        &signer,
        &[
            bind_request(&h1_blob, &sid1, &host1_sig, false),
            sign_request(&a_blob, &open_data, 0),
        ],
    );
    assert!(
        is_failure(&r[1]),
        "a connection that bound other sessions cannot sign for an unbound one"
    );

    // 4g. forwarded agent: refused unless the key allows it
    let fwd_sig = ed_signature_wire(&h1_sk.sign(&sid1).to_bytes());
    let (r, _) = run(
        &signer,
        &[
            bind_request(&h1_blob, &sid1, &fwd_sig, true),
            sign_request(&b_blob, &data1, 0),
        ],
    );
    assert_eq!(r[0], [6]);
    assert!(
        is_failure(&r[1]),
        "a forwarded hop is refused for a key that does not allow forwarding"
    );

    // 4h. none of the refusals above reached the owner
    assert_eq!(
        prompts(),
        0,
        "policy refusals never become approval prompts"
    );

    // 5. Bounds.
    let mut output = Vec::new();
    let mut input = 1_000_000u32.to_be_bytes().to_vec();
    input.extend_from_slice(&[0u8; 16]);
    let result = ssh::serve(
        &mut Cursor::new(input),
        &mut output,
        &signer,
        &ssh::PeerInfo::default(),
        &ssh::Limits::default(),
    );
    assert_eq!(
        result.expect_err("oversize ends the connection"),
        ssh::ServeError::Oversize {
            declared: 1_000_000
        }
    );
    assert_eq!(output, [0, 0, 0, 1, 5], "FAILURE is the only thing written");
    let big = vec![0u8; 40_000];
    let (r, _) = run(
        &signer,
        &[sign_request(&a_blob, &big, 0), identities_request()],
    );
    assert!(is_failure(&r[0]), "sign data over the limit is refused");
    assert_eq!(listed(&r[1]), first_list, "and the connection continues");
    let mut output = Vec::new();
    let mut input = 10u32.to_be_bytes().to_vec();
    input.extend_from_slice(&[11, 0, 0]);
    let result = ssh::serve(
        &mut Cursor::new(input),
        &mut output,
        &signer,
        &ssh::PeerInfo::default(),
        &ssh::Limits::default(),
    );
    assert_eq!(result.expect_err("truncated"), ssh::ServeError::Truncated);
    let mut output = Vec::new();
    let result = ssh::serve(
        &mut Cursor::new(vec![0, 0, 0, 0]),
        &mut output,
        &signer,
        &ssh::PeerInfo::default(),
        &ssh::Limits::default(),
    );
    assert_eq!(result.expect_err("empty frame"), ssh::ServeError::Empty);

    // 6. RSA and flags.
    let (r, _) = run(
        &signer,
        &[
            sign_request(&rsa_shaped_blob(), b"x", 0),
            sign_request(&rsa_shaped_blob(), b"x", 2),
            sign_request(&nistp384_shaped_blob(), b"x", 0),
            sign_request(&a_blob, b"x", 2),
            sign_request(&a_blob, b"x", 4),
            sign_request(&a_blob, b"x", 1),
            sign_request(&c_blob, b"x", 0),
            sign_request(&x_blob, b"x", 0),
        ],
    );
    for (i, reply) in r.iter().enumerate() {
        assert!(
            is_failure(reply),
            "request {i}: RSA, other curves, flags, hidden and expired keys are refused"
        );
    }

    // 7. Confirm each use.
    let confirm_data = userauth(&sid9, "alice", "ssh-connection", &f_blob, None);
    let before = prompts();
    let (r, _) = run(&signer, &[sign_request(&f_blob, &confirm_data, 0)]);
    assert!(is_failure(&r[0]), "denied");
    assert_eq!(prompts(), before + 1, "one prompt per request");
    {
        let all = gate.prompts.lock().expect("prompts");
        let p = all.last().expect("prompt");
        assert_eq!(p.key_id, "confirm");
        assert_eq!(p.key_fingerprint, ssh::fingerprint(&f_blob));
        assert!(
            p.host_key_fingerprint.is_none() && !p.session_bound,
            "unbound: no host is claimed"
        );
        let claim = p
            .claimed
            .as_ref()
            .expect("claimed user-authentication fields");
        assert_eq!(
            (claim.username.as_str(), claim.service.as_str()),
            ("alice", "ssh-connection")
        );
        let digest = Sha256::digest(&confirm_data);
        let expected: &[u8] = AsRef::<[u8]>::as_ref(&digest);
        assert_eq!(
            &p.data_sha256[..],
            expected,
            "the prompt carries the digest of the exact data"
        );
    }
    for outcome in [
        ssh::ApprovalOutcome::TimedOut,
        ssh::ApprovalOutcome::Unavailable,
    ] {
        *gate.outcome.lock().expect("outcome") = outcome;
        let (r, _) = run(&signer, &[sign_request(&f_blob, &confirm_data, 0)]);
        assert!(
            is_failure(&r[0]),
            "timed out and unavailable are not approval"
        );
    }
    *gate.outcome.lock().expect("outcome") = ssh::ApprovalOutcome::Approved;
    let (r, _) = run(&signer, &[sign_request(&f_blob, &confirm_data, 0)]);
    assert_ed_verifies(
        &f_blob,
        &confirm_data,
        &sign_response(&r[0]).expect("approved signs"),
    );
    // A key that is pinned and wrongly bound never prompts, even with an approver that would say yes.
    let p_before = prompts();
    let (r, _) = run(
        &signer,
        &[
            bind_request(&h2_blob, &sid2, &host2_sig, false),
            sign_request(&b_blob, &data2, 0),
        ],
    );
    assert!(is_failure(&r[1]));
    assert_eq!(prompts(), p_before);

    // 8. Expiry and lock.
    let (r, _) = run(&signer, &[sign_request(&e_blob, payload, 0)]);
    assert_ed_verifies(
        &e_blob,
        payload,
        &sign_response(&r[0]).expect("before expiry"),
    );
    clock.store(150, Ordering::SeqCst);
    let (r, _) = run(
        &signer,
        &[identities_request(), sign_request(&e_blob, payload, 0)],
    );
    assert_eq!(listed(&r[0]).len(), 4, "an expired key leaves the list");
    assert!(is_failure(&r[1]), "and cannot sign");
    let ctx = ssh::SignContext {
        host_key_fingerprint: None,
        session_id: None,
        forwarded: false,
        client: ssh::PeerInfo::default(),
        claimed: None,
        kind: ssh::RequestKind::SessionAuth,
    };
    assert_eq!(
        ssh::SshSigner::sign(&signer, "soon", payload, 0, &ctx).expect_err("expired"),
        ssh::Refusal::Expired
    );
    assert_eq!(
        ssh::SshSigner::sign(&signer, "hidden", payload, 0, &ctx).expect_err("not exposable"),
        ssh::Refusal::UnknownKey
    );
    locked.store(true, Ordering::SeqCst);
    let (r, _) = run(
        &signer,
        &[identities_request(), sign_request(&a_blob, payload, 0)],
    );
    assert!(listed(&r[0]).is_empty(), "a locked vault lists nothing");
    assert!(is_failure(&r[1]), "and signs nothing");
    locked.store(false, Ordering::SeqCst);

    // 9. The signing helper refuses a secret that is not the key's.
    assert_eq!(
        ssh::sign_with(&a_blob, &[2; 32], b"x").expect_err("wrong secret"),
        ssh::Refusal::KeyMaterial
    );
    assert_eq!(
        ssh::sign_with(&a_blob, &[1; 31], b"x").expect_err("short secret"),
        ssh::Refusal::KeyMaterial
    );
    assert_eq!(
        ssh::sign_with(&d_blob, &[0x12; 32], b"x").expect_err("wrong scalar"),
        ssh::Refusal::KeyMaterial
    );
    assert_eq!(
        ssh::sign_with(&rsa_shaped_blob(), &[1; 32], b"x").expect_err("rsa"),
        ssh::Refusal::UnsupportedAlgorithm
    );
    assert!(ssh::sign_with(&a_blob, &[1; 32], b"x").is_ok());

    // 10. The constraint decision on its own: defaults are strict, an empty host list allows no host.
    let strict = ssh::KeyConstraints::default();
    assert!(strict.require_session_bind && strict.confirm_each_use && !strict.allow_forwarded);
    let bound = ssh::SignContext {
        host_key_fingerprint: Some(h1_fp.clone()),
        session_id: Some(sid1.to_vec()),
        ..ctx.clone()
    };
    let none_allowed = ssh::KeyConstraints {
        allowed_host_key_fingerprints: Some(vec![]),
        confirm_each_use: false,
        ..strict.clone()
    };
    assert_eq!(
        ssh::decide(&none_allowed, &bound, 0),
        ssh::Decision::Refuse(ssh::Refusal::HostNotAllowed)
    );
    assert_eq!(
        ssh::decide(&strict, &ctx, 0),
        ssh::Decision::Refuse(ssh::Refusal::SessionBindRequired)
    );
    assert_eq!(ssh::decide(&strict, &bound, 0), ssh::Decision::Confirm);

    println!("rightkit-vault-ssh consumer: all checks passed");
}
