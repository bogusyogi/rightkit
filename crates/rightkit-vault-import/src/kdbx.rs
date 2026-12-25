//! KeePass KDBX 3.1 and KDBX 4 databases, read with the `keepass` crate. A password, a key file, or both open the
//! database; a wrong one and an altered file give the same error. Each entry becomes a login, or a note when it holds
//! only notes, and groups become folders. The recycle bin, entry history, attachments, times and auto-type are not read.
//! The key-derivation cost a file asks for is bounded before anything is derived.

use keepass::db::{Entry, GroupId, GroupRef};
use keepass::{Database, DatabaseKey};
use rightkit_password_vault::{ItemKind, SecretString};

use crate::assemble::{Collector, Work};
use crate::error::{Error, Result};
use crate::model::{ImportBatch, Limits, SourceFormat};

/// The first eight bytes of every KDBX file.
const KDBX_MAGIC: [u8; 8] = [0x03, 0xD9, 0xA2, 0x9A, 0x67, 0xFB, 0x4B, 0xB5];
/// Most memory, passes, lanes and AES rounds a file may ask for, and the most memory times passes, in bytes.
const MAX_KDF_MEMORY: u64 = 1 << 30;
const MAX_KDF_PASSES: u64 = 1_000;
const MAX_KDF_LANES: u64 = 64;
const MAX_KDF_ROUNDS: u64 = 200_000_000;
const MAX_KDF_WORK: u64 = 64 << 30;
/// Deepest group nesting accepted. A deeper tree is refused rather than walked without limit.
const MAX_GROUP_DEPTH: usize = 64;

pub(crate) fn import(
    bytes: &[u8],
    password: Option<&SecretString>,
    key_file: Option<&[u8]>,
    limits: &Limits,
) -> Result<ImportBatch> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooLarge {
            limit: limits.max_bytes,
        });
    }
    if key_file.is_some_and(|k| k.len() > limits.max_bytes) {
        return Err(Error::TooLarge {
            limit: limits.max_bytes,
        });
    }
    if !bytes.starts_with(&KDBX_MAGIC) {
        return Err(Error::format("header", "not a KeePass KDBX database"));
    }
    let major = bytes
        .get(10..12)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map(u16::from_le_bytes)
        .unwrap_or(0);
    if major != 3 && major != 4 {
        return Err(Error::Unsupported(
            "this KeePass database is not KDBX 3.1 or 4: save it again as KDBX 4 and import that",
        ));
    }
    if password.is_none() && key_file.is_none() {
        return Err(Error::Invalid {
            what: "password",
            reason: "a KeePass database needs a password, a key file, or both",
        });
    }
    check_kdf(bytes, major)?;
    let mut key = DatabaseKey::new();
    if let Some(p) = password {
        if p.is_empty() {
            return Err(Error::Invalid {
                what: "password",
                reason: "the password is empty",
            });
        }
        key = key.with_password(p.expose());
    }
    if let Some(file) = key_file {
        let mut reader: &[u8] = file;
        key = key
            .with_keyfile(&mut reader)
            .map_err(|_| Error::format("key file", "not a readable KeePass key file"))?;
    }
    let mut source: &[u8] = bytes;
    let db = Database::open(&mut source, key).map_err(|_| Error::Open)?;

    let mut c = Collector::new(SourceFormat::KeepassKdbx, *limits);
    let mut count = 0usize;
    let bin = db.recycle_bin().map(|group| group.id());
    walk_group(&mut c, &db.root(), bin, "", 0, &mut count)?;
    c.note(
        "The KeePass recycle bin, entry history, attachments, times and auto-type are not read.",
    );
    c.note("Passkeys are not imported from KeePass databases: a site that used one must be registered again.");
    Ok(c.finish())
}

fn number(bytes: &[u8]) -> Option<u64> {
    match bytes.len() {
        4 => Some(u64::from(u32::from_le_bytes(bytes.try_into().ok()?))),
        8 => Some(u64::from_le_bytes(bytes.try_into().ok()?)),
        _ => None,
    }
}

