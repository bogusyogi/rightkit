use super::*;
use crate::{
    checkpoint::CheckpointAt,
    wire::{Answer, Carrier, WireServer},
    AppendOutcome, DeviceKeys, OpDraft, PushOutcome, RefusalCode, SyncServer, TransportError,
};
use std::{
    cell::RefCell,
    fs,
    path::PathBuf,
    sync::{Arc, Barrier},
    thread,
};

pub(super) struct Scratch(PathBuf);
impl Scratch {
    pub(super) fn new() -> Self {
        let path = std::env::temp_dir()
            .join(crate::random_id("rp-native-authority-").expect("synthetic id"));
        fs::create_dir(&path).expect("fresh test directory");
        Self(path)
    }

    pub(super) fn db(&self) -> PathBuf {
        self.0.join("authority.sqlite")
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs real v2 JSON over the real authority; only the network and login are outside this fixture.
struct LocalV2 {
    db: RefCell<NativeAuthority>,
    scope: Scope,
}
impl Carrier for LocalV2 {
    fn send(
        &self,
        post: bool,
        path: &str,
        json: Option<Vec<u8>>,
    ) -> std::result::Result<Answer, TransportError> {
        Ok(self
            .db
            .borrow_mut()
            .answer_v2(&self.scope, post, path, json.as_deref()))
    }
}
fn client(path: PathBuf, app: &str, account: &str) -> WireServer<LocalV2> {
    WireServer::new(LocalV2 {
        db: RefCell::new(NativeAuthority::open(path).expect("authority DB")),
        scope: Scope::for_authenticated_principal(app, account).expect("synthetic principal"),
    })
}
fn op(keys: &DeviceKeys, counter: u64) -> SignedOp {
    SignedOp::create(
        keys,
        OpDraft {
            account: "synthetic-vault",
            counter,
            collection: "work",
            item: "opaque",
            parents: vec![],
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 1,
            ciphertext: vec![7, 0, 3, 22],
        },
    )
    .expect("signed synthetic operation")
}
fn checkpoint(
    keys: &DeviceKeys,
    root: &RosterEntry,
    counter: u64,
    seq: u64,
    link: Hash,
) -> SignedCheckpoint {
    SignedCheckpoint::create(
        keys,
        "synthetic-vault",
        CheckpointAt {
            counter,
            server_seq: seq,
            chain_link: link,
            roster_seq: 1,
            roster_hash: root.hash(),
            heads_digest: ZERO_HASH,
        },
    )
}

#[test]
fn v2_wire_reopens_and_retains_exact_ops_roster_and_checkpoint_floor() {
    let scratch = Scratch::new();
    let keys = DeviceKeys::generate().expect("synthetic device");
    let root = RosterEntry::bootstrap("synthetic-vault", &keys);
    let first = op(&keys, 1);
    let first_link = chain_link(&ZERO_HASH, 1, &first.envelope_hash());
    let cp = checkpoint(&keys, &root, 1, 1, first_link);
    {
        let host = client(scratch.db(), "rightpass", "synthetic-vault");
        assert_eq!(host.roster_append(&root).unwrap(), AppendOutcome::Appended);
        assert_eq!(
            host.ops_push(&[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: first.clone()
            }])
            .unwrap(),
            [PushOutcome::Accepted {
                server_seq: 1,
                link: first_link
            }],
        );
        host.checkpoint_put(&cp).unwrap();
    }
    let next = op(&keys, 2);
    let next_link = chain_link(&first_link, 2, &next.envelope_hash());
    {
        let host = client(scratch.db(), "rightpass", "synthetic-vault");
        assert_eq!(
            host.roster_since(0).unwrap().as_slice(),
            std::slice::from_ref(&root)
        );
        assert_eq!(
            host.roster_append(&root).unwrap(),
            AppendOutcome::AlreadyPresent
        );
        assert_eq!(
            host.checkpoints().unwrap().as_slice(),
            std::slice::from_ref(&cp)
        );
        host.checkpoint_put(&cp).unwrap();
        assert_eq!(
            host.ops_push(&[PushItem {
                seq: 7,
                prev_link: ZERO_HASH,
                op: first.clone()
            }])
            .unwrap(),
            [PushOutcome::Duplicate {
                server_seq: 1,
                link: first_link
            }],
        );
        assert_eq!(
            host.ops_push(&[PushItem {
                seq: 2,
                prev_link: first_link,
                op: next.clone()
            }])
            .unwrap(),
            [PushOutcome::Accepted {
                server_seq: 2,
                link: next_link
            }],
        );
        let older_position = checkpoint(&keys, &root, 2, 0, ZERO_HASH);
        assert!(matches!(host.checkpoint_put(&older_position),
            Err(TransportError::Refused {code: RefusalCode::Checkpoint(code), ..})
                if code == "checkpoint_regression"));
    }
    let host = client(scratch.db(), "rightpass", "synthetic-vault");
    let page1 = host.ops_since(0, 1, keys.id()).unwrap();
    assert_eq!(
        page1.ops,
        [ServerOp {
            server_seq: 1,
            op: first
        }]
    );
    assert_eq!(
        (page1.head_seq, page1.head_link, page1.prev_link),
        (2, next_link, ZERO_HASH)
    );
    assert_eq!((page1.floor, page1.account_floor, page1.more), (1, 1, true));
    let page2 = host.ops_since(1, 1, keys.id()).unwrap();
    assert_eq!(
        page2.ops,
        [ServerOp {
            server_seq: 2,
            op: next
        }]
    );
    assert_eq!((page2.prev_link, page2.more), (first_link, false));
    assert!(matches!(
        host.ops_since(3, 1, keys.id()),
        Err(TransportError::Refused {
            code: RefusalCode::CursorAhead,
            ..
        })
    ));

    for (app, account) in [
        ("rightpass", "another-synthetic"),
        ("heardright", "synthetic-vault"),
    ] {
        let other = client(scratch.db(), app, account);
        assert!(other.roster_since(0).unwrap().is_empty());
        assert!(other.checkpoints().unwrap().is_empty());
        let page = other.ops_since(0, 1, keys.id()).unwrap();
        assert!(page.ops.is_empty());
        assert_eq!(
            (page.head_seq, page.head_link, page.account_floor),
            (0, ZERO_HASH, 0)
        );
    }
}

#[test]
fn two_real_connections_admit_one_sequence_then_other_retries_at_next_head() {
    let scratch = Scratch::new();
    let keys = DeviceKeys::generate().unwrap();
    let root = RosterEntry::bootstrap("synthetic-vault", &keys);
    client(scratch.db(), "rightpass", "synthetic-vault")
        .roster_append(&root)
        .unwrap();
    let start = Arc::new(Barrier::new(2));
    let threads: Vec<_> = [op(&keys, 1), op(&keys, 2)]
        .into_iter()
        .map(|op| {
            let start = Arc::clone(&start);
            let path = scratch.db();
            thread::spawn(move || {
                start.wait();
                let host = client(path, "rightpass", "synthetic-vault");
                let result = host
                    .ops_push(&[PushItem {
                        seq: 1,
                        prev_link: ZERO_HASH,
                        op: op.clone(),
                    }])
                    .unwrap();
                (op, result)
            })
        })
        .collect();
    let accepted_and_rejected: Vec<_> =
        threads.into_iter().map(|job| job.join().unwrap()).collect();
    assert_eq!(
        accepted_and_rejected
            .iter()
            .filter(|(_, r)| matches!(r.as_slice(), [PushOutcome::Accepted { server_seq: 1, .. }]))
            .count(),
        1
    );
    let (retry, _) = accepted_and_rejected
        .into_iter()
        .find(|(_, r)| {
            matches!(
                r.as_slice(),
                [PushOutcome::Rejected {
                    code: RefusalCode::SeqTaken,
                    ..
                }]
            )
        })
        .expect("one stale writer");
    let host = client(scratch.db(), "rightpass", "synthetic-vault");
    let first = host.ops_since(0, 2, keys.id()).unwrap();
    let second = host
        .ops_push(&[PushItem {
            seq: 2,
            prev_link: first.head_link,
            op: retry.clone(),
        }])
        .unwrap();
    assert!(matches!(
        second.as_slice(),
        [PushOutcome::Accepted { server_seq: 2, .. }]
    ));
    let final_page = host.ops_since(0, 2, keys.id()).unwrap();
    assert_eq!(final_page.ops.len(), 2);
    assert_eq!(
        final_page.ops[1],
        ServerOp {
            server_seq: 2,
            op: retry
        }
    );
}

#[test]
fn quota_refusal_does_not_advance_verified_head() {
    let scratch = Scratch::new();
    let keys = DeviceKeys::generate().unwrap();
    let host = client(scratch.db(), "rightpass", "synthetic-vault");
    host.carrier.db.borrow_mut().set_log_quota_bytes(4);
    host.roster_append(&RosterEntry::bootstrap("synthetic-vault", &keys))
        .unwrap();
    let first = op(&keys, 1);
    let first_link = chain_link(&ZERO_HASH, 1, &first.envelope_hash());
    let next = op(&keys, 2);
    let next_link = chain_link(&first_link, 2, &next.envelope_hash());
    let answer = host
        .ops_push(&[
            PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: first,
            },
            PushItem {
                seq: 2,
                prev_link: first_link,
                op: next,
            },
            PushItem {
                seq: 3,
                prev_link: next_link,
                op: op(&keys, 3),
            },
        ])
        .unwrap();
    assert!(matches!(
        answer.as_slice(),
        [
            PushOutcome::Accepted { server_seq: 1, .. },
            PushOutcome::Rejected {
                code: RefusalCode::QuotaExceeded,
                ..
            },
            PushOutcome::Rejected {
                code: RefusalCode::SeqTaken,
                ..
            },
        ]
    ));
    assert_eq!(host.ops_since(0, 3, keys.id()).unwrap().head_seq, 1);
}

