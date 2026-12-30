use super::*;

impl<S: SyncStore, V: Ed25519Verifier, B: BlobStore> SyncService<S, V, B> {
    pub(super) async fn v1_row_to_wire(&self, row: &StoredV1Record) -> Result<WireRecord> {
        let enc = if let Some(inline) = &row.enc {
            Some(BASE64.encode(inline))
        } else if let Some(key) = &row.r2_key {
            if !self.blobs.is_available() {
                return Err(ServerError::refused(
                    500,
                    "blob_missing",
                    "stored body is unavailable",
                ));
            }
            let Some(bytes) = self.blobs.get(key).await? else {
                return Err(ServerError::refused(
                    500,
                    "blob_missing",
                    "stored body is unavailable",
                ));
            };
            Some(BASE64.encode(&bytes))
        } else {
            None
        };
        Ok(WireRecord {
            name: row.name.clone(),
            record_type: row.record_type.clone(),
            seq: row.seq,
            change_tag: row.version.to_string(),
            updated_at: row.updated_at,
            deleted_at: row.deleted_at,
            enc,
        })
    }

    /// `POST /v1/sync/zones/{zone}` (idempotent zone prepare).
    pub(super) async fn prepare_zone_route(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        zone: &str,
        now_ms: i64,
    ) -> Result<ZonePrepareResponse> {
        match self
            .store
            .prepare_zone(scope, caller, zone, MAX_ZONES_PER_ACCOUNT, now_ms)
            .await?
        {
            PrepareZoneResult::Created => Ok(ZonePrepareResponse {
                zone: zone.to_owned(),
                created: true,
            }),
            PrepareZoneResult::AlreadyExists => Ok(ZonePrepareResponse {
                zone: zone.to_owned(),
                created: false,
            }),
            PrepareZoneResult::ZoneLimit => Err(ServerError::refused(
                403,
                "zone_limit",
                "at most 16 zones per account",
            )),
            PrepareZoneResult::TokenRevoked => Err(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            )),
            PrepareZoneResult::EraseInProgress => Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            )),
            PrepareZoneResult::DeviceRevoked => Err(ServerError::refused(
                401,
                "device_revoked",
                "device was revoked; sign in again",
            )),
            PrepareZoneResult::DeviceTokenNeeded => Err(ServerError::refused(
                401,
                "device_token_needed",
                "device token required once a device is enrolled",
            )),
        }
    }

    /// `GET /v1/sync/zones/{zone}/changes?since=&limit=`.
    pub(super) async fn fetch_zone_changes(
        &self,
        scope: &Scope,
        zone: &str,
        query: Option<&str>,
    ) -> Result<ZoneChangesResponse> {
        let params = parse_query(query)?;
        let limit = parse_v1_changes_limit(params.get("limit").map(String::as_str))?;
        let (since, malformed_cursor) =
            parse_v1_changes_since(params.get("since").map(String::as_str));

        let fetch_limit = limit.saturating_add(1);
        let Some((info, rows)) = self
            .store
            .fetch_zone_changes(scope, zone, since, fetch_limit)
            .await?
        else {
            return Err(ServerError::refused(
                404,
                "zone_missing",
                "zone does not exist; call prepare first",
            ));
        };
        if malformed_cursor || since > info.last_seq || (since != 0 && since < info.floor_seq) {
            return Err(ServerError::refused(
                410,
                "token_expired",
                "cursor is no longer valid; replay from the start",
            ));
        }

        let mut more = rows.len() > limit;
        let mut page: Vec<StoredV1Record> = Vec::new();
        let mut bytes = 0usize;
        for row in rows.into_iter().take(limit) {
            let row_bytes = usize::try_from(row.size_bytes).unwrap_or(usize::MAX);
            if !page.is_empty() && bytes.saturating_add(row_bytes) > PAGE_BYTE_BUDGET {
                more = true;
                break;
            }
            bytes = bytes.saturating_add(row_bytes);
            page.push(row);
        }

        let last_seq_included = page.last().map(|r| r.seq);
        let mut records = Vec::with_capacity(page.len());
        for row in &page {
            records.push(self.v1_row_to_wire(row).await?);
        }
        let new_token = match (more, last_seq_included) {
            (true, Some(seq)) => seq,
            _ => info.last_seq,
        };
        Ok(ZoneChangesResponse {
            records,
            deleted_record_names: Vec::new(),
            new_token: new_token.to_string(),
            more_coming: more,
        })
    }

    /// `GET /v1/sync/zones/{zone}/records/{name}`.
    pub(super) async fn fetch_zone_record(
        &self,
        scope: &Scope,
        zone: &str,
        name: &str,
    ) -> Result<ZoneRecordResponse> {
        let Some((_, row_opt)) = self.store.fetch_zone_record(scope, zone, name).await? else {
            return Err(ServerError::refused(
                404,
                "zone_missing",
                "zone does not exist; call prepare first",
            ));
        };
        let record = match row_opt {
            Some(row) => Some(self.v1_row_to_wire(&row).await?),
            None => None,
        };
        Ok(ZoneRecordResponse { record })
    }

    pub(super) async fn rollback_v1_blobs(&self, staged: &[StagedV1Write]) {
        let keys: Vec<String> = staged
            .iter()
            .filter(|w| w.newly_put)
            .filter_map(|w| w.write.r2_key.clone())
            .collect();
        if !keys.is_empty() && self.blobs.is_available() {
            let _ = self.blobs.delete_keys(&keys).await;
        }
    }

    /// `POST /v1/sync/zones/{zone}/save`.
    pub(super) async fn save_zone_records(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        zone: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<ZoneSaveResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(obj) = raw_body.as_object() else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be an object",
            ));
        };
        let policy = match obj.get("policy").and_then(serde_json::Value::as_str) {
            Some("overwrite") => ZoneSavePolicy::Overwrite,
            Some("if_server_unchanged") => ZoneSavePolicy::IfServerUnchanged,
            _ => {
                return Err(ServerError::refused(
                    400,
                    "bad_policy",
                    "policy must be \"overwrite\" or \"if_server_unchanged\"",
                ))
            }
        };
        let Some(raw_records) = obj.get("records").and_then(serde_json::Value::as_array) else {
            return Err(ServerError::refused(
                400,
                "bad_batch",
                "records must be an array",
            ));
        };
        let max_records = self.config.effective_max_push_ops();
        if raw_records.len() > max_records {
            return Err(ServerError::refused(
                400,
                "bad_batch",
                "records exceeds max_save_records",
            ));
        }

        // Admission charged cost 1; charge the remaining (len - 1) units so total cost matches len.
        if raw_records.len() > 1 {
            let extra = u64::try_from(raw_records.len().saturating_sub(1))
                .map_err(|_| ServerError::Corrupt)?;
            let count = self
                .store
                .charge_rate_limit(scope, rate_window_start(now_ms), extra)
                .await?;
            if count > self.config.rate_limit_per_minute {
                return Err(ServerError::RateLimited {
                    retry_after_s: retry_after_seconds(now_ms),
                });
            }
        }

        let parsed: Vec<ParsedV1Record> =
            raw_records.iter().map(parse_incoming_v1_record).collect();
        let valid_names: Vec<String> = parsed
            .iter()
            .filter_map(|p| match p {
                ParsedV1Record::Valid(item) => Some(item.name.clone()),
                ParsedV1Record::Invalid { .. } => None,
            })
            .collect();

        let prefetch = self
            .store
            .load_zone_save_prefetch(scope, zone, &valid_names)
            .await?;
        if prefetch.zone.is_none() {
            return Err(ServerError::refused(
                404,
                "zone_missing",
                "zone does not exist; call prepare first",
            ));
        }

        let mut used = prefetch.used_bytes;
        let mut outcomes: Vec<Option<ZoneSaveOutcome>> = vec![None; parsed.len()];
        let mut staged: Vec<StagedV1Write> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();

        for (pos, entry) in parsed.into_iter().enumerate() {
            let item = match entry {
                ParsedV1Record::Valid(v) => v,
                ParsedV1Record::Invalid {
                    name,
                    code,
                    message,
                } => {
                    if let Some(slot) = outcomes.get_mut(pos) {
                        *slot = Some(ZoneSaveOutcome::Error {
                            name,
                            code: code.to_owned(),
                            message: message.to_owned(),
                        });
                    }
                    continue;
                }
            };

            if !seen.insert(item.name.clone()) {
                if let Some(slot) = outcomes.get_mut(pos) {
                    *slot = Some(ZoneSaveOutcome::Error {
                        name: item.name,
                        code: "invalid_record".to_owned(),
                        message: "duplicate name in one save".to_owned(),
                    });
                }
                continue;
            }

            let size = item.enc.as_ref().map_or(0usize, Vec::len);
            if size > MAX_RECORD_BYTES {
                if let Some(slot) = outcomes.get_mut(pos) {
                    *slot = Some(ZoneSaveOutcome::Error {
                        name: item.name,
                        code: "record_too_large".to_owned(),
                        message: "record body exceeds 1048576 bytes".to_owned(),
                    });
                }
                continue;
            }
            let size_u64 = u64::try_from(size).map_err(|_| ServerError::Corrupt)?;
            let current = prefetch.existing.get(&item.name);
            let current_size = current.map_or(0u64, |c| c.size_bytes);
            if size_u64 > current_size
                && used.saturating_add(size_u64.saturating_sub(current_size))
                    > self.config.storage_cap_bytes
            {
                if let Some(slot) = outcomes.get_mut(pos) {
                    *slot = Some(ZoneSaveOutcome::Error {
                        name: item.name,
                        code: "quota_exceeded".to_owned(),
                        message: "account storage cap reached".to_owned(),
                    });
                }
                continue;
            }

            let mut expected_version: Option<u64> = None;
            if policy == ZoneSavePolicy::IfServerUnchanged {
                let mismatch = match item.expected_tag.as_deref() {
                    None => current.is_some(),
                    Some(tag) => {
                        !is_valid_v1_tag(tag)
                            || current.is_none_or(|c| c.version.to_string() != tag)
                    }
                };
                if mismatch {
                    let server_record = match current {
                        Some(c) => Some(self.v1_row_to_wire(c).await?),
                        None => None,
                    };
                    if let Some(slot) = outcomes.get_mut(pos) {
                        *slot = Some(ZoneSaveOutcome::Conflict {
                            name: item.name,
                            server_record,
                        });
                    }
                    continue;
                }
                if let Some(tag) = item.expected_tag.as_deref() {
                    let ver = tag.parse::<u64>().map_err(|_| ServerError::Corrupt)?;
                    expected_version = Some(ver);
                }
            }

            let (inline_enc, r2_key, newly_put) = match item.enc {
                Some(enc_bytes) if size > self.config.blob_spill_bytes => {
                    if !self.blobs.is_available() {
                        if let Some(slot) = outcomes.get_mut(pos) {
                            *slot = Some(ZoneSaveOutcome::Error {
                                name: item.name,
                                code: "blob_store_unavailable".to_owned(),
                                message: "large bodies are not enabled on this worker".to_owned(),
                            });
                        }
                        continue;
                    }
                    let enc_sha: [u8; 32] = Sha256::digest(&enc_bytes).into();
                    let nonce = random_id("")
                        .map_err(|_| ServerError::Storage("random source failed".into()))?;
                    let key = v1_spill_blob_key(scope, zone, &item.name, &enc_sha, &nonce);
                    match self
                        .blobs
                        .put_if_absent(&key, enc_bytes.into(), size_u64, &enc_sha, now_ms)
                        .await
                    {
                        Ok(PutBlobResult::Stored) => {}
                        Ok(PutBlobResult::AlreadyExists) | Err(_) => {
                            if let Some(slot) = outcomes.get_mut(pos) {
                                *slot = Some(ZoneSaveOutcome::Error {
                                    name: item.name,
                                    code: "blob_store_error".to_owned(),
                                    message: "could not store body".to_owned(),
                                });
                            }
                            continue;
                        }
                    }
                    (None, Some(key), true)
                }
                Some(enc_bytes) => (Some(enc_bytes), None, false),
                None => (None, None, false),
            };

            used = if size_u64 >= current_size {
                used.saturating_add(size_u64.saturating_sub(current_size))
            } else {
                used.saturating_sub(current_size.saturating_sub(size_u64))
            };
            let prev_r2_key = current.and_then(|c| c.r2_key.clone());
            staged.push(StagedV1Write {
                pos,
                prev_r2_key,
                newly_put,
                write: PendingZoneWrite {
                    name: item.name,
                    record_type: item.record_type,
                    updated_at: item.updated_at,
                    deleted_at: item.deleted_at,
                    enc: inline_enc,
                    r2_key,
                    size_bytes: size_u64,
                    policy,
                    expected_version,
                },
            });
        }

        if !staged.is_empty() {
            let writes: Vec<PendingZoneWrite> = staged.iter().map(|s| s.write.clone()).collect();
            let commit_res = match self
                .store
                .commit_zone_writes(scope, caller, zone, &writes, now_ms)
                .await
            {
                Ok(r) => r,
                // The database may have committed before it failed to answer, so a row may already
                // name these bodies. They stay; an account erase finds any that no row names.
                Err(err) => return Err(err),
            };

            let write_outcomes = match commit_res {
                ZoneCommitResult::Committed(v) => v,
                ZoneCommitResult::ZoneMissing => {
                    self.rollback_v1_blobs(&staged).await;
                    return Err(ServerError::refused(
                        404,
                        "zone_missing",
                        "zone does not exist; call prepare first",
                    ));
                }
                ZoneCommitResult::TokenRevoked => {
                    self.rollback_v1_blobs(&staged).await;
                    return Err(ServerError::refused(
                        401,
                        "token_revoked",
                        "account was erased; sign in again",
                    ));
                }
                ZoneCommitResult::EraseInProgress => {
                    self.rollback_v1_blobs(&staged).await;
                    return Err(ServerError::refused(
                        409,
                        "erase_in_progress",
                        "account erase did not finish; retry DELETE /v1/sync/account",
                    ));
                }
                ZoneCommitResult::DeviceRevoked => {
                    self.rollback_v1_blobs(&staged).await;
                    return Err(ServerError::refused(
                        401,
                        "device_revoked",
                        "device was revoked; sign in again",
                    ));
                }
                ZoneCommitResult::DeviceTokenNeeded => {
                    self.rollback_v1_blobs(&staged).await;
                    return Err(ServerError::refused(
                        401,
                        "device_token_needed",
                        "device token required once a device is enrolled",
                    ));
                }
            };

            let mut lost_indices: Vec<usize> = Vec::new();
            let mut any_saved_new_blob = false;
            for (idx, (st, out)) in staged.iter().zip(write_outcomes).enumerate() {
                match out {
                    ZoneWriteOutcome::Saved { version, seq } => {
                        if st.newly_put {
                            any_saved_new_blob = true;
                        }
                        if let Some(old_key) = &st.prev_r2_key {
                            if st.write.r2_key.as_deref() != Some(old_key.as_str())
                                && self.blobs.is_available()
                            {
                                let _ = self.blobs.delete_keys(std::slice::from_ref(old_key)).await;
                            }
                        }
                        if let Some(slot) = outcomes.get_mut(st.pos) {
                            *slot = Some(ZoneSaveOutcome::Ok {
                                name: st.write.name.clone(),
                                change_tag: version.to_string(),
                                seq,
                            });
                        }
                    }
                    ZoneWriteOutcome::Lost => {
                        lost_indices.push(idx);
                    }
                }
            }

            if !lost_indices.is_empty() {
                let mut lost_names = Vec::with_capacity(lost_indices.len());
                let mut lost_blobs = Vec::new();
                for &idx in &lost_indices {
                    if let Some(st) = staged.get(idx) {
                        lost_names.push(st.write.name.clone());
                        if st.newly_put {
                            if let Some(k) = &st.write.r2_key {
                                lost_blobs.push(k.clone());
                            }
                        }
                    }
                }
                if !lost_blobs.is_empty() && self.blobs.is_available() {
                    let _ = self.blobs.delete_keys(&lost_blobs).await;
                }
                let fresh = self
                    .store
                    .load_zone_records_by_names(scope, zone, &lost_names)
                    .await?;
                for &idx in &lost_indices {
                    if let Some(st) = staged.get(idx) {
                        let server_record = match fresh.get(&st.write.name) {
                            Some(row) => Some(self.v1_row_to_wire(row).await?),
                            None => None,
                        };
                        if let Some(slot) = outcomes.get_mut(st.pos) {
                            *slot = Some(ZoneSaveOutcome::Conflict {
                                name: st.write.name.clone(),
                                server_record,
                            });
                        }
                    }
                }
            }

            if any_saved_new_blob {
                let erase_state = self.store.load_erase_state(scope).await?;
                if erase_state
                    .erased_at
                    .is_some_and(|t| t >= caller.erase_cutoff_ms)
                {
                    self.rollback_v1_blobs(&staged).await;
                    return Err(ServerError::refused(
                        401,
                        "token_revoked",
                        "account was erased; sign in again",
                    ));
                }
                if erase_state.erase_pending {
                    self.rollback_v1_blobs(&staged).await;
                    return Err(ServerError::refused(
                        409,
                        "erase_in_progress",
                        "account erase did not finish; retry DELETE /v1/sync/account",
                    ));
                }
            }
        }

        let final_outcomes: Vec<ZoneSaveOutcome> = outcomes.into_iter().flatten().collect();
        Ok(ZoneSaveResponse {
            outcomes: final_outcomes,
        })
    }
}
