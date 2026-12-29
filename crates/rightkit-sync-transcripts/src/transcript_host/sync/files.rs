//! Bounded reads and atomic writes of the state files, and the guarded ledger storage.

use super::*;

pub(in crate::transcript_host) fn too_large() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "state file larger than its cap")
}

/// Open a state file for reading without following a link at its name (`O_NOFOLLOW` on Unix,
/// the reparse point itself on Windows). Only a regular file opens. The data root belongs to the
/// host, so the parent directories and the hard-link count are not checked. Errors carry no
/// path.
pub(in crate::transcript_host) fn open_state_file(path: &Path) -> io::Result<std::fs::File> {
    rightkit_fs::open_read_nofollow(path, &rightkit_fs::ReadOptions::new()).map_err(|error| {
        match error {
            rightkit_fs::FsError::Io { source, .. } => source,
            _ => io::Error::new(
                io::ErrorKind::InvalidData,
                "state file is a link or not a regular file",
            ),
        }
    })
}

/// One no-follow handle, a byte cap checked on that handle before any byte is read and again
/// while reading (a file that grows meanwhile), no second open. A file over the cap is an error,
/// never a truncated success. A missing file is an error of kind `NotFound`.
pub(in crate::transcript_host) fn read_capped(path: &Path, cap: u64) -> io::Result<Vec<u8>> {
    let file = open_state_file(path)?;
    if file.metadata()?.len() > cap {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take(cap.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(too_large());
    }
    Ok(bytes)
}

/// Decode one JSON document by streaming it through one no-follow handle and a byte cap, keeping
/// only what `T` keeps. `Ok(None)`: no such file. A file over the cap, one that does not decode
/// as `T` and a read error are `Err` (the error text never quotes the file).
pub(super) fn stream_json<T: serde::de::DeserializeOwned>(
    path: &Path,
    cap: u64,
) -> io::Result<Option<T>> {
    let file = match open_state_file(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if file.metadata()?.len() > cap {
        return Err(too_large());
    }
    let mut limited = file.take(cap.saturating_add(1));
    let parsed = serde_json::from_reader::<_, T>(BufReader::new(&mut limited));
    if limited.limit() == 0 {
        return Err(too_large());
    }
    parsed.map(Some).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("state file does not decode ({:?})", error.classify()),
        )
    })
}

/// Whole-file atomic replacement through `rightkit_fs::atomic`: parent directories created, temp
/// file fsynced and renamed over the old one. One attempt; the error is reported. This is the
/// same function as the private one in `transcripts`; delete this copy when that one is made
/// `pub(crate)`.
pub(in crate::transcript_host) fn replace_file_atomically(
    path: &Path,
    bytes: &[u8],
) -> io::Result<()> {
    let options = rightkit_fs::atomic::AtomicWriteOptions {
        create_parents: true,
        ..Default::default()
    };
    rightkit_fs::atomic::atomic_write_with_options(path, options, |file| file.write_all(bytes))
        .map_err(|error| match error {
            rightkit_fs::FsError::Io { source, .. }
            | rightkit_fs::FsError::ReplacedButDirSyncFailed { source, .. } => source,
            _ => io::Error::other("atomic write refused"),
        })
}

/// The account scope a state file is bound to (`Ok(None)`: no file, or a file without a scope).
/// One no-follow handle. The scope is the first field the engine writes, so the first 4,096 bytes
/// answer it; a file that does not show it there is streamed through the same handle from the
/// start (byte cap checked on the handle and while reading).
pub(super) fn read_scope(path: &Path, cap: u64) -> io::Result<Option<String>> {
    #[derive(Deserialize)]
    struct ScopeOnly {
        #[serde(default)]
        scope: Option<String>,
    }
    let mut file = match open_state_file(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if file.metadata()?.len() > cap {
        return Err(too_large());
    }
    let mut head = Vec::with_capacity(4096);
    (&mut file).take(4096).read_to_end(&mut head)?;
    match scope_of_head(&head) {
        ScopeState::Bound(scope) => return Ok(Some(scope)),
        ScopeState::Unbound => return Ok(None),
        ScopeState::Unknown => {}
    }
    file.seek(SeekFrom::Start(0))?;
    let mut limited = file.take(cap.saturating_add(1));
    let parsed = serde_json::from_reader::<_, ScopeOnly>(BufReader::new(&mut limited));
    if limited.limit() == 0 {
        return Err(too_large());
    }
    parsed.map(|state| state.scope).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("state file does not decode ({:?})", error.classify()),
        )
    })
}

