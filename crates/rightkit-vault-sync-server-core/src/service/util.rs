use super::*;

pub(super) fn no_room() -> ServerError {
    ServerError::refused(
        413,
        "quota_exceeded",
        "the account has no room for this file",
    )
}

pub(super) fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Evaluate strict exact-origin CORS headers from a pre-parsed `WEB_ORIGINS` allowlist.
/// Usable even before `ServiceConfig` finishes parsing (for CORS headers on config error responses).
pub fn eval_cors_plan(
    web_origins: &BTreeSet<String>,
    path: &str,
    api_origin: &str,
    request_origin: Option<&str>,
) -> CorsPlan {
    if !path.starts_with("/v2/") || web_origins.is_empty() {
        return CorsPlan::default();
    }
    let allow_origin = request_origin
        .filter(|&origin| !origin.is_empty() && origin != api_origin)
        .and_then(|origin| web_origins.get(origin).cloned());
    CorsPlan {
        allow_origin,
        vary_origin: true,
    }
}

/// Apply evaluated CORS headers (`Access-Control-Allow-Origin` and/or `Vary: Origin`) to an [`HttpResponse`].
pub fn apply_cors_headers(resp: &mut HttpResponse, cors: &CorsPlan) {
    if let Some(allowed) = cors.allow_origin.as_deref() {
        set_header(&mut resp.headers, "access-control-allow-origin", allowed);
        set_header(&mut resp.headers, "vary", "Origin");
    } else if cors.vary_origin {
        set_header(&mut resp.headers, "vary", "Origin");
    }
}

pub(super) fn set_header(headers: &mut Vec<(String, String)>, name: &str, value: &str) {
    for (k, v) in headers.iter_mut() {
        if k.eq_ignore_ascii_case(name) {
            *v = value.to_owned();
            return;
        }
    }
    headers.push((name.to_owned(), value.to_owned()));
}

pub(super) fn is_valid_hostname_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub(super) fn is_valid_ipv6_bracketed(host: &str) -> bool {
    let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return false;
    };
    !inner.is_empty()
        && inner.len() <= 45
        && inner.contains(':')
        && inner
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f' | b':' | b'.'))
}

/// Validate one bare web origin (`https://...`, or `http://` for loopback hosts only) with no
/// path, trailing slash, query, fragment, userinfo, uppercase hostname, default port, or wildcard.
pub fn parse_allowed_origin(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > 512 || raw == "*" || raw == "null" {
        return None;
    }
    if raw.bytes().any(|b| b <= 0x20 || b >= 0x7f) {
        return None;
    }
    let (is_https, authority) = if let Some(rest) = raw.strip_prefix("https://") {
        (true, rest)
    } else {
        (false, raw.strip_prefix("http://")?)
    };
    if authority.is_empty()
        || authority
            .bytes()
            .any(|b| matches!(b, b'/' | b'?' | b'#' | b'@' | b'\\'))
    {
        return None;
    }

    let (host, port_str) = if authority.starts_with('[') {
        let close = authority.find(']')?;
        let host_part = authority.get(..=close)?;
        let rest = authority.get(close.checked_add(1)?..)?;
        if rest.is_empty() {
            (host_part, None)
        } else {
            let p = rest.strip_prefix(':')?;
            (host_part, Some(p))
        }
    } else if let Some((h, p)) = authority.split_once(':') {
        if p.contains(':') {
            return None;
        }
        (h, Some(p))
    } else {
        (authority, None)
    };

    let valid_host = if host.starts_with('[') {
        is_valid_ipv6_bracketed(host)
    } else {
        !host.is_empty()
            && host.len() <= 253
            && !host.starts_with('.')
            && !host.ends_with('.')
            && host.split('.').all(is_valid_hostname_label)
    };
    if !valid_host {
        return None;
    }

    if let Some(p) = port_str {
        if p.is_empty()
            || p.len() > 5
            || p.starts_with('0')
            || !p.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let port = p.parse::<u16>().ok()?;
        if port == 0 || (is_https && port == 443) || (!is_https && port == 80) {
            return None;
        }
    }

    let loopback = host == "localhost" || host == "127.0.0.1" || host == "[::1]";
    if !is_https && !loopback {
        return None;
    }
    Some(raw.to_owned())
}

