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
#[path = "../../tests/private/native_authority_files.rs"]
mod tests;
