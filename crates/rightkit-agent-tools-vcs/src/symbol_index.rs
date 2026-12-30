//! Which files of a workspace can hold the definition of a name (`harness_options::symbol`).
//!
//! The index only rules files out. For each source file it keeps hashes of the words in it and, once
//! the file was parsed for some lookup, of the names it defines; never a span and never text. A
//! lookup lists the files, reads again those whose size, times or inode changed, and then parses the
//! few that are left from their present content. So a wrong or old entry can cost time, never show an
//! old span, and a hash collision costs one more parse.
//!
//! It is kept in memory for the last [`MAX_WORKSPACES`] workspaces and written to
//! `<state root>/symbol-index/<hash of the workspace path>.bin`, outside the workspace, where a
//! confined command cannot write. Nothing here belongs to a session, so none has to release it.

use crate::context::ToolContext;
use crate::read_file::PathAccess;
use crate::syntax::{Lang, MAX_SOURCE_BYTES};
use rightkit_agent_policy::{CapabilityClass, PermissionDecision, PermissionEngine};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Changes with the file format, the hash or what counts as a definition.
const MAGIC: &[u8; 8] = b"rksym\0\0\x01";
const MAX_WORKSPACES: usize = 4;
/// Word hashes kept for one workspace: 32 MiB. Files past it are read at every lookup.
const MAX_WORDS: usize = 8 * 1024 * 1024;
const MAX_INDEX_BYTES: u64 = 128 * 1024 * 1024;
const MAX_INDEX_FILES: usize = 16;
/// Changed files that make the index worth writing before [`SAVE_EVERY`] is over.
const SAVE_AT: usize = 200;
const SAVE_EVERY: Duration = Duration::from_secs(60);
const THREADS: usize = 4;

/// What tells one state of a file from another. The change time cannot be set back by a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub strpub use rightkit_agent_tools_fs_exec::file_stamp::{nanos, Stamp};

<[u32]>,
    defined: Option<Box<[u32]>>,
}

impl Entry {
    fn weight(&self) -> usize {
        self.words.len() + self.defined.as_ref().map_or(0, |names| names.len())
    }

    fn may_define(&self, name: u32) -> bool {
        self.defined
            .as_ref()
            .unwrap_or(&self.words)
            .binary_search(&name)
            .is_ok()
    }
}

/// A 32-bit hash of one word.
pub fn word_hash(word: &str) -> u32 {
    let hash = word.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    (hash ^ (hash >> 32)) as u32
}

/// Tells two contents apart; not a protection against someone who builds a collision.
pub fn content_hash(bytes: &[u8]) -> u64 {
    let mut hash = 0x9e37_79b9_7f4a_7c15_u64 ^ bytes.len() as u64;
    let (chunks, rest) = bytes.as_chunks::<8>();
    for chunk in chunks {
        hash = (hash ^ u64::from_le_bytes(*chunk))
            .wrapping_mul(0xff51_afd7_ed55_8ccd)
            .rotate_left(29);
    }
    for byte in rest {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
    }
    hash ^ (hash >> 32)
}

fn is_word_byte(byte: u8, dollar: bool) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80 || (dollar && byte == b'$')
}

fn is_word(name: &str, dollar: bool) -> bool {
    !name.is_empty() && name.bytes().all(|byte| is_word_byte(byte, dollar))
}

/// The hashes of all words in `text`, sorted, each once.
fn words(lang: Lang, text: &str) -> Box<[u32]> {
    let dollar = lang.is_script();
    let mut found: HashSet<u32> = HashSet::new();
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if !is_word_byte(bytes[at], dollar) {
            at += 1;
            continue;
        }
        let start = at;
        while at < bytes.len() && is_word_byte(bytes[at], dollar) {
            at += 1;
        }
        // The bytes on both sides are ASCII, so these are character boundaries.
        if let Some(word) = text.get(start..at) {
            found.insert(word_hash(word));
        }
    }
    sorted(found.into_iter().collect())
}

fn sorted(mut hashes: Vec<u32>) -> Box<[u32]> {
    hashes.sort_unstable();
    hashes.dedup();
    hashes.into_boxed_slice()
}

struct Index {
    file: Option<PathBuf>,
    entries: HashMap<String, Entry>,
    weight: usize,
    unsaved: usize,
    saved: Instant,
}

