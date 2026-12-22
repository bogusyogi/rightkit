// Disk cache for Gmail attachment BYTES, keyed by (account_id, message_id,
// attachment_id). Backed by RightKit's `rightkit-cache` byte cache: LRU
// eviction under a hard byte cap, atomic writes, and one group per account so
// `clear_account` drops that account's entries without an index file.
//
// Why: attachment previews/downloads/drag-outs re-fetch the full attachment
// bytes from the Gmail API on every open (see attachments::download_attachment
// call sites in engine_api/attachments.rs, which runs in the core process and is the one
// process that reads and writes this cache). A cache hit works with no
// network at all.
//
// Layout: this cache and the remote-image cache are two namespaces of one
// `rightkit_cache::CacheSet` rooted at `<data dir>`, so they share one combined
// byte budget (`SHARED_BUDGET_BYTES`), enforced after every write.
// Attachments live in `<data dir>/attachcache/<shard>/<key>-<account group>`.
//
// At rest: every entry of both namespaces is sealed with AES-256-GCM
// (`rightkit-crypto`), bound to its slot, under the key the host keeps in the
// OS credential store. Read and write through `read_sealed`/`write_sealed`.

use rightkit_cache::{CacheSet, Config, DiskCache, Key};
use rightkit_crypto::aead::{self, Cipher};
use std::sync::OnceLock;

/// Namespace (and folder name) of the attachment cache under the data dir.
pub(crate) const ATTACH_NAMESPACE: &str = "attachcache";

/// Namespace of the remote and inline image cache.
const IMAGE_NAMESPACE: &str = "imgcache";

/// Present in the attachment namespace once both namespaces hold sealed entries only.
const SEALED_MARKER: &str = "sealed-entries-v1";

/// Combined cap on attachment and remote-image bytes together. Documented here
/// so it's easy to surface as a Settings control later (not built in this lane).
pub const SHARED_BUDGET_BYTES: u64 = 768 * 1024 * 1024; // 768 MB

/// The one cache set shared by the attachment and remote-image caches.
pub fn cache_set() -> Result<&'static CacheSet, String> {
    static SET: OnceLock<Result<CacheSet, String>> = OnceLock::new();
    SET.get_or_init(|| {
        CacheSet::open_namespaces(
            crate::db::data_dir(),
            &[
                (ATTACH_NAMESPACE, Config::new(SHARED_BUDGET_BYTES)),
                (IMAGE_NAMESPACE, Config::new(SHARED_BUDGET_BYTES)),
            ],
        )
        .map(|set| set.with_budget(SHARED_BUDGET_BYTES))
        .inspect(drop_plaintext_entries)
        .map_err(|e| format!("open attachcache/imgcache: {e}"))
    })
    .as_ref()
    .map_err(|e| e.clone())
}

fn marker() -> Key {
    Key::new(&[SEALED_MARKER])
}

/// Earlier versions wrote plaintext files. They are only a cache, so all are removed once.
fn drop_plaintext_entries(set: &CacheSet) {
    let Some(attachments) = set.get(ATTACH_NAMESPACE) else {
        return;
    };
    if attachments.contains(&marker()) {
        return;
    }
    attachments.clear();
    if let Some(images) = set.get(IMAGE_NAMESPACE) {
        images.clear();
    }
    // A failed write only means the next start clears again.
    let _ = attachments.put_pinned(&marker(), b"1");
}

/// The entry key, and whether it is the stored one. Without the credential store the entries are
/// sealed under a key that lives only as long as this process: never plaintext on disk.
fn entry_key() -> Option<&'static ([u8; aead::KEY_LEN], bool)> {
    static KEY: OnceLock<Option<([u8; aead::KEY_LEN], bool)>> = OnceLock::new();
    KEY.get_or_init(|| {
        if let Ok(key) = crate::host::host().cache_key() {
            return Some((key, true));
        }
        let mut key = [0u8; aead::KEY_LEN];
        rightkit_crypto::random_fill(&mut key).ok()?;
        Some((key, false))
    })
    .as_ref()
}