/// Parse comma-separated `WEB_ORIGINS` allowlist. In `single-owner` mode, at most ONE exact origin
/// is permitted; any multi-origin list or invalid entry fails closed to an empty set.
pub fn parse_web_origins(raw: Option<&str>, single_owner: bool) -> BTreeSet<String> {
    let parts: Vec<&str> = raw
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return BTreeSet::new();
    }
    if single_owner && parts.len() != 1 {
        return BTreeSet::new();
    }
    let mut valid = BTreeSet::new();
    for part in parts {
        match parse_allowed_origin(part) {
            Some(origin) => {
                valid.insert(origin);
            }
            None if single_owner => return BTreeSet::new(),
            None => {}
        }
    }
    valid
}

pub(super) fn rate_window_start(now_ms: i64) -> i64 {
    now_ms
        .div_euclid(RATE_WINDOW_MS)
        .saturating_mul(RATE_WINDOW_MS)
}

pub(super) fn retry_after_seconds(now_ms: i64) -> u64 {
    let window_end = rate_window_start(now_ms).saturating_add(RATE_WINDOW_MS);
    let remaining_ms = window_end.saturating_sub(now_ms).max(1);
    let secs = remaining_ms.saturating_add(999).div_euclid(1000);
    u64::try_from(secs).unwrap_or(1).max(1)
}

pub(super) fn decode_fixed_hex<const N: usize>(raw: &str) -> Option<[u8; N]> {
    let bytes = HEXLOWER.decode(raw.as_bytes()).ok()?;
    bytes.try_into().ok()
}

pub(super) fn parse_roster_entry_value(raw: &serde_json::Value) -> Result<(RosterEntry, String)> {
    let entry_json =
        serde_json::to_string(raw).map_err(|e| ServerError::Encoding(e.to_string()))?;
    if entry_json.len() > MAX_ROSTER_ENTRY_BYTES {
        return Err(ServerError::refused(
            413,
            "body_too_large",
            "roster entry too large",
        ));
    }
    let entry: RosterEntry = serde_json::from_value(raw.clone())
        .map_err(|_| ServerError::refused(400, "bad_entry", "invalid roster entry"))?;
    if entry.suite != SUITE_HYBRID {
        return Err(ServerError::refused(
            422,
            "unknown_suite",
            "this server does not know the device key suite",
        ));
    }
    if entry.seq == 0
        || entry.seq > MAX_SEQUENCE
        || entry.log_seq > MAX_SEQUENCE
        || DeviceId::parse(entry.device.as_str()).is_err()
        || DeviceId::parse(entry.signer.as_str()).is_err()
        || entry.signature.len() != 64
        || (!entry.subject_signature.is_empty() && entry.subject_signature.len() != 64)
    {
        return Err(ServerError::refused(
            400,
            "bad_entry",
            "invalid roster entry",
        ));
    }
    Ok((entry, entry_json))
}

pub(super) fn parse_checkpoint_value(
    raw: &serde_json::Value,
) -> Result<(SignedCheckpoint, String)> {
    let raw_json = serde_json::to_string(raw).map_err(|e| ServerError::Encoding(e.to_string()))?;
    if raw_json.len() > MAX_CHECKPOINT_BYTES {
        return Err(ServerError::refused(
            413,
            "body_too_large",
            "checkpoint too large",
        ));
    }
    let cp: SignedCheckpoint = serde_json::from_value(raw.clone())
        .map_err(|_| ServerError::refused(400, "bad_checkpoint", "invalid checkpoint"))?;
    if cp.counter == 0
        || cp.counter > MAX_SEQUENCE
        || cp.server_seq > MAX_SEQUENCE
        || cp.roster_seq > MAX_SEQUENCE
        || DeviceId::parse(cp.device.as_str()).is_err()
        || cp.signature.len() != 64
    {
        return Err(ServerError::refused(
            400,
            "bad_checkpoint",
            "invalid checkpoint",
        ));
    }
    let canonical = serde_json::to_string(&cp).map_err(|e| ServerError::Encoding(e.to_string()))?;
    Ok((cp, canonical))
}