impl Index {
    fn open(file: Option<PathBuf>) -> Self {
        let entries = file.as_deref().and_then(load).unwrap_or_default();
        Self {
            weight: entries.values().map(Entry::weight).sum(),
            entries,
            file,
            unsaved: 0,
            saved: Instant::now(),
        }
    }

    fn insert(&mut self, file: String, entry: Entry) {
        self.remove(&file);
        if self.weight + entry.weight() > MAX_WORDS {
            return;
        }
        self.weight += entry.weight();
        self.unsaved += 1;
        self.entries.insert(file, entry);
    }

    fn remove(&mut self, file: &str) {
        if let Some(entry) = self.entries.remove(file) {
            self.weight -= entry.weight();
            self.unsaved += 1;
        }
    }

    fn save(&mut self) {
        let due =
            self.unsaved >= SAVE_AT || (self.unsaved > 0 && self.saved.elapsed() >= SAVE_EVERY);
        if !due {
            return;
        }
        self.saved = Instant::now();
        self.unsaved = 0;
        if let Some(file) = &self.file {
            if let Err(error) = store(file, &self.entries) {
                tracing::debug!(%error, "the symbol index was not written");
            }
        }
    }
}

/// The index of `root` (a resolved path), from memory, else from the state folder.
fn index_of(root: &Path) -> Arc<Mutex<Index>> {
    static OPEN: Mutex<Vec<(PathBuf, Arc<Mutex<Index>>)>> = Mutex::new(Vec::new());
    let mut open = OPEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let index = match open.iter().position(|(workspace, _)| workspace == root) {
        Some(at) => open.remove(at).1,
        None => Arc::new(Mutex::new(Index::open(index_file(root)))),
    };
    if open.len() == MAX_WORKSPACES {
        open.remove(0);
    }
    open.push((root.to_path_buf(), index.clone()));
    index
}

/// `None` in this crate's tests, which must not write to the user's state folder.
fn index_file(root: &Path) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    let digest = rightkit_crypto::sha256(root.as_os_str().as_encoded_bytes());
    let name = format!("{}.bin", rightkit_crypto::hex_encode(&digest[..16]));
    Some(
        rightkit_agent_config::state_root()?
            .join("symbol-index")
            .join(name),
    )
}

fn store(file: &Path, entries: &HashMap<String, Entry>) -> std::io::Result<()> {
    let Some(folder) = file.parent() else {
        return Ok(());
    };
    std::fs::create_dir_all(folder)?;
    let bytes = encode(entries);
    // Written beside it and renamed, so a reader sees the old index or the new one.
    let temporary = tempfile::NamedTempFile::new_in(folder)?;
    std::fs::write(temporary.path(), &bytes)?;
    temporary.persist(file).map_err(|error| error.error)?;
    drop_oldest(folder, file);
    Ok(())
}

/// Keep the newest indexes, `written` among them.
fn drop_oldest(folder: &Path, written: &Path) {
    let mut files: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path() != written)
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    if files.len() >= MAX_INDEX_FILES {
        files.sort();
        for (_, file) in &files[..files.len() + 1 - MAX_INDEX_FILES] {
            let _ = std::fs::remove_file(file);
        }
    }
}

fn load(file: &Path) -> Option<HashMap<String, Entry>> {
    if std::fs::metadata(file).ok()?.len() > MAX_INDEX_BYTES {
        return None;
    }
    decode(&std::fs::read(file).ok()?)
}

fn encode(entries: &HashMap<String, Entry>) -> Vec<u8> {
    fn hashes(out: &mut Vec<u8>, hashes: &[u32]) {
        out.extend((hashes.len() as u32).to_le_bytes());
        for hash in hashes {
            out.extend(hash.to_le_bytes());
        }
    }
    let settled: Vec<(&String, &Entry)> =
        entries.iter().filter(|(_, entry)| entry.settled).collect();
    let mut out = Vec::new();
    out.extend(MAGIC);
    out.extend((settled.len() as u32).to_le_bytes());
    for (file, entry) in settled {
        out.extend((file.len() as u32).to_le_bytes());
        out.extend(file.as_bytes());
        out.extend(entry.stamp.size.to_le_bytes());
        out.extend(entry.stamp.modified.to_le_bytes());
        out.extend(entry.stamp.changed.to_le_bytes());
        out.extend(entry.stamp.inode.to_le_bytes());
        out.extend(entry.content.to_le_bytes());
        hashes(&mut out, &entry.words);
        out.push(u8::from(entry.defined.is_some()));
        if let Some(defined) = &entry.defined {
            hashes(&mut out, defined);
        }
    }
    let check = content_hash(&out);
    out.extend(check.to_le_bytes());
    out
}