/// Keys of a JSON object, collected up to `MAX_OUTBOX_ENTRIES`; the values are skipped.
#[derive(Default)]
pub(super) struct KeySet(pub(super) Vec<String>);

impl<'de> Deserialize<'de> for KeySet {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeysVisitor;
        impl<'de> Visitor<'de> for KeysVisitor {
            type Value = KeySet;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<KeySet, A::Error> {
                let mut keys = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    if keys.len() >= MAX_OUTBOX_ENTRIES {
                        return Err(<A::Error as serde::de::Error>::custom(
                            "more ids than the cap",
                        ));
                    }
                    map.next_value::<IgnoredAny>()?;
                    keys.push(key);
                }
                Ok(KeySet(keys))
            }
        }
        deserializer.deserialize_map(KeysVisitor)
    }
}

/// The scope a ledger is bound to and the ids of the records it knows on the remote.
pub(super) struct LedgerIds {
    pub(super) scope: Option<String>,
    pub(super) remote_ids: Vec<String>,
}

pub(super) fn read_ledger_ids(path: &Path) -> io::Result<LedgerIds> {
    #[derive(Deserialize)]
    struct Shape {
        #[serde(default)]
        scope: Option<String>,
        #[serde(default)]
        remote_versions: KeySet,
    }
    Ok(match stream_json::<Shape>(path, MAX_LEDGER_FILE_BYTES)? {
        Some(shape) => LedgerIds {
            scope: shape.scope,
            remote_ids: shape.remote_versions.0,
        },
        None => LedgerIds {
            scope: None,
            remote_ids: Vec::new(),
        },
    })
}

/// Counts the elements of the ledger's collections while decoding, keeping none of them.
pub(super) struct Tally {
    pub(super) remaining: Cell<usize>,
    pub(super) over: Cell<bool>,
}

impl Tally {
    pub(super) fn take<E: serde::de::Error>(&self) -> Result<(), E> {
        match self.remaining.get().checked_sub(1) {
            Some(left) => {
                self.remaining.set(left);
                Ok(())
            }
            None => {
                self.over.set(true);
                Err(E::custom("ledger holds more entries than the cap"))
            }
        }
    }
}

pub(super) struct CountSeed<'a>(pub(super) &'a Tally);

impl<'de> DeserializeSeed<'de> for CountSeed<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(CountVisitor(self.0))
    }
}

pub(super) struct CountVisitor<'a>(pub(super) &'a Tally);

impl<'de> Visitor<'de> for CountVisitor<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a map or a list")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while map.next_key::<IgnoredAny>()?.is_some() {
            map.next_value::<IgnoredAny>()?;
            self.0.take::<A::Error>()?;
        }
        Ok(())
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {
            self.0.take::<A::Error>()?;
        }
        Ok(())
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<(), E> {
        Ok(())
    }
}

pub(super) struct ShapeVisitor<'a>(pub(super) &'a Tally);

impl<'de> Visitor<'de> for ShapeVisitor<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a ledger")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "tombstones" | "pending_tombstones" | "remote_versions" | "aliases"
                | "pending_uploads" | "pending_apply" | "flags" | "withheld" | "extras" => {
                    map.next_value_seed(CountSeed(self.0))?;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(())
    }
}

/// Refuse a ledger with more than `MAX_LEDGER_ENTRIES` collection elements. Only the cap is
/// judged here: a ledger that does not decode is left to the engine, which treats it as corrupt
/// and starts from an empty ledger (a full replay).
pub(super) fn check_ledger_entries(bytes: &[u8]) -> Result<(), String> {
    let tally = Tally {
        remaining: Cell::new(MAX_LEDGER_ENTRIES),
        over: Cell::new(false),
    };
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let _ = (&mut deserializer).deserialize_map(ShapeVisitor(&tally));
    if tally.over.get() {
        Err("cloud sync ledger holds more entries than the cap".to_string())
    } else {
        Ok(())
    }
}

