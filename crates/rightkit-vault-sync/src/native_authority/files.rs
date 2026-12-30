//! The opaque attachment authority. Only a host-authenticated active device may use it.
//! No untrusted upload is read while holding a SQLite transaction. New ciphertext is published
//! durably before its short metadata commit; legacy inline chunks remain readable.

use rightkit_fs::atomic::AtomicWriter;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{ErrorKind, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use crate::{
    codec::{hex_decode, hex_encode, random_array},
    StoredFile,
};

use super::{
    from_sql_u64, params, read_roster, refused, sql_i64, AuthorityError, Connection, DeviceId,
    Hash, NativeAuthority, OptionalExtension, Result, Scope, TransactionBehavior, MAX_SEQUENCE,
};

const CHUNK: usize = 64 * 1024;
const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024 + 800 * 16;
const MAX_FILES: usize = 1_000;
const BLOB_PREFIX: &str = "blob-";

/// Obtain the device ID from a verified device session, never an account token or body/query field.
/// The authority separately checks that the device is still active at the point of each effect.
pub struct DeviceScope {
    scope: Scope,
    device: DeviceId,
}
impl DeviceScope {
    pub fn for_authenticated_device(app: &str, account: &str, device: DeviceId) -> Result<Self> {
        DeviceId::parse(device.as_str()).map_err(|_| refused(401, "device_token_needed"))?;
        Ok(Self {
            scope: Scope::for_authenticated_principal(app, account)?,
            device,
        })
    }
}

/// Verified opaque bytes in a private temporary file. Its lifetime bounds the staging lifetime.
/// Fields are private, including the file handle, so the bytes cannot be replaced by the caller.
pub struct StagedUpload {
    app: String,
    account: String,
    device: DeviceId,
    id: String,
    size: u64,
    digest: Hash,
    store: PathBuf,
    blob_name: String,
    file: AtomicWriter,
}

/// A verified file snapshot, after releasing the DB read transaction. The serving host can
/// set Content-Length from metadata, then stream. The file is not plaintext.
pub struct StagedDownload {
    pub info: StoredFile,
    file: File,
}
impl Read for StagedDownload {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.file.read(buf)
    }
}

impl NativeAuthority {
    /// Separate attachment ciphertext allowance for each app/account.
    pub fn set_file_quota_bytes(&mut self, bytes: u64) {
        self.file_quota_bytes = bytes;
    }

    /// Validate and stage the declared bytes off the DB writer lock. The network adapter must
    /// enforce request timeout and concurrent staging caps before handing it a network stream.
    pub fn stage_file(
        &mut self,
        who: &DeviceScope,
        id: &str,
        declared_len: u64,
        sha256_hex: &str,
        sealed: &mut dyn Read,
    ) -> Result<StagedUpload> {
        check_id(id)?;
        if declared_len == 0 {
            return Err(refused(400, "bad_request"));
        }
        if declared_len > MAX_FILE_BYTES {
            return Err(refused(413, "body_too_large"));
        }
        let digest: Hash = hex_decode(sha256_hex)
            .and_then(|raw| raw.try_into().ok())
            .ok_or_else(|| refused(400, "bad_request"))?;
        {
            let tx = self.conn.transaction()?;
            active(&tx, who)?;
            tx.commit()?;
        }
        let blob_name = format!(
            "{BLOB_PREFIX}{}",
            hex_encode(
                &random_array::<16>().map_err(|_| std::io::Error::other("blob ID unavailable"))?
            )
        );
        let mut file = AtomicWriter::create_new_private(&self.blob_dir.join(&blob_name))?;
        let mut remaining = declared_len;
        let mut hash = Sha256::new();
        let mut chunk = vec![0; CHUNK];
        while remaining > 0 {
            let len = remaining.min(CHUNK as u64) as usize;
            if let Err(err) = sealed.read_exact(&mut chunk[..len]) {
                return if err.kind() == ErrorKind::UnexpectedEof {
                    Err(refused(400, "bad_file"))
                } else {
                    Err(err.into())
                };
            }
            hash.update(&chunk[..len]);
            file.write_all(&chunk[..len])?;
            remaining -= len as u64;
        }
        if sealed.take(1).read(&mut chunk[..1])? != 0 || <Hash>::from(hash.finalize()) != digest {
            return Err(refused(400, "bad_file"));
        }
        Ok(StagedUpload {
            app: who.scope.app.clone(),
            account: who.scope.account.clone(),
            device: who.device.clone(),
            id: id.to_owned(),
            size: declared_len,
            digest,
            store: self.blob_dir.clone(),
            blob_name,
            file,
        })
    }