pub(super) fn constant_time_eq_32(a: &Hash, b: &Hash) -> bool {
    a.iter()
        .zip(b.iter())
        .fold(0u8, |acc, (&x, &y)| acc | (x ^ y))
        == 0
}

pub(super) fn require_live_pair_slot(row: Option<PairSlotRow>, now_ms: i64) -> Result<PairSlotRow> {
    let Some(slot) = row else {
        return Err(ServerError::refused(
            404,
            "slot_unknown",
            "no such pairing slot",
        ));
    };
    if slot.expires_at <= now_ms {
        return Err(ServerError::refused(
            410,
            "pair_expired",
            "the pairing slot expired",
        ));
    }
    Ok(slot)
}

pub(super) fn pair_role(caller: &PairCaller, row: &PairSlotRow) -> Result<&'static str> {
    match caller {
        PairCaller::NewDevice { secret_hash } => {
            if !constant_time_eq_32(&row.secret_hash, secret_hash) {
                return Err(ServerError::refused(
                    401,
                    "invalid_secret",
                    "wrong pairing secret",
                ));
            }
            Ok("new")
        }
        PairCaller::Approver { scope, .. } => {
            if scope.app() != row.app || scope.account() != row.account_id {
                return Err(ServerError::refused(
                    403,
                    "slot_forbidden",
                    "this slot belongs to another account",
                ));
            }
            Ok("approver")
        }
    }
}

pub(super) fn parse_pair_after(raw: Option<&str>) -> Result<u64> {
    let Some(val) = raw.filter(|s| !s.is_empty()) else {
        return Ok(0);
    };
    if val.len() > 9 || !val.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ServerError::refused(
            400,
            "bad_cursor",
            "after must be a non-negative integer",
        ));
    }
    val.parse::<u64>().map_err(|_| {
        ServerError::refused(400, "bad_cursor", "after must be a non-negative integer")
    })
}

pub(super) fn random_hex_32() -> Result<String> {
    let p1 = random_id("").map_err(|_| ServerError::Storage("random source failed".into()))?;
    let p2 = random_id("").map_err(|_| ServerError::Storage("random source failed".into()))?;
    Ok(format!("{p1}{p2}"))
}

pub(super) fn sha256_hex_str(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let digest: [u8; 32] = hasher.finalize().into();
    HEXLOWER.encode(&digest)
}

pub(super) fn is_valid_recovery_bearer(token: &str) -> bool {
    (16..=2048).contains(&token.len())
        && token.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-')
        })
}

pub(super) fn parse_recovery_account_body(
    body: &[u8],
) -> Result<(String, serde_json::Map<String, serde_json::Value>)> {
    let raw_body: serde_json::Value = serde_json::from_slice(body)
        .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
    let Some(obj) = raw_body.as_object().cloned() else {
        return Err(ServerError::refused(
            400,
            "bad_request",
            "account is required",
        ));
    };
    let Some(account) = obj
        .get("account")
        .and_then(serde_json::Value::as_str)
        .filter(|s| valid_name(s))
        .map(str::to_owned)
    else {
        return Err(ServerError::refused(
            400,
            "bad_request",
            "account is required",
        ));
    };
    Ok((account, obj))
}

pub(super) const fn rejected(
    permanent: bool,
    code: &'static str,
    message: &'static str,
) -> LogOutcome {
    LogOutcome::Rejected {
        permanent,
        code,
        message,
    }
}