/// `None` for anything but a whole index of this version.
fn decode(bytes: &[u8]) -> Option<HashMap<String, Entry>> {
    struct Reader<'a>(&'a [u8]);
    impl<'a> Reader<'a> {
        fn take(&mut self, count: usize) -> Option<&'a [u8]> {
            let (taken, rest) = self.0.split_at_checked(count)?;
            self.0 = rest;
            Some(taken)
        }
        fn u32(&mut self) -> Option<u32> {
            Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
        }
        fn u64(&mut self) -> Option<u64> {
            Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
        }
        fn hashes(&mut self) -> Option<Box<[u32]>> {
            let count = self.u32()? as usize;
            let bytes = self.take(count.checked_mul(4)?)?;
            let (chunks, _) = bytes.as_chunks::<4>();
            Some(
                chunks
                    .iter()
                    .map(|chunk| u32::from_le_bytes(*chunk))
                    .collect(),
            )
        }
    }
    let (body, check) = bytes.split_at_checked(bytes.len().checked_sub(8)?)?;
    if content_hash(body) != u64::from_le_bytes(check.try_into().ok()?) {
        return None;
    }
    let mut reader = Reader(body);
    if reader.take(MAGIC.len())? != MAGIC {
        return None;
    }
    let count = reader.u32()?;
    let mut entries = HashMap::new();
    for _ in 0..count {
        let length = reader.u32()? as usize;
        let file = String::from_utf8(reader.take(length)?.to_vec()).ok()?;
        let stamp = Stamp {
            size: reader.u64()?,
            modified: reader.u64()? as i64,
            changed: reader.u64()? as i64,
            inode: reader.u64()?,
        };
        let content = reader.u64()?;
        let words = reader.hashes()?;
        let defined = match reader.take(1)? {
            [0] => None,
            _ => Some(reader.hashes()?),
        };
        entries.insert(
            file,
            Entry {
                stamp,
                settled: true,
                content,
                words,
                defined,
            },
        );
    }
    Some(entries)
}

/// One source file the walk found.
struct Listed {
    file: String,
    lang: Lang,
    /// `None` for a link: its own times say nothing about the file it names.
    stamp: Option<Stamp>,
}

/// The files that can define a name.
pub struct Candidates {
    /// Relative to the workspace, in path order.
    pub files: Vec<String>,
    /// Source files that were considered.
    pub considered: usize,
    pub stopped: Option<&'static str>,
    /// Vendored folders were passed by.
    pub left_out: bool,
    index: Arc<Mutex<Index>>,
}

impl Candidates {
    /// Remember which names `file` defines, now that its text (`content`) was parsed.
    pub fn learn(&self, file: &str, content: u64, defined: Vec<u32>) {
        let mut index = lock(&self.index);
        let index = &mut *index;
        if let Some(entry) = index.entries.get_mut(file) {
            if entry.content == content && entry.defined.is_none() {
                let defined = sorted(defined);
                index.weight += defined.len();
                index.unsaved += 1;
                entry.defined = Some(defined);
            }
        }
    }
}

impl Drop for Candidates {
    /// What the lookup learned is worth keeping for the next process.
    fn drop(&mut self) {
        lock(&self.index).save();
    }
}

fn lock(index: &Mutex<Index>) -> std::sync::MutexGuard<'_, Index> {
    index
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Whether the session may read `path`.
pub fn may_read(ctx: &ToolContext, path: &Path) -> bool {
    let policy_path = crate::read_file::policy_target_path(path, &ctx.workspace_root);
    crate::read_file::enforce_path_deny(ctx, path, PathAccess::Read).is_ok()
        && PermissionEngine::new()
            .evaluate(
                CapabilityClass::ReadFile,
                ctx.permission_mode,
                ctx.workspace_trust,
                Some(&policy_path),
                false,
            )
            .decision
            != PermissionDecision::Deny
}