    /// Atomically commit the staged upload and enforce per-tenant capacity, including the retry
    /// case. The same device must still be active at the point this transaction commits.
    pub fn commit_file(
        &mut self,
        who: &DeviceScope,
        staged: StagedUpload,
        now_ms: u64,
    ) -> Result<()> {
        if now_ms > MAX_SEQUENCE {
            return Err(refused(400, "bad_request"));
        }
        if staged.store != self.blob_dir
            || (staged.app.as_str(), staged.account.as_str(), &staged.device)
                != (
                    who.scope.app.as_str(),
                    who.scope.account.as_str(),
                    &who.device,
                )
        {
            return Err(refused(403, "staging_scope_mismatch"));
        }
        let scope = &who.scope;
        let cap = self.file_quota_bytes;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        active(&tx, who)?;
        let existing = tx
            .query_row(
                "SELECT size,digest,blob_name FROM sealed_file WHERE app=?1 AND account=?2 AND id=?3",
                params![scope.app, scope.account, staged.id],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?, row.get::<_, Option<String>>(2)?)),
            )
            .optional()?;
        if let Some((size, digest, leaf)) = existing {
            if from_sql_u64(size)? != staged.size || digest.as_slice() != staged.digest.as_slice() {
                return Err(refused(409, "file_exists"));
            }
            if let Some(leaf) = leaf {
                checked_blob_path(&self.blob_dir, &leaf, staged.size)?;
            }
            tx.commit()?;
            return Ok(());
        }
        let (count, used): (i64, i64) = tx.query_row(
            "SELECT COUNT(*),COALESCE(SUM(size),0) FROM sealed_file WHERE app=?1 AND account=?2",
            params![scope.app, scope.account],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if from_sql_u64(count)? >= MAX_FILES as u64
            || from_sql_u64(used)?
                .checked_add(staged.size)
                .is_none_or(|total| total > cap)
        {
            return Err(refused(413, "quota_exceeded"));
        }
        // The stage was streamed/hashed without the SQLite lock. Only durable, exclusive
        // publication and one small row are left. A crash before commit can leave an orphan,
        // but a metadata row can never be committed ahead of the blob.
        staged.file.commit()?;
        tx.execute(
            "INSERT INTO sealed_file (app,account,id,size,uploaded,digest,blob_name)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                scope.app,
                scope.account,
                staged.id,
                sql_i64(staged.size)?,
                sql_i64(now_ms)?,
                &staged.digest[..],
                staged.blob_name
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_files(&mut self, who: &DeviceScope) -> Result<Vec<StoredFile>> {
        let scope = &who.scope;
        let tx = self.conn.transaction()?;
        active(&tx, who)?;
        let files = {
            let mut stmt = tx.prepare("SELECT id,size,uploaded FROM sealed_file WHERE app=?1 AND account=?2 ORDER BY id LIMIT 1000")?;
            let mut rows = stmt.query(params![scope.app, scope.account])?;
            let mut records = Vec::new();
            while let Some(row) = rows.next()? {
                records.push(StoredFile {
                    id: row.get(0)?,
                    size: from_sql_u64(row.get(1)?)?,
                    uploaded: from_sql_u64(row.get(2)?)?,
                });
            }
            records
        };
        tx.commit()?;
        Ok(files)
    }

    /// Take a verified private file snapshot without keeping SQLite open during a network download.
    /// The response reflects authorization at the snapshot transaction, not unbounded future access.
    pub fn get_file(
        &mut self,
        who: &DeviceScope,
        id: &str,
        max_bytes: u64,
    ) -> Result<StagedDownload> {
        check_id(id)?;
        let scope = &who.scope;
        // Serialize with logical delete until the file handle has been acquired. A published leaf
        // is never reused, so the verified bytes may be copied after releasing this lock.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        active(&tx, who)?;
        let (size, uploaded, digest, blob_name): (i64, i64, Vec<u8>, Option<String>) = tx.query_row(
            "SELECT size,uploaded,digest,blob_name FROM sealed_file WHERE app=?1 AND account=?2 AND id=?3",
            params![scope.app, scope.account, id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        ).optional()?.ok_or_else(|| refused(404, "file_missing"))?;
        let size = from_sql_u64(size)?;
        let uploaded = from_sql_u64(uploaded)?;
        if size > MAX_FILE_BYTES || size == 0 {
            return Err(AuthorityError::Corrupt);
        }
        if size > max_bytes {
            return Err(refused(413, "body_too_large"));
        }
        let info = StoredFile {
            id: id.to_owned(),
            size,
            uploaded,
        };
        if let Some(name) = blob_name {
            let path = checked_blob_path(&self.blob_dir, &name, size)?;
            let source = File::open(path).map_err(blob_read_error)?;
            tx.commit()?;
            return snapshot_blob(source, &self.blob_dir, info, &digest);
        }
        // Legacy v2 rows have a NULL blob name and a transactional inline snapshot.
        let mut file = tempfile::tempfile_in(&self.blob_dir)?;
        let mut hash = Sha256::new();
        let mut copied = 0u64;
        let mut expected = 0u64;
        {
            let mut stmt = tx.prepare(
                "SELECT ordinal,body FROM sealed_chunk WHERE app=?1 AND account=?2 AND id=?3 ORDER BY ordinal",
            )?;
            let mut rows = stmt.query(params![scope.app, scope.account, id])?;
            while let Some(row) = rows.next()? {
                let ordinal = from_sql_u64(row.get(0)?)?;
                let body_ref = row.get_ref(1)?;
                let bytes = body_ref.as_blob().map_err(|_| AuthorityError::Corrupt)?;
                let want = (size - copied).min(CHUNK as u64) as usize;
                if ordinal != expected || bytes.len() != want || bytes.is_empty() {
                    return Err(AuthorityError::Corrupt);
                }
                hash.update(bytes);
                file.write_all(bytes)?;
                copied += bytes.len() as u64;
                expected += 1;
            }
        }
        if copied != size || digest.as_slice() != <Hash>::from(hash.finalize()).as_slice() {
            return Err(AuthorityError::Corrupt);
        }
        file.seek(SeekFrom::Start(0))?;
        tx.commit()?;
        Ok(StagedDownload { info, file })
    }

    /// Atomically hide the named files and drop any legacy inline chunks. Retire external leaves
    /// only after the commit; names never get reused. Return the requested count, as v2 does.
    pub fn delete_files(&mut self, who: &DeviceScope, ids: &[String]) -> Result<usize> {
        if ids.is_empty() || ids.len() > MAX_FILES {
            return Err(refused(400, "bad_request"));
        }
        for id in ids {
            check_id(id).map_err(|_| refused(400, "bad_request"))?;
        }
        let unique = ids.iter().collect::<BTreeSet<_>>();
        let scope = &who.scope;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        active(&tx, who)?;
        let mut leaves = Vec::new();
        {
            let mut stmt = tx.prepare(
                "DELETE FROM sealed_file WHERE app=?1 AND account=?2 AND id=?3 RETURNING blob_name",
            )?;
            for id in unique {
                let leaf: Option<Option<String>> = stmt
                    .query_row(params![scope.app, scope.account, id], |row| row.get(0))
                    .optional()?;
                if let Some(Some(name)) = leaf {
                    check_blob_name(&name)?;
                    leaves.push(name);
                }
            }
        }
        tx.commit()?;
        for name in leaves {
            // The row is already deleted. An open reader or an interrupted unlink can leave an
            // orphan, never a visible attachment or a reason to imply that the delete rolled back.
            let _ = fs::remove_file(self.blob_dir.join(name));
        }
        Ok(ids.len())
    }

    /// Host-only maintenance: reclaim at most `max_removed` unreferenced published blobs.
    /// Not a protocol route. No stage names, unrelated files, directories, or links are touched.
    /// Call periodically outside request serving; pause uploads before separately pruning
    /// abandoned stages. The iterator does not retain a directory-sized list.
    pub fn sweep_orphaned_file_blobs(&mut self, max_removed: usize) -> Result<usize> {
        let mut removed = 0;
        for entry in fs::read_dir(&self.blob_dir)? {
            if removed == max_removed {
                break;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                Err(err) => return Err(err.into()),
            };
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|name| check_blob_name(name).is_ok()) else {
                continue;
            };
            match entry.file_type() {
                Ok(kind) if kind.is_file() => {}
                Ok(_) => continue,
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                Err(err) => return Err(err.into()),
            }
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let referenced: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sealed_file WHERE blob_name=?1)",
                [name],
                |row| row.get(0),
            )?;
            if !referenced {
                match fs::remove_file(entry.path()) {
                    Ok(()) => removed += 1,
                    Err(err) if err.kind() == ErrorKind::NotFound => {}
                    Err(err) => return Err(err.into()),
                }
            }
            tx.commit()?;
        }
        Ok(removed)
    }
}

