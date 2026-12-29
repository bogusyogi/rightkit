use super::*;

pub(super) enum CallerGuardRefusal {
    TokenRevoked,
    EraseInProgress,
    DeviceRevoked,
    DeviceTokenNeeded,
}

pub(super) fn check_caller_guard_tx(
    tx: &Connection,
    scope: &Scope,
    caller: CallerGuard<'_>,
) -> Result<Option<CallerGuardRefusal>> {
    let erased_at: Option<i64> = tx
        .query_row(
            "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    if erased_at.is_some_and(|t| t >= caller.erase_cutoff_ms) {
        return Ok(Some(CallerGuardRefusal::TokenRevoked));
    }
    let acct_key = format!("{}|{}", scope.app(), scope.account());
    let pending: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
            params![acct_key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    if pending.is_some() {
        return Ok(Some(CallerGuardRefusal::EraseInProgress));
    }
    // `v2_devices` is trusted only because every row is written alongside a verified
    // `v2_roster` entry in the same atomic transaction.
    match caller.device {
        Some(dev) => {
            let active: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM v2_devices
                     WHERE app = ?1 AND account_id = ?2 AND device = ?3 AND revoked_seq IS NULL",
                    params![scope.app(), scope.account(), dev.as_str()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            if active.is_none() {
                return Ok(Some(CallerGuardRefusal::DeviceRevoked));
            }
        }
        None => {
            let any_dev: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2 LIMIT 1",
                    params![scope.app(), scope.account()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            if any_dev.is_some() {
                return Ok(Some(CallerGuardRefusal::DeviceTokenNeeded));
            }
        }
    }
    Ok(None)
}

pub(super) fn load_zone_info_conn(
    conn: &Connection,
    scope: &Scope,
    zone: &str,
) -> Result<Option<ZoneInfo>> {
    let row: Option<(i64, i64)> = conn
        .query_row(
            "SELECT last_seq, floor_seq FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3",
            params![scope.app(), scope.account(), zone],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    match row {
        Some((last_seq, floor_seq)) => Ok(Some(ZoneInfo {
            last_seq: from_sql_u64(last_seq)?,
            floor_seq: from_sql_u64(floor_seq)?,
        })),
        None => Ok(None),
    }
}

pub(super) fn decode_v1_record_row(
    r: &Row<'_>,
) -> rightkit_db::rusqlite::Result<Result<StoredV1Record>> {
    let name: String = r.get(0)?;
    let record_type: String = r.get(1)?;
    let seq_raw: i64 = r.get(2)?;
    let ver_raw: i64 = r.get(3)?;
    let updated_at: i64 = r.get(4)?;
    let deleted_at: Option<i64> = r.get(5)?;
    let enc: Option<Vec<u8>> = r.get(6)?;
    let r2_key: Option<String> = r.get(7)?;
    let size_raw: i64 = r.get(8)?;
    let compacted_at: Option<i64> = r.get(9)?;
    Ok((|| {
        Ok(StoredV1Record {
            name,
            record_type,
            seq: from_sql_u64(seq_raw)?,
            version: from_sql_u64(ver_raw)?,
            updated_at,
            deleted_at,
            enc,
            r2_key,
            size_bytes: from_sql_u64(size_raw)?,
            compacted_at,
        })
    })())
}

pub(super) fn load_v1_records_by_names_conn(
    conn: &Connection,
    scope: &Scope,
    zone: &str,
    names: &[String],
) -> Result<BTreeMap<String, StoredV1Record>> {
    if names.is_empty() {
        return Ok(BTreeMap::new());
    }
    let names_json =
        serde_json::to_string(names).map_err(|e| ServerError::Encoding(e.to_string()))?;
    let mut stmt = conn
        .prepare(
            "SELECT name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, compacted_at
             FROM records
             WHERE app = ?1 AND account_id = ?2 AND zone = ?3
               AND name IN (SELECT value FROM json_each(?4))",
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    let mapped = stmt
        .query_map(
            params![scope.app(), scope.account(), zone, names_json],
            decode_v1_record_row,
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    let mut out = BTreeMap::new();
    for item in mapped {
        let rec = item.map_err(|e| ServerError::Storage(e.to_string()))??;
        out.insert(rec.name.clone(), rec);
    }
    Ok(out)
}