/// The text of `file` when the session may read it, it is small enough and it is text.
pub fn readable(ctx: &ToolContext, file: &str) -> Option<(PathBuf, String)> {
    // The spelling the file tools resolve to, which is what the read ledgers are kept under.
    let path = crate::read_file::resolve_in_workspace(file, &ctx.workspace_root).ok()?;
    if !path.is_file() || !may_read(ctx, &path) {
        return None;
    }
    if std::fs::metadata(&path).map_or(true, |meta| meta.len() > MAX_SOURCE_BYTES) {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    Some((path, text))
}

fn stop_reason(ctx: &ToolContext, deadline: Instant) -> Option<&'static str> {
    if ctx
        .cancel_rx
        .as_ref()
        .is_some_and(|receiver| *receiver.borrow())
    {
        Some("cancelled")
    } else if Instant::now() > deadline {
        Some("5 s deadline reached; give a path")
    } else {
        None
    }
}

/// The source files under `root`, in path order, and why the walk stopped early.
fn list(
    ctx: &ToolContext,
    root: &Path,
    deadline: Instant,
    vendored: bool,
    left_out: &std::sync::atomic::AtomicBool,
) -> (Vec<Listed>, Option<&'static str>) {
    let (send, receive) = std::sync::mpsc::channel::<Result<Listed, &'static str>>();
    ignore::WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .require_git(crate::search::in_git(root))
        .filter_entry(crate::search::not_noise_dir)
        .threads(THREADS)
        .build_parallel()
        .run(|| {
            let send = send.clone();
            Box::new(move |entry| {
                if let Some(reason) = stop_reason(ctx, deadline) {
                    let _ = send.send(Err(reason));
                    return ignore::WalkState::Quit;
                }
                if !vendored
                    && entry.as_ref().is_ok_and(|entry| {
                        entry.depth() > 0
                            && entry.file_type().is_some_and(|kind| kind.is_dir())
                            && entry
                                .file_name()
                                .to_str()
                                .is_some_and(crate::search::is_vendored_name)
                    })
                {
                    left_out.store(true, std::sync::atomic::Ordering::Relaxed);
                    return ignore::WalkState::Skip;
                }
                let listed = entry.ok().and_then(|entry| {
                    let kind = entry.file_type()?;
                    if kind.is_dir() {
                        return None;
                    }
                    let lang = Lang::of(entry.path())?;
                    let relative = entry.path().strip_prefix(&ctx.workspace_root).ok()?;
                    Some(Listed {
                        file: relative.to_string_lossy().replace('\\', "/"),
                        lang,
                        stamp: if kind.is_file() {
                            Some(Stamp::of(&entry.metadata().ok()?))
                        } else {
                            None
                        },
                    })
                });
                if let Some(listed) = listed {
                    let _ = send.send(Ok(listed));
                }
                ignore::WalkState::Continue
            })
        });
    drop(send);
    let mut files = Vec::new();
    let mut stopped = None;
    for found in receive {
        match found {
            Ok(listed) => files.push(listed),
            Err(reason) => stopped = Some(reason),
        }
    }
    files.sort_by(|a, b| Path::new(&a.file).cmp(Path::new(&b.file)));
    (files, stopped)
}

/// The files under `root` that can define `name`, with the index brought up to date first.
pub fn candidates(
    ctx: &ToolContext,
    root: &Path,
    name: &str,
    deadline: Instant,
    vendored: bool,
) -> Candidates {
    let workspace = ctx
        .workspace_root
        .canonicalize()
        .unwrap_or_else(|_| ctx.workspace_root.clone());
    let index = index_of(&workspace);
    let left_out = std::sync::atomic::AtomicBool::new(false);
    let (listed, mut stopped) = list(ctx, root, deadline, vendored, &left_out);

    let mut held = lock(&index);
    if stopped.is_none() {
        forget_missing(&mut held, &listed, ctx, root, vendored);
    }
    let changed: Vec<&Listed> = listed
        .iter()
        .filter(|listed| {
            listed.stamp.is_some_and(|stamp| {
                held.entries
                    .get(&listed.file)
                    .is_none_or(|entry| entry.stamp != stamp || !entry.settled)
            })
        })
        .collect();
    let (read, unread) = read_changed(ctx, &changed, deadline);
    if unread {
        stopped = stopped.or_else(|| stop_reason(ctx, deadline));
    }
    let mut refused: HashSet<&str> = HashSet::new();
    for (listed, entry) in read {
        match entry {
            Some(entry) => {
                // Names learned from the same content still hold.
                let defined = held
                    .entries
                    .get(&listed.file)
                    .filter(|old| old.content == entry.content)
                    .and_then(|old| old.defined.clone());
                held.insert(listed.file.clone(), Entry { defined, ..entry });
            }
            None => {
                held.remove(&listed.file);
                refused.insert(listed.file.as_str());
            }
        }
    }
    held.save();

    let hash = word_hash(name);
    let files = listed
        .iter()
        .filter(|listed| !refused.contains(listed.file.as_str()))
        .filter(|listed| {
            // Without a trusted entry, or for a name that is no single word, the text decides.
            match held.entries.get(&listed.file) {
                Some(entry)
                    if listed.stamp == Some(entry.stamp)
                        && is_word(name, listed.lang.is_script()) =>
                {
                    entry.may_define(hash)
                }
                _ => true,
            }
        })
        .map(|listed| listed.file.clone())
        .collect();
    drop(held);
    Candidates {
        files,
        considered: listed.len() - refused.len(),
        stopped,
        index,
        left_out: left_out.into_inner(),
    }
}