pub(super) fn decode_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(super) fn percent_decode(raw: &str) -> Result<String> {
    let mut out = Vec::with_capacity(raw.len());
    let mut iter = raw.bytes();
    while let Some(b) = iter.next() {
        match b {
            b'+' => out.push(b' '),
            b'%' => {
                let Some(hi_b) = iter.next() else {
                    return Err(ServerError::refused(
                        400,
                        "bad_query",
                        "invalid percent-encoding in query string",
                    ));
                };
                let Some(lo_b) = iter.next() else {
                    return Err(ServerError::refused(
                        400,
                        "bad_query",
                        "invalid percent-encoding in query string",
                    ));
                };
                let (Some(hi), Some(lo)) = (decode_hex_nibble(hi_b), decode_hex_nibble(lo_b))
                else {
                    return Err(ServerError::refused(
                        400,
                        "bad_query",
                        "invalid percent-encoding in query string",
                    ));
                };
                out.push((hi << 4) | lo);
            }
            other => out.push(other),
        }
    }
    String::from_utf8(out)
        .map_err(|_| ServerError::refused(400, "bad_query", "invalid UTF-8 in query string"))
}

pub(super) struct IncomingV1Record {
    pub(super) name: String,
    pub(super) record_type: String,
    pub(super) updated_at: i64,
    pub(super) deleted_at: Option<i64>,
    pub(super) enc: Option<Vec<u8>>,
    pub(super) expected_tag: Option<String>,
}

pub(super) enum ParsedV1Record {
    Valid(IncomingV1Record),
    Invalid {
        name: String,
        code: &'static str,
        message: &'static str,
    },
}

pub(super) struct StagedV1Write {
    pub(super) pos: usize,
    pub(super) prev_r2_key: Option<String>,
    pub(super) newly_put: bool,
    pub(super) write: PendingZoneWrite,
}

pub(super) fn percent_decode_path_segment(raw: &str) -> Option<String> {
    let mut out = Vec::with_capacity(raw.len());
    let mut iter = raw.bytes();
    while let Some(b) = iter.next() {
        if b == b'%' {
            let hi = decode_hex_nibble(iter.next()?)?;
            let lo = decode_hex_nibble(iter.next()?)?;
            out.push((hi << 4) | lo);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

pub(super) fn is_valid_v1_zone(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub(super) fn is_valid_v1_name(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'@' | b'-'))
}

pub(super) fn is_valid_v1_tag(s: &str) -> bool {
    (1..=15).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn parse_v1_changes_limit(raw: Option<&str>) -> Result<usize> {
    let Some(val) = raw else {
        return Ok(MAX_CHANGES_LIMIT);
    };
    let n = val
        .parse::<u64>()
        .map_err(|_| ServerError::refused(400, "bad_limit", "limit must be a positive integer"))?;
    if n == 0 || n > MAX_SEQUENCE {
        return Err(ServerError::refused(
            400,
            "bad_limit",
            "limit must be a positive integer",
        ));
    }
    let clamped = usize::try_from(n).unwrap_or(MAX_CHANGES_LIMIT);
    Ok(clamped.min(MAX_CHANGES_LIMIT))
}

pub(super) fn parse_v1_changes_since(raw: Option<&str>) -> (u64, bool) {
    let Some(val) = raw else {
        return (0, false);
    };
    if val.is_empty() {
        return (0, false);
    }
    if !is_valid_v1_tag(val) {
        return (0, true);
    }
    match val.parse::<u64>() {
        Ok(n) if n <= MAX_SEQUENCE => (n, false),
        _ => (0, true),
    }
}

pub(super) fn parse_safe_nonneg_i64(val: &serde_json::Value) -> Option<i64> {
    let n = val.as_u64()?;
    if n > MAX_SEQUENCE {
        return None;
    }
    i64::try_from(n).ok()
}

pub(super) fn parse_incoming_v1_record(raw: &serde_json::Value) -> ParsedV1Record {
    let name = raw
        .as_object()
        .and_then(|o| o.get("name"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let bad = |message: &'static str| ParsedV1Record::Invalid {
        name: name.clone(),
        code: "invalid_record",
        message,
    };
    let Some(obj) = raw.as_object() else {
        return bad("record must be an object");
    };
    if !is_valid_v1_name(&name) {
        return bad("invalid name");
    }
    let Some(record_type) = obj
        .get("type")
        .and_then(serde_json::Value::as_str)
        .filter(|t| is_valid_v1_zone(t))
    else {
        return bad("invalid type");
    };
    let Some(updated_at) = obj.get("updated_at").and_then(parse_safe_nonneg_i64) else {
        return bad("invalid updated_at");
    };
    let deleted_at = match obj.get("deleted_at") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => match parse_safe_nonneg_i64(v) {
            Some(ts) => Some(ts),
            None => return bad("invalid deleted_at"),
        },
    };
    let enc = match obj.get("enc") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) => match BASE64.decode(s.as_bytes()) {
            Ok(bytes) => Some(bytes),
            Err(_) => return bad("enc is not valid base64"),
        },
        Some(_) => return bad("enc must be a base64 string"),
    };
    let expected_tag = match obj.get("change_tag") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        Some(_) => return bad("change_tag must be a string"),
    };
    ParsedV1Record::Valid(IncomingV1Record {
        name,
        record_type: record_type.to_owned(),
        updated_at,
        deleted_at,
        enc,
        expected_tag,
    })
}