/// Takes `n` bytes from the front of `rest`.
fn take<'a>(rest: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, tail) = rest.split_at_checked(n)?;
    *rest = tail;
    Some(head)
}

/// Takes a little-endian length of `width` bytes, then that many bytes.
fn take_sized<'a>(rest: &mut &'a [u8], width: usize) -> Option<&'a [u8]> {
    let length = take(rest, width)?
        .iter()
        .rev()
        .fold(0usize, |n, b| (n << 8) | usize::from(*b));
    take(rest, length)
}

/// The key-derivation numbers in the file's plain header: a KDBX 3 rounds field (6), or the KDBX 4 parameter list (11).
fn kdf_numbers(bytes: &[u8], major: u16) -> Option<Vec<(u8, u64)>> {
    let mut rest = bytes.get(12..)?;
    let mut found = Vec::new();
    loop {
        let id = *take(&mut rest, 1)?.first()?;
        let data = take_sized(&mut rest, if major == 4 { 4 } else { 2 })?;
        match (major, id) {
            (_, 0) => return Some(found),
            (3, 6) => found.push((b'R', number(data)?)),
            (4, 11) => {
                let mut list = data.get(2..)?;
                while *take(&mut list, 1)?.first()? != 0 {
                    let name = take_sized(&mut list, 4)?;
                    let value = take_sized(&mut list, 4)?;
                    if let [name @ (b'M' | b'I' | b'P' | b'R')] = name {
                        found.push((*name, number(value)?));
                    }
                }
            }
            _ => {}
        }
    }
}

/// Refuses a file that asks for more memory or time than a real database does, before any key is derived.
fn check_kdf(bytes: &[u8], major: u16) -> Result<()> {
    let numbers = kdf_numbers(bytes, major)
        .ok_or_else(|| Error::format("header", "the KeePass header is not readable"))?;
    let (mut memory, mut passes) = (0u64, 0u64);
    let mut accepted = true;
    for (name, value) in numbers {
        accepted &= match name {
            b'M' => {
                memory = value;
                value <= MAX_KDF_MEMORY
            }
            b'I' => {
                passes = value;
                value <= MAX_KDF_PASSES
            }
            b'P' => value <= MAX_KDF_LANES,
            _ => value <= MAX_KDF_ROUNDS,
        };
    }
    if accepted && memory.saturating_mul(passes) <= MAX_KDF_WORK {
        Ok(())
    } else {
        Err(Error::Invalid {
            what: "key derivation",
            reason: "the database asks for more memory or time than an import allows",
        })
    }
}

fn walk_group(
    c: &mut Collector,
    group: &GroupRef<'_>,
    bin: Option<GroupId>,
    path: &str,
    depth: usize,
    count: &mut usize,
) -> Result<()> {
    if depth > MAX_GROUP_DEPTH {
        return Err(Error::format(
            "group tree",
            "the groups are nested too deeply",
        ));
    }
    if bin == Some(group.id()) {
        return Ok(());
    }
    for entry in group.entries() {
        *count += 1;
        let record = format!("entry {count}");
        let folder = (!path.is_empty()).then(|| path.to_string());
        entry_kdbx(c, &entry, &record, folder)?;
    }
    for sub in group.groups() {
        let child = if path.is_empty() {
            sub.name.clone()
        } else {
            format!("{path}/{}", sub.name)
        };
        walk_group(c, &sub, bin, &child, depth + 1, count)?;
    }
    Ok(())
}

/// The name of a field as the report shows it: printable characters only, at most 40.
fn shown(name: &str) -> String {
    name.chars()
        .filter(|ch| ch.is_ascii_graphic() || *ch == ' ')
        .take(40)
        .collect()
}

