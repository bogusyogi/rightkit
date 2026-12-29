use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Lifetime boundary for a shared service. A daemon-wide service must be
/// explicitly selected; session scope is the safe default for stateful work.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ServiceScope {
    Daemon,
    Workspace(String),
    Session(String),
}

/// Stable identity for a shareable resource. `fingerprint` must include every
/// behavior-affecting config input, never credentials in plain text.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ServiceKey {
    pub kind: String,
    pub scope: ServiceScope,
    pub fingerprint: String,
}

impl ServiceKey {
    pub fn new(
        kind: impl Into<String>,
        scope: ServiceScope,
        fingerprint: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            scope,
            fingerprint: fingerprint.into(),
        }
    }

    /// A non-secret diagnostic id for logs and snapshots, stable within one
    /// build only: std does not fix the DefaultHasher algorithm across releases.
    pub fn diagnostic_id(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceSnapshot {
    pub key: ServiceKey,
    pub leases: usize,
    pub generation: u64,
    pub idle_for: Duration,
}

struct Entry<T> {
    value: Arc<T>,
    leases: AtomicUsize,
    generation: AtomicU64,
    last_used: Mutex<Instant>,
}

impl<T> Entry<T> {
    fn snapshot(&self, key: ServiceKey) -> ResourceSnapshot {
        let last_used = *self
            .last_used
            .lock()
            .expect("service last-used lock poisoned");
        ResourceSnapshot {
            key,
            leases: self.leases.load(Ordering::Acquire),
            generation: self.generation.load(Ordering::Acquire),
            idle_for: last_used.elapsed(),
        }
    }
}

/// Refcounted access to a service. Dropping every lease makes an entry eligible
/// for idle eviction; it never destroys a service with an active caller.
pub struct Lease<T> {
    entry: Arc<Entry<T>>,
}

impl<T> Lease<T> {
    pub fn value(&self) -> Arc<T> {
        Arc::clone(&self.entry.value)
    }

    pub fn generation(&self) -> u64 {
        self.entry.generation.load(Ordering::Acquire)
    }
}

impl<T> Clone for Lease<T> {
    fn clone(&self) -> Self {
        self.entry.leases.fetch_add(1, Ordering::AcqRel);
        Self {
            entry: Arc::clone(&self.entry),
        }
    }
}

impl<T> Drop for Lease<T> {
    fn drop(&mut self) {
        *self
            .entry
            .last_used
            .lock()
            .expect("service last-used lock poisoned") = Instant::now();
        self.entry.leases.fetch_sub(1, Ordering::Release);
    }
}

/// One registry per service type. Construction happens while the map is locked,
/// giving matching callers a single-flight result instead of duplicate process
/// launches or cache generations.
pub struct SharedServiceRegistry<T> {
    entries: Mutex<HashMap<ServiceKey, Arc<Entry<T>>>>,
    max_instances: usize,
}

impl<T> SharedServiceRegistry<T> {
    pub fn new(max_instances: usize) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            max_instances,
        }
    }

    pub fn acquire(
        &self,
        key: ServiceKey,
        create: impl FnOnce() -> T,
    ) -> Result<Lease<T>, ResourceSnapshot> {
        let mut entries = self.entries.lock().expect("service registry lock poisoned");
        if let Some(entry) = entries.get(&key) {
            entry.leases.fetch_add(1, Ordering::AcqRel);
            *entry
                .last_used
                .lock()
                .expect("service last-used lock poisoned") = Instant::now();
            return Ok(Lease {
                entry: Arc::clone(entry),
            });
        }
        if entries.len() >= self.max_instances {
            // The refusal names the requested key, which has no instance.
            return Err(ResourceSnapshot {
                key,
                leases: 0,
                generation: 0,
                idle_for: Duration::ZERO,
            });
        }
        let entry = Arc::new(Entry {
            value: Arc::new(create()),
            leases: AtomicUsize::new(1),
            generation: AtomicU64::new(1),
            last_used: Mutex::new(Instant::now()),
        });
        entries.insert(key, Arc::clone(&entry));
        Ok(Lease { entry })
    }

    pub fn snapshot(&self) -> Vec<ResourceSnapshot> {
        self.entries
            .lock()
            .expect("service registry lock poisoned")
            .iter()
            .map(|(key, entry)| entry.snapshot(key.clone()))
            .collect()
    }

    /// Current `generation` for `key`, or `None` if the entry is absent (evicted
    /// or never created). Used by the MCP shared single-flight pool to detect
    /// drift between the cached transport and the live lease.
    pub fn current_epoch(&self, key: &ServiceKey) -> Option<u64> {
        self.entries
            .lock()
            .expect("service registry lock poisoned")
            .get(key)
            .map(|entry| entry.generation.load(Ordering::Acquire))
    }

    /// Bump `key`'s lease epoch (generation) in place, WITHOUT touching the
    /// entry's `value` or lease count. Lease-epoch retention: a
    /// config reload must be observable to callers that revalidate against
    /// `current_epoch` (e.g. the MCP shared single-flight pool) while the
    /// already-dialed connection stays retained rather than being torn down
    /// and rebuilt. Returns the new generation, or `None` if `key` has no
    /// live entry (nothing to retain).
    pub fn bump_epoch(&self, key: &ServiceKey) -> Option<u64> {
        self.entries
            .lock()
            .expect("service registry lock poisoned")
            .get(key)
            .map(|entry| entry.generation.fetch_add(1, Ordering::AcqRel) + 1)
    }

    pub fn evict_idle(&self, minimum_idle: Duration) -> Vec<ServiceKey> {
        let mut entries = self.entries.lock().expect("service registry lock poisoned");
        let evict = entries
            .iter()
            .filter(|(_, entry)| {
                entry.leases.load(Ordering::Acquire) == 0
                    && entry
                        .last_used
                        .lock()
                        .expect("service last-used lock poisoned")
                        .elapsed()
                        >= minimum_idle
            })
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for key in &evict {
            entries.remove(key);
        }
        evict
    }
}

