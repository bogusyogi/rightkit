use serde::Deserialize;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::PassError;

pub const SCHEMA: &str = "rightkit.owner-pass/1";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PassRecord {
    pub apps: Vec<String>,
    pub machine_id_sha256: String,
    pub not_after: String,
    pub os_account_sid: String,
    pub schema: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerPass {
    pub apps: Vec<String>,
    pub not_after: SystemTime,
}

impl PassRecord {
    pub fn parse(bytes: &[u8]) -> Result<PassRecord, PassError> {
        let record: PassRecord = serde_json::from_slice(bytes).map_err(|_| PassError::Malformed)?;
        if record.schema != SCHEMA || record.apps.is_empty() {
            return Err(PassError::Malformed);
        }
        Ok(record)
    }

    pub fn machine_id(&self) -> Result<[u8; 32], PassError> {
        let hex = self.machine_id_sha256.as_bytes();
        if hex.len() != 64 {
            return Err(PassError::Malformed);
        }
        let mut out = [0u8; 32];
        for (i, pair) in hex.chunks(2).enumerate() {
            out[i] = (nibble(pair[0])? << 4) | nibble(pair[1])?;
        }
        Ok(out)
    }

    pub fn expiry(&self) -> Result<SystemTime, PassError> {
        parse_utc(&self.not_after).ok_or(PassError::Malformed)
    }
}

fn nibble(c: u8) -> Result<u8, PassError> {
    match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        _ => Err(PassError::Malformed),
    }
}

fn parse_utc(text: &str) -> Option<SystemTime> {
    let b = text.as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return None;
    }
    let num = |from: usize, to: usize| -> Option<i64> {
        let part = text.get(from..to)?;
        if !part.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        part.parse().ok()
    };
    let (year, month, day) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (hour, minute, second) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + hour * 3_600 + minute * 60 + second;
    u64::try_from(secs)
        .ok()
        .map(|s| UNIX_EPOCH + Duration::from_secs(s))
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 31,
    }
}
