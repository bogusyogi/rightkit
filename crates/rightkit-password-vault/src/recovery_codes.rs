//! Single-use recovery codes. The codes are the item's `recovery_codes` secret field, one per line. The non-secret
//! field `recovery_used` lists the indexes already spent, as "0,3". A code is spent in the vault before it leaves, so
//! the same code is never handed out twice.
#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use crate::error::{Error, Result};
use crate::{ItemPatch, SecretString, Vault};

/// Secret field holding the codes, one per line.
pub const SECRET_FIELD: &str = "recovery_codes";
/// Non-secret field listing the indexes already spent, comma separated.
pub const USED_FIELD: &str = "recovery_used";
/// Most codes one item holds.
pub const MAX_CODES: usize = 200;
/// Longest code, in bytes.
pub const MAX_CODE_BYTES: usize = 128;
/// Largest text `parse` reads.
const MAX_TEXT_BYTES: usize = 64 * 1024;

/// How many codes an item holds and how many are still unused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub total: usize,
    pub left: usize,
}

fn bad(reason: &'static str) -> Error {
    Error::Invalid {
        what: "recovery codes",
        reason,
    }
}

/// Splits `line` at each run of two or more spaces. A single space stays inside a code.
fn split_runs(line: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = line;
    while let Some(at) = rest.find("  ") {
        pieces.push(rest.get(..at).unwrap_or(""));
        rest = rest.get(at..).unwrap_or("").trim_start_matches(' ');
    }
    pieces.push(rest);
    pieces
}

/// Trims a piece and drops a leading "N." numbering, which must be followed by a space or nothing.
fn strip_numbering(piece: &str) -> &str {
    let piece = piece.trim();
    let digits = piece.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 {
        if let Some(after) = piece.get(digits..).and_then(|rest| rest.strip_prefix('.')) {
            if after.is_empty() || after.starts_with(' ') {
                return after.trim();
            }
        }
    }
    piece
}

/// Checks each non-empty piece as one code and collects them in order. Refuses more than `MAX_CODES` codes, a code
/// over `MAX_CODE_BYTES`, a duplicate, a control character, and an empty list.
fn collect_codes<'a>(pieces: impl Iterator<Item = &'a str>) -> Result<Vec<SecretString>> {
    let mut codes: Vec<SecretString> = Vec::new();
    let mut seen: BTreeSet<&'a str> = BTreeSet::new();
    for code in pieces {
        if code.is_empty() {
            continue;
        }
        if code.len() > MAX_CODE_BYTES {
            return Err(bad("code is too long"));
        }
        if code.chars().any(char::is_control) {
            return Err(bad("code contains a control character"));
        }
        if !seen.insert(code) {
            return Err(bad("duplicate code"));
        }
        if codes.len() == MAX_CODES {
            return Err(bad("too many codes"));
        }
        codes.push(SecretString::new(code.to_string()));
    }
    if codes.is_empty() {
        return Err(bad("no codes"));
    }
    Ok(codes)
}

/// Reads pasted recovery codes. Codes are separated by lines and by runs of two or more spaces; empty pieces and
/// leading "N." numbering are dropped. Refuses more than `MAX_CODES` codes, a code over `MAX_CODE_BYTES`, a
/// duplicate, a control character, text over 64 KiB, and an empty list.
pub fn parse(text: &str) -> Result<Vec<SecretString>> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(bad("text is too large"));
    }
    collect_codes(text.lines().flat_map(split_runs).map(strip_numbering))
}

/// The codes the item holds, in stored order. The stored text is one code per line and is not parsed again, so a
/// code that begins with "N." keeps its text.
fn stored_codes(vault: &Vault, id: &str) -> Result<Vec<SecretString>> {
    let text = vault.reveal(id, SECRET_FIELD)?;
    if text.expose().len() > MAX_TEXT_BYTES {
        return Err(bad("text is too large"));
    }
    collect_codes(text.expose().lines().map(str::trim))
}

