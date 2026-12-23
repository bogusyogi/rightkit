//! Says when one named file in a folder may have changed, for a host that services it from its
//! own loop. A removed or renamed folder, or a watcher error, re-arms the watch.

use notify::{self, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const RETRY_AFTER: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Flags {
    dirty: AtomicBool,
    rearm: AtomicBool,
}

pub struct OneFileWatch {
    name: &'static str,
    wake: Arc<dyn Fn() + Send + Sync>,
    flags: Arc<Flags>,
    watch: Option<RecommendedWatcher>,
    retry: Instant,
}

/// What one [`OneFileWatch::service`] found.
pub struct Serviced {
    /// The old watch was dropped; anything it was trusted for must start over.
    pub rearmed: bool,
    /// `None` while there is no watch yet; otherwise whether the file may have changed.
    pub dirty: Option<bool>,
    /// The watch could not be made; it is tried again later.
    pub failed: Option<notify::Error>,
}

impl OneFileWatch {
    /// `wake` is called from the watcher's thread when [`Self::service`] has something to find.
    pub fn new(name: &'static str, wake: impl Fn() + Send + Sync + 'static) -> Self {
        OneFileWatch {
            name,
            wake: Arc::new(wake),
            flags: Arc::default(),
            watch: None,
            retry: Instant::now(),
        }
    }

    pub fn close(&mut self) {
        self.watch.take();
    }

    fn subscribe(&self, folder: PathBuf) -> notify::Result<RecommendedWatcher> {
        let dir = folder.canonicalize().map_err(notify::Error::io)?;
        let watched = dir.clone();
        let flags = self.flags.clone();
        let wake = self.wake.clone();
        let name = self.name;
        let mut watch =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                let changed = match event {
                    Err(_) => {
                        flags.rearm.store(true, Ordering::Release);
                        true
                    }
                    Ok(event) => {
                        let parent_changed = event.paths.contains(&watched);
                        if parent_changed
                            && matches!(
                                event.kind,
                                EventKind::Remove(_)
                                    | EventKind::Modify(notify::event::ModifyKind::Name(_))
                            )
                        {
                            flags.rearm.store(true, Ordering::Release);
                        }
                        event.need_rescan()
                            || (!matches!(event.kind, EventKind::Access(_))
                                && (event.paths.is_empty()
                                    || parent_changed
                                    || event.paths.iter().any(|path| {
                                        path.file_name().is_some_and(|file| {
                                            file.eq_ignore_ascii_case(OsStr::new(name))
                                        })
                                    })))
                    }
                };
                if changed {
                    flags.dirty.store(true, Ordering::Release);
                    wake();
                }
            })?;
        watch.watch(&dir, RecursiveMode::NonRecursive)?;
        Ok(watch)
    }

    pub fn service(&mut self, folder: impl FnOnce() -> PathBuf) -> Serviced {
        let mut found = Serviced {
            rearmed: false,
            dirty: None,
            failed: None,
        };
        if self.flags.rearm.swap(false, Ordering::AcqRel) {
            self.watch.take();
            found.rearmed = true;
        }
        if self.watch.is_none() {
            if Instant::now() < self.retry {
                return found;
            }
            match self.subscribe(folder()) {
                Ok(watch) => {
                    self.watch = Some(watch);
                    self.flags.dirty.store(true, Ordering::Release);
                }
                Err(error) => {
                    self.retry = Instant::now() + RETRY_AFTER;
                    found.failed = Some(error);
                    return found;
                }
            }
        }
        found.dirty = Some(self.flags.dirty.swap(false, Ordering::AcqRel));
        found
    }
}
