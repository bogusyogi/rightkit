use super::*;
use std::{cell::RefCell, io::Cursor, path::PathBuf};

use crate::{
    native_authority::{tests::Scratch, NativeAuthority, Scope},
    wire::{Answer, Carrier, WireServer},
    Action, DeviceKeys, FileStore, PairingProof, RosterEntry, SyncServer, TransportError,
    ZERO_HASH,
};

struct NativeFiles {
    store: RefCell<NativeAuthority>,
    who: DeviceScope,
}
fn transport(error: AuthorityError) -> TransportError {
    match error {
        AuthorityError::Refused {
            status: status @ (401 | 403),
            code,
        } => TransportError::Refused {
            code: crate::RefusalCode::Auth(status),
            message: code.into(),
        },
        AuthorityError::Refused { code, .. } => TransportError::Refused {
            code: crate::RefusalCode::Other(code.into()),
            message: code.into(),
        },
        _ => TransportError::Unavailable {
            retry_after_ms: None,
        },
    }
}
impl Carrier for NativeFiles {
    fn send(
        &self,
        post: bool,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> std::result::Result<Answer, TransportError> {
        Ok(self
            .store
            .borrow_mut()
            .answer_v2(&self.who.scope, post, path, body.as_deref()))
    }
    fn files(&self) -> Option<&dyn FileStore> {
        Some(self)
    }
}
fn expectation() -> TransportError {
    TransportError::Rejected("unexpected native file response".into())
}
impl NativeFiles {
    fn request<'a>(
        &self,
        post: bool,
        path: &'a str,
        body: Option<&'a mut dyn Read>,
        content_length: Option<u64>,
        sha256_hex: Option<&'a str>,
        read_limit: u64,
    ) -> std::result::Result<FileResponse, TransportError> {
        self.store
            .borrow_mut()
            .device_file_response(
                &self.who,
                FileRequest {
                    post,
                    path,
                    body,
                    content_length,
                    sha256_hex,
                    now_ms: 42,
                    read_limit,
                },
            )
            .map_err(transport)
    }
}
impl FileStore for NativeFiles {
    fn list(&self) -> std::result::Result<Vec<StoredFile>, TransportError> {
        #[derive(serde::Deserialize)]
        struct Listed {
            files: Vec<StoredFile>,
        }
        match self.request(false, "/v2/files", None, None, None, 0)? {
            FileResponse::Json(bytes) => serde_json::from_slice::<Listed>(&bytes)
                .map(|listed| listed.files)
                .map_err(|_| expectation()),
            _ => Err(expectation()),
        }
    }
    fn get(&self, id: &str, size: u64) -> std::result::Result<Vec<u8>, TransportError> {
        match self.request(false, &format!("/v2/files/{id}"), None, None, None, size)? {
            FileResponse::Sealed(mut stream) => {
                let mut out = Vec::new();
                stream
                    .read_to_end(&mut out)
                    .map_err(|e| transport(e.into()))?;
                Ok(out)
            }
            _ => Err(expectation()),
        }
    }
    fn put(
        &self,
        id: &str,
        sha256_hex: &str,
        sealed: Vec<u8>,
    ) -> std::result::Result<(), TransportError> {
        let len = sealed.len() as u64;
        let mut reader = Cursor::new(sealed);
        match self.request(
            true,
            &format!("/v2/files/{id}"),
            Some(&mut reader),
            Some(len),
            Some(sha256_hex),
            0,
        )? {
            FileResponse::Json(bytes) if bytes == br#"{"stored":true}"# => Ok(()),
            _ => Err(expectation()),
        }
    }
    fn delete(&self, ids: &[String]) -> std::result::Result<(), TransportError> {
        let mut reader = Cursor::new(
            serde_json::to_vec(&serde_json::json!({ "ids": ids })).map_err(|_| expectation())?,
        );
        match self.request(true, "/v2/files/delete", Some(&mut reader), None, None, 0)? {
            FileResponse::Json(bytes)
                if serde_json::from_slice::<serde_json::Value>(&bytes)
                    .is_ok_and(|v| v["deleted"] == ids.len()) =>
            {
                Ok(())
            }
            _ => Err(expectation()),
        }
    }
}
fn device() -> DeviceKeys {
    DeviceKeys::generate().unwrap()
}
fn host(path: PathBuf, app: &str, account: &str, keys: &DeviceKeys) -> WireServer<NativeFiles> {
    let result = WireServer::new(NativeFiles {
        store: RefCell::new(NativeAuthority::open(path).unwrap()),
        who: DeviceScope::for_authenticated_device(app, account, keys.id().clone()).unwrap(),
    });
    result
        .roster_append(&RosterEntry::bootstrap(account, keys))
        .unwrap();
    result
}
fn sha_hex(bytes: &[u8]) -> String {
    crate::codec::hex_encode(&crate::codec::sha256(bytes))
}
const ID: &str = "10000000000000000000000000000001";
const ID2: &str = "10000000000000000000000000000002";