/// Read and decrypt one entry. An entry the stored key cannot open is removed.
pub fn read_sealed(cache: &DiskCache, slot: &Key) -> Option<Vec<u8>> {
    let sealed = cache.get(slot)?;
    let (key, stored) = entry_key()?;
    match aead::open(Cipher::Aes256Gcm, key, slot.hash().as_bytes(), &sealed) {
        Ok(bytes) => Some(bytes),
        Err(_) => {
            if *stored {
                cache.remove(slot);
            }
            None
        }
    }
}

/// Encrypt and store one entry.
pub fn write_sealed(cache: &DiskCache, slot: &Key, bytes: &[u8]) -> Result<(), String> {
    let (key, _) = entry_key().ok_or_else(|| "no cache encryption key".to_string())?;
    let sealed = aead::seal(Cipher::Aes256Gcm, key, slot.hash().as_bytes(), bytes)
        .map_err(|_| "cache entry encryption failed".to_string())?;
    cache
        .put(slot, &sealed)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The cached bytes of one attachment-namespace entry.
pub fn lookup(account_id: &str, message_id: &str, attachment_id: &str) -> Option<Vec<u8>> {
    read_sealed(cache().ok()?, &key(account_id, message_id, attachment_id))
}

/// Store one attachment-namespace entry. Best effort: a failure means the next open fetches.
pub fn store(account_id: &str, message_id: &str, attachment_id: &str, bytes: &[u8]) {
    if let Ok(cache) = cache() {
        let slot = key(account_id, message_id, attachment_id);
        if write_sealed(cache, &slot, bytes).is_ok() {
            enforce_shared_budget();
        }
    }
}

/// Remove every attachment-namespace entry; returns how many were removed.
pub fn clear_all() -> Result<usize, String> {
    let cache = cache()?;
    let marked = cache.contains(&marker());
    let removed = cache.clear_count();
    if marked {
        let _ = cache.put_pinned(&marker(), b"1");
    }
    Ok(removed.saturating_sub(usize::from(marked)))
}

/// Applies the combined budget after a write to either namespace.
pub fn enforce_shared_budget() {
    if let Ok(set) = cache_set() {
        set.enforce_budget();
    }
}

fn cache() -> Result<&'static DiskCache, String> {
    cache_set()?
        .get(ATTACH_NAMESPACE)
        .ok_or_else(|| "attachcache namespace missing".to_string())
}

/// The cache slot for one attachment. The account is the group, so
/// `clear_account` can remove every entry for it.
fn key(account_id: &str, message_id: &str, attachment_id: &str) -> Key {
    Key::grouped(&[account_id], &[message_id, attachment_id])
}

/// Fetch-or-cache: read the cache first; on a miss, call `fetch` (the Gmail
/// API download), write the result through to the cache, then return it. On a
/// fetch error the cache is left untouched. Cache failures never fail the
/// caller: a read miss fetches, and a write error just means the next open
/// fetches again.
pub async fn get_or_fetch<F, Fut>(
    account_id: &str,
    message_id: &str,
    attachment_id: &str,
    fetch: F,
) -> Result<Vec<u8>, String>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Vec<u8>, String>>,
{
    let cache = cache().ok();
    if let Some(cache) = cache {
        let slot = key(account_id, message_id, attachment_id);
        let hit = tokio::task::spawn_blocking(move || read_sealed(cache, &slot))
            .await
            .ok()
            .flatten();
        if let Some(bytes) = hit {
            return Ok(bytes);
        }
    }
    let bytes = fetch().await?;
    if let Some(cache) = cache {
        let slot = key(account_id, message_id, attachment_id);
        let payload = bytes.clone();
        // Write-through is best-effort: the caller already has the bytes.
        let _ = tokio::task::spawn_blocking(move || {
            let _ = write_sealed(cache, &slot, &payload);
            enforce_shared_budget();
        })
        .await;
    }
    Ok(bytes)
}

/// Remove every cache entry belonging to `account_id`. Called from
/// `remove_account`. Returns how many entries were removed.
pub fn clear_account(account_id: &str) -> Result<usize, String> {
    Ok(cache()?.clear_group(&[account_id]))
}