fn entry_kdbx(
    c: &mut Collector,
    entry: &Entry,
    record: &str,
    folder: Option<String>,
) -> Result<()> {
    let title = entry.get_title().unwrap_or("");
    let mut w = Work::new(record, title, ItemKind::Login);
    w.folder = folder;
    w.meta.tags = entry.tags.clone();
    if let Some(user) = entry.get_username() {
        w.username = Some(user.to_string());
    }
    if let Some(url) = entry.get_url() {
        w.url(url);
    }
    if let Some(password) = entry.get_password() {
        w.secret("password", password);
    }
    let mut names: Vec<&String> = entry.fields.keys().collect();
    names.sort();
    for name in names {
        let key = name.as_str();
        if matches!(key, "Title" | "UserName" | "Password" | "URL") {
            continue;
        }
        let Some(value) = entry.get(key) else {
            w.unmapped(format!("field `{}` (not text)", shown(key)));
            continue;
        };
        match key {
            "Notes" => w.secret("note", value),
            "otp" | "TimeOtp-Secret-Base32" => {
                if w.secrets.contains_key("totp_seed") {
                    w.custom_secret(key, value);
                } else {
                    w.secret("totp_seed", value);
                }
            }
            _ => w.custom_secret(key, value),
        }
    }
    let has_login = w.username.as_deref().is_some_and(|u| !u.trim().is_empty())
        || !w.urls.iter().all(|u| u.trim().is_empty())
        || w.secrets.contains_key("password")
        || w.secrets.contains_key("totp_seed");
    if !has_login && w.secrets.contains_key("note") {
        w.kind = ItemKind::Note;
    }
    c.accept(w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(major: u8) -> Vec<u8> {
        let mut file = KDBX_MAGIC.to_vec();
        file.extend_from_slice(&[0x01, 0x00, major, 0x00]);
        file.extend_from_slice(&[0u8; 64]);
        file
    }

    /// A small KDBX 4 database with one entry in the group `Work`.
    fn database(password: &str) -> Result<Vec<u8>> {
        let mut db = Database::new();
        db.config.kdf_config = keepass::config::KdfConfig::Aes { rounds: 10 };
        {
            let mut root = db.root_mut();
            let mut group = root.add_group();
            group.name = "Work".to_string();
            let mut entry = group.add_entry();
            entry.set_unprotected("Title", "Acme");
            entry.set_unprotected("UserName", "alice");
            entry.set_protected("Password", "synthetic-1");
            entry.tags = vec!["office".to_string()];
        }
        let mut file = Vec::new();
        db.save(&mut file, DatabaseKey::new().with_password(password))
            .map_err(|_| Error::Crypto("writing the test database"))?;
        Ok(file)
    }

    fn limits() -> Limits {
        Limits::default()
    }

    #[test]
    fn a_file_without_the_kdbx_signature_is_refused() -> Result<()> {
        let password = SecretString::new("correct horse".to_string());
        let refused = import(
            b"<KeePassFile></KeePassFile>",
            Some(&password),
            None,
            &limits(),
        );
        assert!(matches!(refused, Err(Error::Format { .. })));
        Ok(())
    }

    #[test]
    fn a_kdbx_version_other_than_3_or_4_is_refused_by_name() -> Result<()> {
        let password = SecretString::new("correct horse".to_string());
        let refused = import(&header(2), Some(&password), None, &limits());
        assert!(matches!(refused, Err(Error::Unsupported(_))));
        Ok(())
    }

    #[test]
    fn opening_needs_a_password_or_a_key_file() -> Result<()> {
        let refused = import(&header(4), None, None, &limits());
        assert!(matches!(refused, Err(Error::Invalid { .. })));
        let empty = SecretString::new(String::new());
        let refused = import(&header(4), Some(&empty), None, &limits());
        assert!(matches!(refused, Err(Error::Invalid { .. })));
        Ok(())
    }

    #[test]
    fn a_database_opens_and_a_wrong_password_and_an_altered_file_give_the_same_refusal(
    ) -> Result<()> {
        let right = SecretString::new("correct horse".to_string());
        let file = database("correct horse")?;
        let batch = import(&file, Some(&right), None, &limits())?;
        assert_eq!(batch.items.len(), 1);
        let item = batch.items.first().ok_or(Error::Open)?;
        assert_eq!(item.title, "Acme");
        assert_eq!(item.username.as_deref(), Some("alice"));
        assert_eq!(item.folder.as_deref(), Some("Work"));
        assert_eq!(item.meta.tags, vec!["office".to_string()]);
        assert_eq!(
            item.secrets.get("password").map(SecretString::expose),
            Some("synthetic-1")
        );

        let wrong = SecretString::new("wrong horse".to_string());
        assert!(matches!(
            import(&file, Some(&wrong), None, &limits()),
            Err(Error::Open)
        ));
        let mut altered = file;
        if let Some(byte) = altered.last_mut() {
            *byte ^= 1;
        }
        let middle = altered.len() / 2;
        if let Some(byte) = altered.get_mut(middle) {
            *byte ^= 1;
        }
        assert!(matches!(
            import(&altered, Some(&right), None, &limits()),
            Err(Error::Open)
        ));
        Ok(())
    }

    #[test]
    fn an_entry_with_only_notes_and_blank_login_fields_is_a_note() -> Result<()> {
        let mut db = Database::new();
        db.config.kdf_config = keepass::config::KdfConfig::Aes { rounds: 10 };
        {
            let mut root = db.root_mut();
            let mut entry = root.add_entry();
            entry.set_unprotected("Title", "Made up");
            entry.set_unprotected("UserName", "");
            entry.set_unprotected("URL", "");
            entry.set_unprotected("Notes", "made-up words");
        }
        let mut file = Vec::new();
        db.save(&mut file, DatabaseKey::new().with_password("correct horse"))
            .map_err(|_| Error::Crypto("writing the test database"))?;
        let password = SecretString::new("correct horse".to_string());
        let batch = import(&file, Some(&password), None, &limits())?;
        assert_eq!(batch.items[0].kind, ItemKind::Note);
        Ok(())
    }

    #[test]
    fn a_file_that_asks_for_too_much_work_is_refused_before_any_key_is_derived() -> Result<()> {
        let password = SecretString::new("correct horse".to_string());
        let mut old = header(3);
        old.truncate(12);
        old.extend_from_slice(&[6, 8, 0]);
        old.extend_from_slice(&u64::MAX.to_le_bytes());
        old.extend_from_slice(&[0, 0, 0]);
        let refused = import(&old, Some(&password), None, &limits());
        assert!(matches!(refused, Err(Error::Invalid { .. })));

        let mut list = vec![0, 1, 0x05, 1, 0, 0, 0, b'M', 8, 0, 0, 0];
        list.extend_from_slice(&(1u64 << 40).to_le_bytes());
        list.push(0);
        let mut new = header(4);
        new.truncate(12);
        new.push(11);
        new.extend_from_slice(&(list.len() as u32).to_le_bytes());
        new.extend_from_slice(&list);
        new.extend_from_slice(&[0, 0, 0, 0, 0]);
        let refused = import(&new, Some(&password), None, &limits());
        assert!(matches!(refused, Err(Error::Invalid { .. })));

        let mut cut = header(4);
        cut.truncate(14);
        let refused = import(&cut, Some(&password), None, &limits());
        assert!(matches!(refused, Err(Error::Format { .. })));
        Ok(())
    }

    #[test]
    fn an_input_over_the_byte_limit_is_refused_before_it_is_opened() -> Result<()> {
        let password = SecretString::new("correct horse".to_string());
        let small = Limits {
            max_bytes: 40,
            ..Limits::default()
        };
        let refused = import(&header(4), Some(&password), None, &small);
        assert!(matches!(refused, Err(Error::TooLarge { .. })));
        Ok(())
    }
}