#[test]
fn wire_file_contract_preserves_exact_opaque_bytes_across_restart() {
    let scratch = Scratch::new();
    let keys = device();
    let bytes = vec![123; CHUNK * 2 + 3];
    let digest = sha_hex(&bytes);
    {
        let client = host(scratch.db(), "rightpass", "synthetic-vault", &keys);
        let files = client.files().unwrap();
        files.put(ID, &digest, bytes.clone()).unwrap();
        files.put(ID, &digest, bytes.clone()).unwrap();
        assert_eq!(
            files.list().unwrap(),
            [StoredFile {
                id: ID.into(),
                size: bytes.len() as u64,
                uploaded: 42
            }]
        );
        let changed = vec![33; CHUNK];
        assert!(matches!(files.put(ID, &sha_hex(&changed), changed),
            Err(TransportError::Refused {code: crate::RefusalCode::Other(code), ..}) if code == "file_exists"));
    }
    let client = host(scratch.db(), "rightpass", "synthetic-vault", &keys);
    let files = client.files().unwrap();
    assert_eq!(files.get(ID, bytes.len() as u64).unwrap(), bytes);
    assert!(files.get(ID, bytes.len() as u64 - 1).is_err());
    for (app, account) in [
        ("rightpass", "other-synthetic"),
        ("other-app", "synthetic-vault"),
    ] {
        let other = host(scratch.db(), app, account, &device());
        let other_files = other.files().unwrap();
        assert!(other_files.list().unwrap().is_empty());
        assert!(other_files.get(ID, bytes.len() as u64).is_err());
        other_files.delete(&[ID.into()]).unwrap();
    }
    assert_eq!(files.get(ID, bytes.len() as u64).unwrap(), bytes);
    assert!(files.delete(&[ID.into(), "../invalid".into()]).is_err());
    assert_eq!(files.list().unwrap().len(), 1);
    files.delete(&[ID.into(), ID.into()]).unwrap();
    files.delete(&[ID.into()]).unwrap();
    assert!(files.list().unwrap().is_empty());
    // A new upload under the now-absent ID cannot run into old child chunks.
    let changed = vec![12; CHUNK + 2];
    files.put(ID, &sha_hex(&changed), changed.clone()).unwrap();
    assert_eq!(files.get(ID, changed.len() as u64).unwrap(), changed);
}

#[test]
fn failed_staging_and_account_limits_leave_no_partial_file() {
    let scratch = Scratch::new();
    let client = host(scratch.db(), "rightpass", "synthetic-vault", &device());
    let mut store = client.carrier.store.borrow_mut();
    let who = &client.carrier.who;
    let bytes = vec![129; CHUNK + 9];
    let digest = sha_hex(&bytes);
    let len = bytes.len() as u64;
    assert!(matches!(
        store.stage_file(who, ID, len + 1, &digest, &mut Cursor::new(&bytes)),
        Err(AuthorityError::Refused {
            code: "bad_file",
            ..
        })
    ));
    assert!(matches!(
        store.stage_file(who, ID, len - 1, &digest, &mut Cursor::new(&bytes)),
        Err(AuthorityError::Refused {
            code: "bad_file",
            ..
        })
    ));
    assert!(matches!(
        store.stage_file(who, ID, len, &"0".repeat(64), &mut Cursor::new(&bytes)),
        Err(AuthorityError::Refused {
            code: "bad_file",
            ..
        })
    ));
    assert!(matches!(
        store.stage_file(
            who,
            ID,
            MAX_FILE_BYTES + 1,
            &digest,
            &mut Cursor::new(&bytes)
        ),
        Err(AuthorityError::Refused {
            code: "body_too_large",
            ..
        })
    ));
    assert!(store.list_files(who).unwrap().is_empty());
    let staged = store
        .stage_file(who, ID, len, &digest, &mut Cursor::new(&bytes))
        .unwrap();
    store.set_file_quota_bytes(len);
    store.commit_file(who, staged, 11).unwrap();
    let second = store
        .stage_file(who, ID2, len, &digest, &mut Cursor::new(&bytes))
        .unwrap();
    assert!(matches!(
        store.commit_file(who, second, 12),
        Err(AuthorityError::Refused {
            code: "quota_exceeded",
            ..
        })
    ));
    assert_eq!(store.list_files(who).unwrap().len(), 1);
}