#[cfg(test)]
mod capacity_tests {
    use super::*;

    #[test]
    fn a_zero_limit_refuses_instead_of_panicking() {
        let registry = SharedServiceRegistry::<u8>::new(0);
        let key = ServiceKey::new("kind", ServiceScope::Daemon, "fp");
        let refused = registry.acquire(key.clone(), || 1);
        assert!(refused.is_err());
        assert_eq!(refused.err().unwrap().key, key);
    }

    #[test]
    fn long_held_lease_updates_last_used_before_publishing_zero_leases() {
        let registry = Arc::new(SharedServiceRegistry::<u8>::new(1));
        let key = ServiceKey::new("mcp", ServiceScope::Daemon, "fp-release-order");
        let lease = registry.acquire(key.clone(), || 1).unwrap();
        let entry = Arc::clone(&lease.entry);

        // Simulate a lease held longer than the idle threshold.
        let minimum_idle = if let Some(aged) = Instant::now().checked_sub(Duration::from_secs(120))
        {
            *entry.last_used.lock().unwrap() = aged;
            Duration::from_secs(60)
        } else {
            std::thread::sleep(Duration::from_millis(40));
            Duration::from_millis(30)
        };

        // Hold `last_used` while another thread drops the final lease. If Drop
        // published the decrement first, `leases` would become 0 while the old
        // timestamp is still visible and `evict_idle` could evict immediately.
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let hold_last_used = entry.last_used.lock().unwrap();
        let drop_thread = {
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                drop(lease);
            })
        };
        barrier.wait();
        std::thread::sleep(Duration::from_millis(15));
        assert_eq!(
            entry.leases.load(Ordering::Acquire),
            1,
            "lease count must stay non-zero until last_used is refreshed"
        );
        drop(hold_last_used);
        drop_thread.join().unwrap();

        assert_eq!(entry.leases.load(Ordering::Acquire), 0);
        assert!(
            registry.evict_idle(minimum_idle).is_empty(),
            "newly released long-held lease must not be evicted immediately"
        );

        // Synchronize a concurrent reaper against release of a long-held lease.
        for _ in 0..16 {
            let lease = registry.acquire(key.clone(), || 1).unwrap();
            let min_idle = if let Some(aged) = Instant::now().checked_sub(Duration::from_secs(120))
            {
                *lease.entry.last_used.lock().unwrap() = aged;
                Duration::from_secs(60)
            } else {
                std::thread::sleep(Duration::from_millis(40));
                Duration::from_millis(30)
            };
            let race_barrier = Arc::new(std::sync::Barrier::new(2));
            let reaper = {
                let registry = Arc::clone(&registry);
                let race_barrier = Arc::clone(&race_barrier);
                std::thread::spawn(move || {
                    race_barrier.wait();
                    registry.evict_idle(min_idle)
                })
            };
            race_barrier.wait();
            drop(lease);
            assert!(
                reaper.join().unwrap().is_empty(),
                "synchronized evict_idle must not evict a lease on release"
            );
        }
    }
}
