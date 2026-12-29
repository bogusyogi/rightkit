use super::*;

impl<S: SyncStore, V: Ed25519Verifier, B: BlobStore> SyncService<S, V, B> {
    pub(super) fn require_blobs(&self) -> Result<&B> {
        if !self.blobs.is_available() {
            return Err(ServerError::refused(
                503,
                "blob_store_unavailable",
                "this worker stores no files",
            ));
        }
        Ok(&self.blobs)
    }

    /// Add files stored before the ledger existed, once per account.
    pub(super) async fn ensure_backfilled(&self, scope: &Scope) -> Result<()> {
        let ledger = self.store.file_ledger();
        if ledger.is_backfilled(scope).await? {
            return Ok(());
        }
        let blobs = self.require_blobs()?;
        let prefix = format!("{}/{}/v2-files/", scope.app(), scope.account());
        let mut bulk = blobs.begin_bulk_list(&prefix).await?;
        loop {
            let page = blobs.next_bulk_page(&prefix, MAX_FILES, &mut bulk).await?;
            let files: Vec<LedgerFile> = page
                .objects
                .iter()
                .map(|o| LedgerFile {
                    app: scope.app().to_owned(),
                    account: scope.account().to_owned(),
                    id: o.key.strip_prefix(&prefix).unwrap_or(&o.key).to_owned(),
                    size: o.size,
                    sha256: None,
                    committed: true,
                    at: o.uploaded_ms,
                    expires_at: None,
                })
                .collect();
            ledger.backfill(scope, &files, !page.truncated).await?;
            if !page.truncated {
                return Ok(());
            }
        }
    }