/// The engine's ledger storage: bounded and no-follow on load, bounded on save, atomic and
/// owner-only on save through `FileStorage`, and every save goes through the [`LedgerGuard`]
/// (the disk must still equal what was loaded or last written, and the account may change only to
/// the one the host established). A ledger over a cap is an `Err` that fails the engine build; the
/// file is never truncated or replaced because of it.
pub(super) struct BoundedLedgerStorage {
    pub(super) path: PathBuf,
    pub(super) writer: FileStorage,
    pub(super) guard: Arc<LedgerGuard>,
}

impl BoundedLedgerStorage {
    pub(super) fn new(path: PathBuf, guard: Arc<LedgerGuard>) -> Self {
        Self {
            writer: FileStorage::new(path.clone()),
            path,
            guard,
        }
    }
}

impl LedgerStorage for BoundedLedgerStorage {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        let bytes = match read_capped(&self.path, MAX_LEDGER_FILE_BYTES) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.guard.record_loaded(None);
                return Ok(None);
            }
            Err(error) => return Err(format!("read cloud sync ledger: {error}")),
        };
        check_ledger_entries(&bytes)?;
        self.guard.record_loaded(Some(&bytes));
        Ok(Some(bytes))
    }

    fn save(&self, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() as u64 > MAX_LEDGER_FILE_BYTES {
            return Err("cloud sync ledger is larger than its cap".to_string());
        }
        self.guard
            .replace(bytes, |bytes| self.writer.save_locked(bytes))
    }
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

pub(super) struct StatePaths {
    pub(super) host: Arc<dyn TranscriptHost>,
    pub(super) transport: Arc<dyn SyncTransport>,
    pub(super) files: StateFileNames,
}

impl StatePaths {
    /// A state file of the transport's environment.
    pub(super) fn env(&self, base: &str) -> PathBuf {
        self.host.data_file(&self.transport.state_file_name(base))
    }

    /// A file under the data root that is not environment namespaced.
    pub(super) fn root(&self, base: &str) -> PathBuf {
        self.host.data_file(base)
    }

    /// The account a ledger already belongs to, so an account switch made before an upgrade is
    /// not silently adopted. The legacy acknowledgement file is consulted only when the
    /// transport says the legacy state belongs to its environment. `Ok(None)` means there is no
    /// such file or it has no scope; a file that cannot be read, is over its cap or does not
    /// decode is an `Err`, never `None`, so an unreadable anchor cannot make the live account
    /// look like the acknowledged one.
    pub(super) fn acknowledged_scope(&self) -> Result<Option<String>, String> {
        let ledger = read_scope(&self.env(&self.files.ledger), MAX_LEDGER_FILE_BYTES)
            .map_err(|error| format!("read cloud sync ledger scope: {error}"))?;
        if ledger.is_some() || !self.transport.legacy_import() {
            return Ok(ledger);
        }
        read_scope(
            &self.root(&self.files.legacy_acks),
            MAX_LEGACY_ACKS_FILE_BYTES,
        )
        .map_err(|error| format!("read legacy acknowledgement scope: {error}"))
    }

    /// The acknowledged scope, read only when `authorize_scope` can use it: while the consent
    /// holds no authorized scope or no legacy scope yet. Once both are stored the ledger is not
    /// read here at all, so an unreadable ledger cannot block an account that is already
    /// authorized (the engine's own load reports it).
    pub(super) fn anchor_for(
        &self,
        binding: &ConsentScopeBinding,
    ) -> Result<Option<String>, String> {
        if binding.authorized_scope.is_some() && binding.legacy_scope.is_some() {
            return Ok(None);
        }
        self.acknowledged_scope()
    }
}

// ---------------------------------------------------------------------------
// Consent: the one user-facing switch, persisted per device. Absent state is OFF.
// ---------------------------------------------------------------------------