fn check_blob_name(name: &str) -> Result<&str> {
    let id = name
        .strip_prefix(BLOB_PREFIX)
        .ok_or(AuthorityError::Corrupt)?;
    check_id(id).map_err(|_| AuthorityError::Corrupt)?;
    Ok(name)
}

fn checked_blob_path(root: &Path, name: &str, size: u64) -> Result<PathBuf> {
    let path = root.join(check_blob_name(name)?);
    let metadata = fs::symlink_metadata(&path).map_err(blob_read_error)?;
    if !metadata.is_file() || metadata.len() != size {
        return Err(AuthorityError::Corrupt);
    }
    Ok(path)
}

fn blob_read_error(err: std::io::Error) -> AuthorityError {
    if err.kind() == ErrorKind::NotFound {
        AuthorityError::Corrupt
    } else {
        err.into()
    }
}

fn snapshot_blob(
    mut source: File,
    root: &Path,
    info: StoredFile,
    digest: &[u8],
) -> Result<StagedDownload> {
    let mut file = tempfile::tempfile_in(root)?;
    let mut hash = Sha256::new();
    let mut left = info.size;
    let mut bytes = vec![0; CHUNK];
    while left > 0 {
        let len = left.min(CHUNK as u64) as usize;
        if let Err(err) = source.read_exact(&mut bytes[..len]) {
            return if err.kind() == ErrorKind::UnexpectedEof {
                Err(AuthorityError::Corrupt)
            } else {
                Err(err.into())
            };
        }
        hash.update(&bytes[..len]);
        file.write_all(&bytes[..len])?;
        left -= len as u64;
    }
    if source.read(&mut bytes[..1])? != 0 || digest != <Hash>::from(hash.finalize()).as_slice() {
        return Err(AuthorityError::Corrupt);
    }
    file.seek(SeekFrom::Start(0))?;
    Ok(StagedDownload { info, file })
}