/// The spent indexes from the non-secret field. Refuses anything malformed, out of range or repeated.
fn used_indexes(value: Option<&str>, total: usize) -> Result<BTreeSet<usize>> {
    let mut used = BTreeSet::new();
    for part in value
        .unwrap_or("")
        .split(',')
        .filter(|part| !part.is_empty())
    {
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad("used list is malformed"));
        }
        let index = part
            .parse::<usize>()
            .map_err(|_| bad("used list is malformed"))?;
        if index >= total {
            return Err(bad("used list names a missing code"));
        }
        if !used.insert(index) {
            return Err(bad("used list repeats a code"));
        }
    }
    Ok(used)
}

fn encode_used(used: &BTreeSet<usize>) -> String {
    used.iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

/// The used list for the stored text `codes`: every code that one of `states`, a stored text with its
/// used list, has as spent. Codes are told apart by their text, so another order or a new code
/// among them changes nothing.
pub(crate) fn used_among<'a>(
    codes: &str,
    states: impl Iterator<Item = (&'a str, &'a str)>,
) -> String {
    let split = |text: &'a str| {
        let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
        lines.map(strip_numbering)
    };
    let mut spent: BTreeSet<&str> = BTreeSet::new();
    for (text, used) in states {
        let used: BTreeSet<usize> = used
            .split(',')
            .filter_map(|n| n.trim().parse().ok())
            .collect();
        let marked = split(text).enumerate().filter(|(n, _)| used.contains(n));
        spent.extend(marked.map(|(_, code)| code));
    }
    let lines = codes.lines().map(str::trim).filter(|line| !line.is_empty());
    let marked = lines
        .enumerate()
        .filter(|(_, line)| spent.contains(strip_numbering(line)));
    encode_used(&marked.map(|(n, _)| n).collect())
}

/// How many codes the item holds and how many of them are unused.
pub fn status(vault: &Vault, id: &str) -> Result<Status> {
    let fields = vault.get(id)?.fields;
    let codes = stored_codes(vault, id)?;
    let used = used_indexes(fields.get(USED_FIELD).map(String::as_str), codes.len())?;
    Ok(Status {
        total: codes.len(),
        left: codes.len().saturating_sub(used.len()),
    })
}

/// Spends the first unused code, saves the used list, and then returns the code. `Conflict` when
/// `expected_revision` is stale; `Invalid` when no code is left.
pub fn take_next(
    vault: &mut Vault,
    id: &str,
    expected_revision: u64,
    now: u64,
) -> Result<SecretString> {
    let current = vault.get(id)?;
    if current.revision != expected_revision {
        return Err(Error::Conflict);
    }
    let codes = stored_codes(vault, id)?;
    let used = used_indexes(
        current.fields.get(USED_FIELD).map(String::as_str),
        codes.len(),
    )?;
    let index = (0..codes.len())
        .find(|index| !used.contains(index))
        .ok_or_else(|| bad("none are left"))?;
    let code = codes
        .get(index)
        .map(|code| code.expose().to_string())
        .ok_or_else(|| bad("none are left"))?;
    let mut spent = used;
    spent.insert(index);
    let mut fields = current.fields;
    fields.insert(USED_FIELD.to_string(), encode_used(&spent));
    vault.edit(
        id,
        expected_revision,
        ItemPatch {
            fields: Some(fields),
            ..ItemPatch::default()
        },
        now,
    )?;
    Ok(SecretString::new(code))
}

/// Replaces the item's codes with the codes in `text`. A code the item already had as used, now or
/// in an earlier version, stays used. Returns the new status.
pub fn replace(
    vault: &mut Vault,
    id: &str,
    expected_revision: u64,
    text: &str,
    now: u64,
) -> Result<Status> {
    let codes = parse(text)?;
    let stored = SecretString::new(
        codes
            .iter()
            .map(SecretString::expose)
            .collect::<Vec<_>>()
            .join("\n"),
    );
    vault.edit(
        id,
        expected_revision,
        ItemPatch {
            set_secrets: BTreeMap::from([(SECRET_FIELD.to_string(), stored)]),
            ..ItemPatch::default()
        },
        now,
    )?;
    status(vault, id)
}