pub(super) fn v1_spill_blob_key(
    scope: &Scope,
    zone: &str,
    name: &str,
    enc_sha256: &[u8; 32],
    nonce_hex: &str,
) -> String {
    let name_hash = HEXLOWER.encode(&Sha256::digest(name.as_bytes()));
    let body_hash = HEXLOWER.encode(enc_sha256);
    let leaf = format!("{body_hash}-{nonce_hex}");
    let candidate = format!(
        "{}/{}/{zone}/{name_hash}/{leaf}",
        scope.app(),
        scope.account()
    );
    if validate_blob_key(&candidate).is_ok() {
        candidate
    } else {
        let zone_hash = HEXLOWER.encode(&Sha256::digest(zone.as_bytes()));
        format!(
            "{}/{}/z-{zone_hash}/{name_hash}/{leaf}",
            scope.app(),
            scope.account()
        )
    }
}

pub(super) fn parse_query(raw: Option<&str>) -> Result<HashMap<String, String>> {
    let mut map = HashMap::new();
    let Some(q) = raw else {
        return Ok(map);
    };
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        map.insert(percent_decode(k)?, percent_decode(v)?);
    }
    Ok(map)
}

pub(super) fn parse_after(raw: Option<&str>) -> Result<u64> {
    let Some(val) = raw else {
        return Ok(0);
    };
    if val.is_empty() {
        return Ok(0);
    }
    if val.len() > 15 || !val.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ServerError::refused(
            400,
            "bad_cursor",
            "after must be a non-negative integer",
        ));
    }
    let n = val.parse::<u64>().map_err(|_| {
        ServerError::refused(400, "bad_cursor", "after must be a non-negative integer")
    })?;
    if n > MAX_SEQUENCE {
        return Err(ServerError::refused(
            400,
            "bad_cursor",
            "after must be a non-negative integer",
        ));
    }
    Ok(n)
}

pub(super) fn parse_limit(raw: Option<&str>) -> Result<usize> {
    let Some(val) = raw else {
        return Ok(MAX_LOG_PAGE);
    };
    let n = val
        .parse::<usize>()
        .map_err(|_| ServerError::refused(400, "bad_limit", "limit must be a positive integer"))?;
    if n == 0 {
        return Err(ServerError::refused(
            400,
            "bad_limit",
            "limit must be a positive integer",
        ));
    }
    Ok(n.min(MAX_LOG_PAGE))
}

pub(super) fn parse_device(raw: Option<&str>) -> Result<Option<DeviceId>> {
    let Some(val) = raw else {
        return Ok(None);
    };
    let id = DeviceId::parse(val).map_err(|_| {
        ServerError::refused(
            400,
            "bad_device",
            "device must be 32 lower-case hex characters",
        )
    })?;
    Ok(Some(id))
}

#[doc(hidden)]
pub fn block_on<F: core::future::Future>(fut: F) -> F::Output {
    use std::task::{Context, Poll, Waker};

    let mut cx = Context::from_waker(Waker::noop());
    let mut fut = core::pin::pin!(fut);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => core::hint::spin_loop(),
        }
    }
}