#[test]
fn staged_upload_is_bound_to_device_scope_and_revocation_fences_commit() {
    let scratch = Scratch::new();
    let root = device();
    let peer = device();
    let client = host(scratch.db(), "rightpass", "synthetic-vault", &root);
    let root_entry = RosterEntry::bootstrap("synthetic-vault", &root);
    let mut join = RosterEntry {
        suite: crate::hybrid::SUITE_HYBRID,
        account: "synthetic-vault".into(),
        seq: 2,
        prev_hash: root_entry.hash(),
        action: Action::Enroll,
        device: peer.id().clone(),
        sign_key: peer.sign_public(),
        enc_key: peer.enc_public(),
        signer: root.id().clone(),
        log_seq: 0,
        log_link: ZERO_HASH,
        pairing: Some(PairingProof {
            nonce_new: [9; 16],
            nonce_approver: [2; 16],
        }),
        signature: Vec::new(),
        subject_signature: Vec::new(),
    };
    join.countersign(&peer);
    join.sign(&root);
    client.roster_append(&join).unwrap();
    let peer_scope =
        DeviceScope::for_authenticated_device("rightpass", "synthetic-vault", peer.id().clone())
            .unwrap();
    let bytes = b"synthetic opaque attachment";
    let mut store = client.carrier.store.borrow_mut();
    let stage = |store: &mut NativeAuthority| {
        store
            .stage_file(
                &peer_scope,
                ID,
                bytes.len() as u64,
                &sha_hex(bytes),
                &mut Cursor::new(bytes),
            )
            .unwrap()
    };
    let staged = stage(&mut store);
    assert!(matches!(
        store.commit_file(&client.carrier.who, staged, 22),
        Err(AuthorityError::Refused {
            code: "staging_scope_mismatch",
            ..
        })
    ));
    let staged = stage(&mut store);
    let mut revoke = RosterEntry {
        suite: crate::hybrid::SUITE_HYBRID,
        seq: 3,
        prev_hash: join.hash(),
        action: Action::Revoke,
        pairing: None,
        signature: Vec::new(),
        subject_signature: Vec::new(),
        ..join
    };
    revoke.sign(&root);
    store
        .roster_append(&client.carrier.who.scope, &revoke)
        .unwrap();
    assert!(matches!(
        store.commit_file(&peer_scope, staged, 22),
        Err(AuthorityError::Refused {
            status: 401,
            code: "device_revoked"
        })
    ));
    assert!(store.list_files(&client.carrier.who).unwrap().is_empty());
    assert!(store.list_files(&peer_scope).is_err());
    let account_only = Scope::for_authenticated_principal("rightpass", "synthetic-vault").unwrap();
    assert_eq!(
        store
            .answer_v2(&account_only, false, "/v2/files", None)
            .status,
        404
    );
}

fn stored_leaf(store: &NativeAuthority, id: &str) -> PathBuf {
    let leaf: String = store.conn.query_row(
        "SELECT blob_name FROM sealed_file WHERE app='rightpass' AND account='synthetic-vault' AND id=?1",
        [id], |r| r.get(0),
    ).unwrap();
    store.blob_dir.join(leaf)
}

#[test]
fn v3_stores_only_metadata_in_sqlite_and_rejects_damaged_blob_bytes() {
    let scratch = Scratch::new();
    let keys = device();
    let client = host(scratch.db(), "rightpass", "synthetic-vault", &keys);
    let bytes = vec![27; CHUNK + 13];
    let files = client.files().unwrap();
    files.put(ID, &sha_hex(&bytes), bytes.clone()).unwrap();
    let path = {
        let store = client.carrier.store.borrow();
        let inline: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM sealed_chunk", [], |row| row.get(0))
            .unwrap();
        assert_eq!(inline, 0);
        stored_leaf(&store, ID)
    };
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::write(path, vec![17; bytes.len()]).unwrap();
    assert!(matches!(
        client
            .carrier
            .store
            .borrow_mut()
            .get_file(&client.carrier.who, ID, bytes.len() as u64),
        Err(AuthorityError::Corrupt)
    ));
}

#[test]
fn failed_metadata_commit_can_leave_only_an_unserved_reclaimable_blob() {
    let scratch = Scratch::new();
    let keys = device();
    let client = host(scratch.db(), "rightpass", "synthetic-vault", &keys);
    let files = client.files().unwrap();
    let bytes = vec![13; CHUNK + 23];
    files.put(ID, &sha_hex(&bytes), bytes.clone()).unwrap();
    client
        .carrier
        .store
        .borrow()
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER fail_commit BEFORE INSERT ON sealed_file
         BEGIN SELECT RAISE(ABORT,'synthetic file metadata failure'); END;",
        )
        .unwrap();
    assert!(files.put(ID2, &sha_hex(&bytes), bytes.clone()).is_err());
    assert_eq!(files.list().unwrap().len(), 1);
    assert!(files.get(ID2, bytes.len() as u64).is_err());
    let separate = client.carrier.store.borrow().blob_dir.join("operator-note");
    fs::write(&separate, b"not an authority blob").unwrap();
    drop(client);

    let client = host(scratch.db(), "rightpass", "synthetic-vault", &keys);
    let files = client.files().unwrap();
    assert_eq!(
        client
            .carrier
            .store
            .borrow_mut()
            .sweep_orphaned_file_blobs(1)
            .unwrap(),
        1
    );
    assert_eq!(fs::read(separate).unwrap(), b"not an authority blob");
    assert_eq!(files.get(ID, bytes.len() as u64).unwrap(), bytes);
    assert_eq!(
        client
            .carrier
            .store
            .borrow_mut()
            .sweep_orphaned_file_blobs(1)
            .unwrap(),
        0
    );
}