#[test]
fn native_bridge_refuses_an_unrelated_database_and_unsupported_routes() {
    let scratch = Scratch::new();
    let other = scratch.0.join("unrelated.sqlite");
    {
        let conn = Connection::open(&other).unwrap();
        conn.execute("CREATE TABLE unrelated (id INTEGER PRIMARY KEY)", [])
            .unwrap();
    }
    assert!(matches!(
        NativeAuthority::open(&other),
        Err(AuthorityError::Refused {
            status: 409,
            code: "wrong_database"
        })
    ));
    let mut store = NativeAuthority::open(scratch.db()).unwrap();
    let scope = Scope::for_authenticated_principal("rightpass", "synthetic-vault").unwrap();
    assert_eq!(
        store
            .answer_v2(&scope, true, "/v2/pair/open", Some(b"{}"))
            .status,
        404
    );
    assert_eq!(
        store
            .answer_v2(&scope, false, "/v2/sync/log?limit=0", None)
            .status,
        400
    );
}

#[test]
fn signed_revocation_survives_restart_and_refuses_a_fresh_write() {
    let scratch = Scratch::new();
    let owner = DeviceKeys::generate().unwrap();
    let peer = DeviceKeys::generate().unwrap();
    let root = RosterEntry::bootstrap("synthetic-vault", &owner);
    {
        let host = client(scratch.db(), "rightpass", "synthetic-vault");
        host.roster_append(&root).unwrap();
        let mut enrollment = RosterEntry {
            suite: crate::hybrid::SUITE_HYBRID,
            account: "synthetic-vault".into(),
            seq: 2,
            prev_hash: root.hash(),
            action: crate::Action::Enroll,
            device: peer.id().clone(),
            sign_key: peer.sign_public(),
            enc_key: peer.enc_public(),
            signer: owner.id().clone(),
            log_seq: 0,
            log_link: ZERO_HASH,
            pairing: Some(crate::PairingProof {
                nonce_new: [4; 16],
                nonce_approver: [5; 16],
            }),
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        enrollment.countersign(&peer);
        enrollment.sign(&owner);
        assert_eq!(
            host.roster_append(&enrollment).unwrap(),
            AppendOutcome::Appended
        );
        let first = op(&peer, 1);
        let link = chain_link(&ZERO_HASH, 1, &first.envelope_hash());
        assert!(matches!(
            host.ops_push(&[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: first
            }])
            .unwrap()
            .as_slice(),
            [PushOutcome::Accepted { server_seq: 1, .. }]
        ));
        let mut revoke = RosterEntry {
            suite: crate::hybrid::SUITE_HYBRID,
            seq: 3,
            prev_hash: enrollment.hash(),
            action: crate::Action::Revoke,
            log_seq: 1,
            log_link: link,
            pairing: None,
            signature: Vec::new(),
            subject_signature: Vec::new(),
            ..enrollment
        };
        revoke.sign(&owner);
        assert_eq!(
            host.roster_append(&revoke).unwrap(),
            AppendOutcome::Appended
        );
    }
    let host = client(scratch.db(), "rightpass", "synthetic-vault");
    let page = host.ops_since(0, 20, owner.id()).unwrap();
    assert_eq!(page.head_seq, 1);
    assert!(matches!(
        host.ops_push(&[PushItem {
            seq: 2,
            prev_link: page.head_link,
            op: op(&peer, 2)
        }])
        .unwrap()
        .as_slice(),
        [PushOutcome::Rejected {
            code: RefusalCode::DeviceRevoked,
            ..
        }]
    ));
    assert!(matches!(
        host.ops_since(0, 20, peer.id()),
        Err(TransportError::Refused {
            code: RefusalCode::DeviceRevoked,
            ..
        })
    ));
    assert_eq!(host.ops_since(1, 20, owner.id()).unwrap().head_seq, 1);
}

