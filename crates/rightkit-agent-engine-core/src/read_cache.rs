//! Read-dedup cache — tracks which files have been read in a session so a
//! repeat read of an unchanged file can be elided to a short reference instead
//! of re-sending full contents to the model.

use rightkit_cache::prefix::fnv1a_64;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether reads that ran concurrently in one batch share this cache (B-34). Off until its
/// journey passes: the host turns it on once with [`set_concurrent_sharing`]. Process-wide because
/// the cache lives in each engine but the switch is a host option.
static CONCURRENT_SHARING: AtomicBool = AtomicBool::new(false);

/// Turn on (or off) the shared read cache for concurrent reads.
pub fn set_concurrent_sharing(enabled: bool) {
    CONCURRENT_SHARING.store(enabled, Ordering::Relaxed);
}

/// Whether concurrent reads share the read cache.
pub fn concurrent_sharing_enabled() -> bool {
    CONCURRENT_SHARING.load(Ordering::Relaxed)
}

/// The short reference that replaces an unchanged repeat read.
pub fn elided_read_notice(path: &str) -> String {
    format!("[file '{path}' unchanged since earlier read this session — contents elided to save context]")
}

#[derive(Default)]
pub struct ReadCache {
    /// path -> content hash of what was last sent to the model.
    seen: HashMap<String, String>,
}

impl ReadCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record that `path` was read with the given content. Returns true if this
    /// is a NEW or CHANGED read (caller should send full contents), false if the
    /// identical content was already sent earlier (caller may elide).
    pub fn record(&mut self, path: &str, content: &str) -> bool {
        let hash = content_hash(content);
        match self.seen.get(path) {
            Some(prev) if prev == &hash => false,
            _ => {
                self.seen.insert(path.to_string(), hash);
                true
            }
        }
    }

    /// Whether an identical read of this path+content was already seen.
    pub fn already_seen(&self, path: &str, content: &str) -> bool {
        self.seen
            .get(path)
            .map(|h| h == &content_hash(content))
            .unwrap_or(false)
    }

    /// Forget every path. A compaction rewrites model-visible context, so an
    /// earlier "already sent" read no longer exists in what the model sees.
    pub fn clear(&mut self) {
        self.seen.clear();
    }

    /// Invalidate a path (e.g. after an edit), forcing the next read to send full contents.
    pub fn invalidate(&mut self, path: &str) {
        self.seen.remove(path);
    }
}

fn content_hash(s: &str) -> String {
    format!("{:016x}", fnv1a_64(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedups_identical_reread() {
        let mut c = ReadCache::new();
        assert!(c.record("a.rs", "fn main(){}")); // first read: send
        assert!(!c.record("a.rs", "fn main(){}")); // identical: elide
        assert!(c.record("a.rs", "fn main(){ } // x")); // changed: send
    }

    #[test]
    fn clear_forces_resend_of_every_path() {
        let mut c = ReadCache::new();
        c.record("a.rs", "v1");
        c.record("b.rs", "v2");
        c.clear();
        assert!(!c.already_seen("a.rs", "v1"));
        assert!(c.record("a.rs", "v1"));
        assert!(c.record("b.rs", "v2"));
    }

    #[test]
    fn invalidate_forces_resend() {
        let mut c = ReadCache::new();
        c.record("a.rs", "v1");
        c.invalidate("a.rs");
        assert!(c.record("a.rs", "v1")); // after invalidate: send again
    }
}