fn active(db: &Connection, who: &DeviceScope) -> Result<()> {
    if read_roster(db, &who.scope)?.is_some_and(|roster| roster.is_active(&who.device)) {
        Ok(())
    } else {
        Err(refused(401, "device_revoked"))
    }
}
fn check_id(id: &str) -> Result<()> {
    if id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        Ok(())
    } else {
        Err(refused(404, "not_found"))
    }
}

/// Binary/JSON v2 file reply. The listener must set no-store, the binary MIME type and the
/// declared length for Sealed, without buffering the file in memory.
pub enum FileResponse {
    Json(Vec<u8>),
    Sealed(StagedDownload),
}

/// The trusted HTTP host provides an authenticated device, response cap and request timing.
/// For upload, content_length and sha256_hex are the existing v2 header values.
pub struct FileRequest<'a> {
    pub post: bool,
    pub path: &'a str,
    pub body: Option<&'a mut dyn Read>,
    pub content_length: Option<u64>,
    pub sha256_hex: Option<&'a str>,
    pub now_ms: u64,
    pub read_limit: u64,
}
impl NativeAuthority {
    /// File paths of the existing v2 protocol, deliberately separate from the account-scoped
    /// JSON adapter. The transport must not construct DeviceScope from untrusted request fields.
    pub fn device_file_response(
        &mut self,
        who: &DeviceScope,
        request: FileRequest<'_>,
    ) -> Result<FileResponse> {
        let FileRequest {
            post,
            path,
            body,
            content_length,
            sha256_hex,
            now_ms,
            read_limit,
        } = request;
        if path == "/v2/files" {
            if post {
                return Err(refused(405, "method_not_allowed"));
            }
            if body.is_some() {
                return Err(refused(400, "bad_request"));
            }
            return Ok(FileResponse::Json(serde_json::to_vec(
                &serde_json::json!({
                    "files": self.list_files(who)?,
                }),
            )?));
        }
        let name = path
            .strip_prefix("/v2/files/")
            .ok_or_else(|| refused(404, "not_found"))?;
        if name == "delete" {
            if !post {
                return Err(refused(405, "method_not_allowed"));
            }
            #[derive(serde::Deserialize)]
            struct Delete {
                ids: Vec<String>,
            }
            const DELETE_BODY_MAX: u64 = 40 * 1024;
            let input = body.ok_or_else(|| refused(400, "bad_request"))?;
            let mut bytes = Vec::new();
            input.take(DELETE_BODY_MAX + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > DELETE_BODY_MAX {
                return Err(refused(413, "body_too_large"));
            }
            let delete: Delete =
                serde_json::from_slice(&bytes).map_err(|_| refused(400, "bad_request"))?;
            let deleted = self.delete_files(who, &delete.ids)?;
            return Ok(FileResponse::Json(serde_json::to_vec(
                &serde_json::json!({ "deleted": deleted }),
            )?));
        }
        if post {
            let size = content_length.ok_or_else(|| refused(400, "bad_request"))?;
            let digest = sha256_hex.ok_or_else(|| refused(400, "bad_request"))?;
            let source = body.ok_or_else(|| refused(400, "bad_request"))?;
            let staged = self.stage_file(who, name, size, digest, source)?;
            self.commit_file(who, staged, now_ms)?;
            return Ok(FileResponse::Json(b"{\"stored\":true}".to_vec()));
        }
        if body.is_some() {
            return Err(refused(400, "bad_request"));
        }
        Ok(FileResponse::Sealed(self.get_file(who, name, read_limit)?))
    }
}

#[cfg(test)]
mod tests {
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
                serde_json::to_vec(&serde_json::json!({ "ids": ids }))
                    .map_err(|_| expectation())?,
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
        let peer_scope = DeviceScope::for_authenticated_device(
            "rightpass",
            "synthetic-vault",
            peer.id().clone(),
        )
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
        let account_only =
            Scope::for_authenticated_principal("rightpass", "synthetic-vault").unwrap();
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
                .execute_batch(
                    "DROP TABLE sealed_chunk;DROP TABLE sealed_file;PRAGMA user_version=1;",
                )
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
}