#[test]
fn mixed_push_matches_worker_order_without_advancing_on_refusal() {
    let scratch = Scratch::new();
    let keys = DeviceKeys::generate().unwrap();
    let host = client(scratch.db(), "rightpass", "synthetic-vault");
    host.roster_append(&RosterEntry::bootstrap("synthetic-vault", &keys))
        .unwrap();
    let first = op(&keys, 1);
    let first_link = chain_link(&ZERO_HASH, 1, &first.envelope_hash());
    host.ops_push(&[PushItem {
        seq: 1,
        prev_link: ZERO_HASH,
        op: first.clone(),
    }])
    .unwrap();
    let wrong_position = op(&keys, 2);
    let valid = op(&keys, 3);
    let valid_link = chain_link(&first_link, 2, &valid.envelope_hash());
    let mixed = host
        .ops_push(&[
            PushItem {
                seq: 8,
                prev_link: ZERO_HASH,
                op: wrong_position.clone(),
            },
            PushItem {
                seq: 8,
                prev_link: ZERO_HASH,
                op: first,
            },
            PushItem {
                seq: 2,
                prev_link: first_link,
                op: valid,
            },
            PushItem {
                seq: 3,
                prev_link: valid_link,
                op: wrong_position,
            },
        ])
        .unwrap();
    assert!(matches!(
        mixed.as_slice(),
        [
            PushOutcome::Rejected {
                code: RefusalCode::SeqTaken,
                ..
            },
            PushOutcome::Duplicate { server_seq: 1, .. },
            PushOutcome::Accepted { server_seq: 2, .. },
            PushOutcome::Rejected {
                code: RefusalCode::InvalidOp,
                ..
            },
        ]
    ));
    assert_eq!(host.ops_since(0, 20, keys.id()).unwrap().head_seq, 2);
}