    /// `GET /v2/files`. With `limit` or `cursor` in the query this answers one page and the
    /// cursor of the next; without either it answers every file, as older clients expect.
    pub(super) async fn list_files(
        &self,
        scope: &Scope,
        query: Option<&str>,
        now_ms: i64,
    ) -> Result<FileListResponse> {
        self.require_blobs()?;
        self.ensure_backfilled(scope).await?;
        let params = parse_query(query)?;
        let paged = params.contains_key("limit") || params.contains_key("cursor");
        let limit = match params.get("limit") {
            None => MAX_FILES,
            Some(raw) => raw
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=MAX_FILES).contains(n))
                .ok_or_else(|| ServerError::refused(400, "bad_query", "limit must be 1 to 1000"))?,
        };
        let mut after = params.get("cursor").cloned().unwrap_or_default();
        let mut files = Vec::new();
        loop {
            let mut rows = self
                .store
                .file_ledger()
                .page(scope, &after, now_ms, limit.saturating_add(1))
                .await?;
            let more = rows.len() > limit;
            rows.truncate(limit);
            if let Some(last) = rows.last() {
                after.clone_from(&last.id);
            }
            files.extend(rows.into_iter().map(|r| StoredFileSummary {
                id: r.id,
                size: r.size,
                uploaded: r.at,
            }));
            if paged || !more {
                return Ok(FileListResponse {
                    files,
                    cursor: (paged && more).then_some(after),
                });
            }
        }
    }

    /// Refuse a download of an expired file.
    pub async fn check_file_live(&self, scope: &Scope, id: &str, now_ms: i64) -> Result<()> {
        if self.config.file_class_ttl_ms.is_empty() {
            return Ok(());
        }
        let row = self.store.file_ledger().find(scope, id).await?;
        if row
            .and_then(|r| r.expires_at)
            .is_some_and(|at| at <= now_ms)
        {
            return Err(ServerError::refused(404, "file_missing", "no such file"));
        }
        Ok(())
    }

    /// Delete expired files and settle reservations older than an hour: keep the ones whose
    /// bytes arrived, free the rest. A few rows per run stay inside D1's statement budget.
    pub(super) async fn reconcile_files(&self, now_ms: i64) -> Result<()> {
        if !self.blobs.is_available() {
            return Ok(());
        }
        let ledger = self.store.file_ledger();
        let stale = now_ms.saturating_sub(RESERVATION_TTL_MS);
        for mut row in ledger.due(stale, now_ms, RECONCILE_BATCH).await? {
            let scope = Scope::for_authenticated_principal(&row.app, &row.account)?;
            let key = Self::file_key(&scope, &row.id);
            let expired = row.expires_at.is_some_and(|at| at <= now_ms);
            let head = if expired {
                None
            } else {
                self.blobs.head(&key).await?
            };
            match head {
                Some(head) => {
                    row.size = head.size;
                    row.sha256 = head.sha256.map(|h| hex_lower(&h));
                    row.at = head.uploaded_ms;
                    ledger.commit(&row).await?;
                }
                None => {
                    if expired {
                        self.blobs.delete_keys(&[key]).await?;
                    }
                    ledger.remove(&scope, &[row.id]).await?;
                }
            }
        }
        Ok(())
    }

    /// The log position every active device has confirmed with a checkpoint: `0` while any has
    /// confirmed nothing. Nothing is removed up to it yet: clients verify the log from its first
    /// entry, so compaction waits until they can verify a signed snapshot entry instead.
    pub async fn log_safe_point(&self, scope: &Scope) -> Result<u64> {
        let Some(roster) = self.store.load_roster(scope).await? else {
            return Ok(0);
        };
        let floors = self.store.load_floors(scope).await?;
        Ok(roster
            .active_ids()
            .iter()
            .map(|id| floors.get(id).copied().unwrap_or(0))
            .min()
            .unwrap_or(0))
    }

    /// `GET /v2/files/{id}`.
    pub(super) async fn get_file(&self, scope: &Scope, id: &str) -> Result<HttpResponse> {
        let blobs = self.require_blobs()?;
        let key = format!("{}/{}/v2-files/{id}", scope.app(), scope.account());
        let Some(bytes) = blobs.get(&key).await? else {
            return Err(ServerError::refused(404, "file_missing", "no such file"));
        };
        let len_str = bytes.len().to_string();
        Ok(HttpResponse {
            status: 200,
            headers: vec![
                (
                    "content-type".to_owned(),
                    "application/octet-stream".to_owned(),
                ),
                ("content-length".to_owned(), len_str),
                ("cache-control".to_owned(), "no-store".to_owned()),
                ("x-content-type-options".to_owned(), "nosniff".to_owned()),
            ],
            body: bytes,
        })
    }

    pub(super) fn file_caps(&self) -> FileCaps {
        FileCaps {
            bytes: self.config.file_cap_bytes,
            files: self.config.file_cap_count,
        }
    }

    /// Commit a stored blob, unless the account was erased while it was uploading (then the blob
    /// is deleted). Storage errors keep the blob, so a retry of the same id answers accurately.
    pub(super) async fn commit_file(
        &self,
        scope: &Scope,
        erase_cutoff_ms: i64,
        key: &str,
        file: &LedgerFile,
    ) -> Result<FileStoreResponse> {
        let erase_state = self.store.load_erase_state(scope).await?;
        let refusal = if erase_state.erased_at.is_some_and(|t| t >= erase_cutoff_ms) {
            Some(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            ))
        } else if erase_state.erase_pending {
            Some(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            ))
        } else {
            None
        };
        let ledger = self.store.file_ledger();
        if let Some(refusal) = refusal {
            let _ = self.blobs.delete_keys(&[key.to_owned()]).await;
            ledger.remove(scope, std::slice::from_ref(&file.id)).await?;
            return Err(refusal);
        }
        if !ledger.commit(file).await? {
            if !ledger.reserve(file, self.file_caps()).await? {
                let _ = self.blobs.delete_keys(&[key.to_owned()]).await;
                return Err(no_room());
            }
            ledger.commit(file).await?;
        }
        Ok(FileStoreResponse { stored: true })
    }

    /// `POST /v2/files/{id}` over any streaming or buffered [`BlobStore::PutSource`].
    pub(super) async fn put_file_stream(
        &self,
        scope: &Scope,
        erase_cutoff_ms: i64,
        id: &str,
        upload: FileUpload<B::PutSource>,
        now_ms: i64,
    ) -> Result<FileStoreResponse> {
        let FileUpload {
            declared_size,
            sha256,
            ttl_ms,
            source,
        } = upload;
        let blobs = self.require_blobs()?;
        self.ensure_backfilled(scope).await?;
        let ledger = self.store.file_ledger();
        let key = Self::file_key(scope, id);
        let file = LedgerFile {
            app: scope.app().to_owned(),
            account: scope.account().to_owned(),
            id: id.to_owned(),
            size: declared_size,
            sha256: Some(hex_lower(&sha256)),
            committed: true,
            at: now_ms,
            expires_at: ttl_ms.map(|ttl| now_ms.saturating_add(ttl)),
        };
        let other_bytes =
            || ServerError::refused(409, "file_exists", "other bytes are stored under that id");
        if let Some(existing) = blobs.head(&key).await? {
            let same = existing
                .sha256
                .as_ref()
                .is_some_and(|stored| constant_time_eq_32(stored, &sha256));
            if !same {
                return Err(other_bytes());
            }
            return self.commit_file(scope, erase_cutoff_ms, &key, &file).await;
        }

        if !ledger.reserve(&file, self.file_caps()).await? {
            return Err(no_room());
        }

        // Conditional put-if-absent: never overwrites an existing object on concurrent upload.
        let put = blobs
            .put_if_absent(&key, source, declared_size, &sha256, now_ms)
            .await;
        match put {
            Err(err) => {
                ledger.release(&file).await?;
                return Err(err);
            }
            Ok(PutBlobResult::AlreadyExists) => {
                let same = blobs
                    .head(&key)
                    .await?
                    .and_then(|h| h.sha256)
                    .is_some_and(|stored| constant_time_eq_32(&stored, &sha256));
                if !same {
                    ledger.release(&file).await?;
                    return Err(other_bytes());
                }
            }
            // These bytes are new under the key, so a committed row has lost its blob and
            // describes nothing: drop it, or the commit below would keep its size and expiry.
            Ok(PutBlobResult::Stored) => {
                if ledger.find(scope, id).await?.is_some_and(|r| r.committed) {
                    ledger.remove(scope, std::slice::from_ref(&file.id)).await?;
                }
            }
        }
        self.commit_file(scope, erase_cutoff_ms, &key, &file).await
    }

    /// `POST /v2/files/delete` `{ ids: [...] }`.
    pub(super) async fn delete_files_body(
        &self,
        scope: &Scope,
        body: &[u8],
    ) -> Result<FileDeleteResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let ids_arr = raw_body
            .as_object()
            .and_then(|obj| obj.get("ids"))
            .and_then(serde_json::Value::as_array);
        let Some(ids_val) = ids_arr else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "ids must name 1 to 1000 files",
            ));
        };
        if ids_val.is_empty() || ids_val.len() > MAX_FILES {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "ids must name 1 to 1000 files",
            ));
        }
        let prefix = format!("{}/{}/v2-files/", scope.app(), scope.account());
        let mut keys = Vec::with_capacity(ids_val.len());
        let mut ids = Vec::with_capacity(ids_val.len());
        for item in ids_val {
            let Some(id) = item
                .as_str()
                .filter(|s| decode_fixed_hex::<16>(s).is_some())
            else {
                return Err(ServerError::refused(
                    400,
                    "bad_request",
                    "ids must name 1 to 1000 files",
                ));
            };
            keys.push(format!("{prefix}{id}"));
            ids.push(id.to_owned());
        }
        let blobs = self.require_blobs()?;
        let _ = blobs.delete_keys(&keys).await?;
        self.store.file_ledger().remove(scope, &ids).await?;
        Ok(FileDeleteResponse {
            deleted: keys.len(),
        })
    }

    pub(super) async fn delete_blobs_by_prefix(&self, prefix: &str) -> Result<u64> {
        if !self.blobs.is_available() {
            return Ok(0);
        }
        let mut deleted = 0u64;
        let mut bulk = self.blobs.begin_bulk_list(prefix).await?;
        loop {
            let page = self
                .blobs
                .next_bulk_page(prefix, MAX_FILES, &mut bulk)
                .await?;
            if !page.objects.is_empty() {
                let keys: Vec<String> = page.objects.into_iter().map(|o| o.key).collect();
                let count = u64::try_from(keys.len()).unwrap_or(0);
                let _ = self.blobs.delete_keys(&keys).await?;
                deleted = deleted.saturating_add(count);
            }
            if !page.truncated {
                return Ok(deleted);
            }
        }
    }

    /// `DELETE /v1/sync/account` (idempotent account erase; `v2_deployment_owner` stays locked).
    pub(super) async fn erase_account(
        &self,
        scope: &Scope,
        now_ms: i64,
    ) -> Result<EraseAccountResponse> {
        // 1. Write erase marker + `erase_pending` generation token atomically first so old tokens
        //    are revoked immediately and concurrent erases cannot clear each other's pending guard.
        let erase_gen = self.store.mark_account_erased(scope, now_ms).await?;

        // 2. Delete all blobs under `{app}/{account}/` (paginated).
        let prefix = format!("{}/{}/", scope.app(), scope.account());
        let mut blobs = self.delete_blobs_by_prefix(&prefix).await?;

        // 3. Delete all account DB rows atomically (NEVER touching `v2_deployment_owner` or `erase_pending`).
        let counts = self.store.delete_account_rows(scope).await?;

        // 4. Sweep blobs a second time for any write that raced step 2.
        blobs = blobs.saturating_add(self.delete_blobs_by_prefix(&prefix).await?);

        // 5. Clear `erase_pending` ONLY if this erase generation is still the latest.
        self.store.clear_erase_pending(scope, erase_gen).await?;

        Ok(EraseAccountResponse {
            erased: EraseReport {
                records: counts.records,
                zones: counts.zones,
                blobs,
                log_ops: counts.log_ops,
            },
        })
    }
}