/// Drop the entries of files below `root` that are not there any more.
fn forget_missing(
    index: &mut Index,
    listed: &[Listed],
    ctx: &ToolContext,
    root: &Path,
    vendored: bool,
) {
    let Ok(prefix) = root.strip_prefix(&ctx.workspace_root) else {
        return;
    };
    let there: HashSet<&str> = listed.iter().map(|listed| listed.file.as_str()).collect();
    let gone: Vec<String> = index
        .entries
        .keys()
        .filter(|file| Path::new(file).starts_with(prefix) && !there.contains(file.as_str()))
        // A walk that passed vendored folders by says nothing about their files.
        .filter(|file| vendored || !crate::search::in_vendored(Path::new(file)))
        .cloned()
        .collect();
    for file in gone {
        index.remove(&file);
    }
}

/// A new entry for each of `changed`, `None` for one that cannot be read, and whether some were not
/// reached.
fn read_changed<'a>(
    ctx: &ToolContext,
    changed: &[&'a Listed],
    deadline: Instant,
) -> (Vec<(&'a Listed, Option<Entry>)>, bool) {
    let read_one = |listed: &'a Listed| {
        // The time before the read: what is written during it counts as unsettled.
        let now = nanos(SystemTime::now());
        let entry = listed.stamp.and_then(|stamp| {
            let (_, text) = readable(ctx, &listed.file)?;
            Some(Entry {
                stamp,
                settled: stamp.is_settled(now),
                content: content_hash(text.as_bytes()),
                words: words(listed.lang, &text),
                defined: None,
            })
        });
        (listed, entry)
    };
    let read_some = |files: &[&'a Listed]| {
        let mut read = Vec::with_capacity(files.len());
        for listed in files {
            if stop_reason(ctx, deadline).is_some() {
                break;
            }
            read.push(read_one(listed));
        }
        read
    };
    let read: Vec<_> = if changed.len() < 64 {
        read_some(changed)
    } else {
        let read_some = &read_some;
        std::thread::scope(|scope| {
            let parts: Vec<_> = changed
                .chunks(changed.len().div_ceil(THREADS))
                .map(|part| scope.spawn(move || read_some(part)))
                .collect();
            parts
                .into_iter()
                .flat_map(|part| part.join().unwrap_or_default())
                .collect()
        })
    };
    let unread = read.len() < changed.len();
    (read, unread)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
    use tempfile::tempdir;

    fn entry(words: &[&str], defined: Option<&[&str]>) -> Entry {
        let hashes = |words: &[&str]| sorted(words.iter().map(|word| word_hash(word)).collect());
        Entry {
            stamp: Stamp {
                size: 7,
                modified: -5,
                changed: 9,
                inode: 11,
            },
            settled: true,
            content: 13,
            words: hashes(words),
            defined: defined.map(hashes),
        }
    }

    fn files(root: &Path, name: &str) -> Vec<String> {
        let ctx = ToolContext::new("s1", root, PermissionMode::Bypass, WorkspaceTrust::Trusted);
        candidates(
            &ctx,
            root,
            name,
            Instant::now() + Duration::from_secs(5),
            true,
        )
        .files
        .clone()
    }

    #[test]
    fn an_index_survives_a_round_trip_and_a_damaged_one_is_dropped() {
        let mut entries = HashMap::new();
        entries.insert("src/a.rs".to_string(), entry(&["fn", "a"], Some(&["a"])));
        entries.insert("ü.py".to_string(), entry(&[], None));
        let mut unsettled = entry(&["x"], None);
        unsettled.settled = false;
        let mut with_unsettled = entries.clone();
        with_unsettled.insert("b.rs".to_string(), unsettled);
        let bytes = encode(&with_unsettled);
        assert_eq!(decode(&bytes), Some(entries));
        for at in [0, 20, bytes.len() / 2, bytes.len() - 1] {
            let mut damaged = bytes.clone();
            damaged[at] ^= 1;
            assert_eq!(decode(&damaged), None, "byte {at}");
        }
        assert_eq!(decode(&bytes[..bytes.len() - 9]), None);
        assert_eq!(decode(b""), None);
    }

    #[test]
    fn a_stored_index_is_read_back_and_old_ones_are_dropped() {
        let folder = tempdir().unwrap();
        let mut entries = HashMap::new();
        entries.insert("a.rs".to_string(), entry(&["a"], None));
        for n in 0..MAX_INDEX_FILES + 3 {
            store(&folder.path().join(format!("{n}.bin")), &entries).unwrap();
        }
        let count = std::fs::read_dir(folder.path()).unwrap().count();
        assert_eq!(count, MAX_INDEX_FILES);
        let last = folder.path().join(format!("{}.bin", MAX_INDEX_FILES + 2));
        assert_eq!(load(&last), Some(entries));
    }

    #[test]
    fn words_are_whole_words() {
        let rust = words(Lang::Rust, "fn über_x(a$b) {}");
        for word in ["fn", "über_x", "a", "b"] {
            assert!(rust.binary_search(&word_hash(word)).is_ok(), "{word}");
        }
        assert!(rust.binary_search(&word_hash("x")).is_err());
        let script = words(Lang::JavaScript, "a$b");
        assert!(script.binary_search(&word_hash("a$b")).is_ok());
    }

    #[test]
    fn a_changed_a_new_and_a_deleted_file_are_noticed() {
        let root = tempdir().unwrap();
        std::fs::write(root.path().join("a.rs"), "fn one() {}\n").unwrap();
        std::fs::write(root.path().join("b.rs"), "fn two() {}\n").unwrap();
        assert_eq!(files(root.path(), "one"), ["a.rs"]);
        // Same length, and within the same second.
        std::fs::write(root.path().join("a.rs"), "fn six() {}\n").unwrap();
        std::fs::write(root.path().join("c.rs"), "fn one() {}\n").unwrap();
        assert_eq!(files(root.path(), "one"), ["c.rs"]);
        assert_eq!(files(root.path(), "six"), ["a.rs"]);
        std::fs::remove_file(root.path().join("c.rs")).unwrap();
        assert!(files(root.path(), "one").is_empty());
    }

    #[test]
    fn a_file_that_only_uses_the_name_is_left_out_once_it_was_parsed() {
        let root = tempdir().unwrap();
        let text = "fn caller() { one() }\n";
        std::fs::write(root.path().join("a.rs"), text).unwrap();
        let ctx = ToolContext::new(
            "s1",
            root.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let first = candidates(&ctx, root.path(), "one", deadline, true);
        assert_eq!(first.files, ["a.rs"]);
        first.learn("a.rs", 1, vec![]);
        assert_eq!(files(root.path(), "one"), ["a.rs"], "other content");
        first.learn(
            "a.rs",
            content_hash(text.as_bytes()),
            vec![word_hash("caller")],
        );
        assert!(files(root.path(), "one").is_empty());
        assert_eq!(files(root.path(), "caller"), ["a.rs"]);
    }

    #[test]
    fn a_name_that_is_no_word_is_decided_by_the_text() {
        let root = tempdir().unwrap();
        std::fs::write(root.path().join("a.rs"), "fn one() {}\n").unwrap();
        assert_eq!(files(root.path(), "no-word"), ["a.rs"]);
    }

    #[test]
    fn the_index_stops_growing_at_its_limit() {
        let mut index = Index::open(None);
        index.weight = MAX_WORDS;
        index.insert("a.rs".into(), entry(&["a"], None));
        assert!(index.entries.is_empty());
        index.weight = 0;
        index.insert("a.rs".into(), entry(&["a"], None));
        assert_eq!(index.weight, 1);
        index.remove("a.rs");
        assert_eq!(index.weight, 0);
    }
}