#[test]
fn maintenance_does_not_discard_another_handles_in_flight_stage() {
    let scratch = Scratch::new();
    let keys = device();
    let client = host(scratch.db(), "rightpass", "synthetic-vault", &keys);
    let mut other = NativeAuthority::open(scratch.db()).unwrap();
    let bytes = vec![93; CHUNK + 7];
    let mut reader = Cursor::new(&bytes);
    let who = &client.carrier.who;
    let mut store = client.carrier.store.borrow_mut();
    let staged = store
        .stage_file(who, ID, bytes.len() as u64, &sha_hex(&bytes), &mut reader)
        .unwrap();
    assert!(other.list_files(who).unwrap().is_empty());
    assert_eq!(other.sweep_orphaned_file_blobs(10).unwrap(), 0);
    store.commit_file(who, staged, 51).unwrap();
    assert_eq!(other.sweep_orphaned_file_blobs(10).unwrap(), 0);
    let mut sealed = other.get_file(who, ID, bytes.len() as u64).unwrap();
    let mut read = Vec::new();
    sealed.read_to_end(&mut read).unwrap();
    assert_eq!(bytes, read);
}

#[cfg(unix)]
#[test]
fn authority_refuses_a_symlinked_blob_directory_without_using_the_target() {
    let scratch = Scratch::new();
    let db = scratch.db();
    let target = db.with_file_name("unrelated-dir");
    fs::create_dir(&target).unwrap();
    let mut leaf = db.file_name().unwrap().to_os_string();
    leaf.push(".sealed-blobs");
    std::os::unix::fs::symlink(&target, db.with_file_name(leaf)).unwrap();
    assert!(matches!(
        NativeAuthority::open(db),
        Err(AuthorityError::Blob(_))
    ));
    assert_eq!(fs::read_dir(target).unwrap().count(), 0);
}

#[test]
fn v2_inline_file_survives_additive_migration_and_can_be_deleted() {
    let scratch = Scratch::new();
    let keys = device();
    let client = host(scratch.db(), "rightpass", "synthetic-vault", &keys);
    let bytes = [193, 0, 7, 64];
    {
        let store = client.carrier.store.borrow();
        store
            .conn
            .execute_batch(
                "DROP INDEX sealed_file_blob; ALTER TABLE sealed_file DROP COLUMN blob_name;
             PRAGMA user_version=2;",
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO sealed_file VALUES ('rightpass','synthetic-vault',?1,4,42,?2)",
                params![ID, &crate::codec::sha256(&bytes)[..]],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO sealed_chunk VALUES ('rightpass','synthetic-vault',?1,0,?2)",
                params![ID, &bytes[..]],
            )
            .unwrap();
    }
    drop(client);
    let client = host(scratch.db(), "rightpass", "synthetic-vault", &keys);
    let files = client.files().unwrap();
    assert_eq!(files.get(ID, 4).unwrap(), bytes);
    files.delete(&[ID.into()]).unwrap();
    assert!(files.get(ID, 4).is_err());
    files.put(ID, &sha_hex(&bytes), bytes.to_vec()).unwrap();
    assert_eq!(files.get(ID, 4).unwrap(), bytes);
    assert!(stored_leaf(&client.carrier.store.borrow(), ID).is_file());
}

#[test]
fn initial_authority_database_upgrades_without_losing_existing_roster() {
    let scratch = Scratch::new();
    let keys = device();
    let client = host(scratch.db(), "rightpass", "synthetic-vault", &keys);
    // Recreate the exact authority-v1 layout in a disposable DB (not a real vault).
    {
        let authority = client.carrier.store.borrow_mut();
        authority
            .conn
            .execute_batch("DROP TABLE sealed_chunk;DROP TABLE sealed_file;PRAGMA user_version=1;")
            .unwrap();
    }
    drop(client);
    let client = host(scratch.db(), "rightpass", "synthetic-vault", &keys);
    assert_eq!(
        client.roster_since(0).unwrap(),
        [RosterEntry::bootstrap("synthetic-vault", &keys)]
    );
    assert!(client.files().unwrap().list().unwrap().is_empty());
}
