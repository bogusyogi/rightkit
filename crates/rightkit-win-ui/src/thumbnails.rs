//! Thumbnails made off the window thread and kept until asked for again.

use crate::fileicon::Icon;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// Finished thumbnails kept before they are all dropped; pending ones stay.
const KEPT: usize = 64;

/// What the host supplies. `init_thread` and `make` run on the worker.
pub struct Source {
    pub thread_name: &'static str,
    pub init_thread: fn(),
    pub make: fn(&str, i32) -> Option<Icon>,
    pub ready: fn(),
    pub thread_failed: fn(),
}

enum Thumb {
    Pending,
    Ready(Option<Arc<Icon>>),
}

type Key = (String, i32);

pub struct Thumbnails {
    source: Source,
    cache: Mutex<Option<HashMap<Key, Thumb>>>,
    ready: AtomicBool,
    worker: OnceLock<Sender<Key>>,
}

impl Thumbnails {
    pub const fn new(source: Source) -> Self {
        Self {
            source,
            cache: Mutex::new(None),
            ready: AtomicBool::new(false),
            worker: OnceLock::new(),
        }
    }

    /// Whether any thumbnail finished since the last call.
    pub fn take_ready(&self) -> bool {
        self.ready.swap(false, Ordering::SeqCst)
    }

    /// The thumbnail if it is made; asks for it if it is not.
    pub fn get(&'static self, path: &str, side: i32) -> Option<Arc<Icon>> {
        let key = (path.to_string(), side);
        let mut guard = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        let cache = guard.get_or_insert_with(HashMap::new);
        match cache.get(&key) {
            Some(Thumb::Ready(known)) => return known.clone(),
            Some(Thumb::Pending) => return None,
            None => {}
        }
        if cache.len() >= KEPT {
            cache.retain(|_, thumb| matches!(thumb, Thumb::Pending));
        }
        let sender = self.worker.get_or_init(|| self.spawn());
        if sender.send(key.clone()).is_ok() {
            cache.insert(key, Thumb::Pending);
        }
        None
    }

    fn spawn(&'static self) -> Sender<Key> {
        let (sender, receiver) = channel::<Key>();
        let spawned = std::thread::Builder::new()
            .name(self.source.thread_name.into())
            .spawn(move || {
                (self.source.init_thread)();
                for (path, side) in receiver {
                    let icon = (self.source.make)(&path, side).map(Arc::new);
                    self.cache
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .get_or_insert_with(HashMap::new)
                        .insert((path, side), Thumb::Ready(icon));
                    self.ready.store(true, Ordering::SeqCst);
                    (self.source.ready)();
                }
            });
        if spawned.is_err() {
            (self.source.thread_failed)();
        }
        sender
    }
}

/// Rounds the corners of a square premultiplied `side` by `side` image, anti-aliased.
pub fn round_corners(pixels: &mut [u32], side: usize, radius: f32) {
    let n = side;
    for (index, pixel) in pixels.iter_mut().enumerate().take(n * n) {
        let (fx, fy) = ((index % n) as f32 + 0.5, (index / n) as f32 + 0.5);
        let dx = (radius - fx).max(fx - (n as f32 - radius)).max(0.0);
        let dy = (radius - fy).max(fy - (n as f32 - radius)).max(0.0);
        let cover = (radius + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
        if cover < 1.0 {
            let p = *pixel;
            let k = |shift: u32| (((p >> shift) & 0xFF) as f32 * cover).round() as u32;
            *pixel = (k(24) << 24) | (k(16) << 16) | (k(8) << 8) | k(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::round_corners;

    #[test]
    fn rounding_clears_the_corner_and_keeps_the_middle() {
        let mut pixels = vec![0xFFFF_FFFF; 16 * 16];
        round_corners(&mut pixels, 16, 4.0);
        assert_eq!(pixels[0], 0);
        assert_eq!(pixels[8 * 16 + 8], 0xFFFF_FFFF);
    }
}
