//! The loop a desktop surface runs around [`Model`]: it waits on the service's signal, reads the
//! state file, ticks the model, asks for the service when it is wanted and redraws only when
//! what is shown changed. It also holds the paste shortcut while the pointer is over the place a
//! paste would go, and keeps track of who holds the model.

use super::cards::{Command, Host, Model, Paste};
use super::files;
use std::cell::Cell;
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The window system and application around a [`Surface`].
pub trait Desk<H: Host>: Send + Sync + 'static {
    /// Everything on screen that comes from the model.
    type Snapshot: PartialEq;
    fn snapshot(&self, model: &Model<H>) -> Self::Snapshot;
    /// Opens the wait on the service's signal, on the watcher thread. The returned call waits at
    /// most the given milliseconds and says whether it was signalled.
    fn listen(&self) -> Box<dyn FnMut(u32) -> bool>;
    /// Raises the signal [`Desk::listen`] waits on.
    fn signal(&self);
    /// Tells `window` that what is shown changed.
    fn post(&self, window: isize, message: u32);
    fn start_service(&self);
    /// Prepares the paste shortcut of `window`, once per start.
    fn start_paste_key(&self, window: isize);
    fn register_paste_key(&self) -> bool;
    fn unregister_paste_key(&self);
    fn info(&self, event: &str, fields: &[(&str, &str)]);
}

thread_local! {
    static MODEL_HELD: Cell<u32> = const { Cell::new(0) };
}

/// The locked model.
pub struct Held<'a, H: Host>(MutexGuard<'a, Model<H>>);

impl<H: Host> Deref for Held<'_, H> {
    type Target = Model<H>;
    fn deref(&self) -> &Model<H> {
        &self.0
    }
}

impl<H: Host> DerefMut for Held<'_, H> {
    fn deref_mut(&mut self) -> &mut Model<H> {
        &mut self.0
    }
}

impl<H: Host> Drop for Held<'_, H> {
    fn drop(&mut self) {
        MODEL_HELD.with(|held| held.set(held.get().saturating_sub(1)));
    }
}

pub struct Surface<H: Host, D: Desk<H>> {
    model: Mutex<Model<H>>,
    desk: D,
    started: AtomicBool,
    stop: AtomicBool,
    nudged: AtomicBool,
    window: AtomicIsize,
    message: AtomicU32,
    hotkey_window: AtomicIsize,
}

impl<H: Host + 'static, D: Desk<H>> Surface<H, D> {
    pub fn new(host: H, desk: D) -> Self {
        Self {
            model: Mutex::new(Model::new(host)),
            desk,
            started: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            nudged: AtomicBool::new(false),
            window: AtomicIsize::new(0),
            message: AtomicU32::new(0),
            hotkey_window: AtomicIsize::new(0),
        }
    }

    pub fn model(&self) -> Held<'_, H> {
        let guard = self.model.lock().unwrap_or_else(PoisonError::into_inner);
        MODEL_HELD.with(|held| held.set(held.get() + 1));
        Held(guard)
    }

    fn wake(&self) {
        if self.started.load(Ordering::Relaxed) {
            self.nudged.store(true, Ordering::SeqCst);
            self.desk.signal();
        }
    }

    /// Wakes the watcher and tells the window to redraw.
    pub fn notify(&self) {
        self.wake();
        self.desk.post(
            self.window.load(Ordering::Relaxed),
            self.message.load(Ordering::Relaxed),
        );
    }

    /// Reads the state and starts the watcher thread, once until [`Surface::stop`].
    pub fn start(&'static self, window: isize, message: u32, thread_name: &str) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        self.stop.store(false, Ordering::SeqCst);
        self.window.store(window, Ordering::SeqCst);
        self.message.store(message, Ordering::SeqCst);
        self.desk.start_paste_key(window);
        {
            let mut model = self.model();
            model.read_state(true);
            model.tick();
        }
        let spawned = std::thread::Builder::new()
            .name(thread_name.into())
            .spawn(move || self.watch());
        if let Err(error) = spawned {
            self.desk.info(
                "share_thread_failed",
                &[("reason", error.to_string().as_str())],
            );
        }
        self.notify();
    }

    fn watch(&self) {
        let mut wait = self.desk.listen();
        let mut last: Option<D::Snapshot> = None;
        let mut pace = files::Pace::new();
        while !self.stop.load(Ordering::Relaxed) {
            let signalled = wait(pace.wait_ms);
            let nudged = signalled && self.nudged.swap(false, Ordering::SeqCst);
            let known = self.model().stamp();
            let fetched = pace.read(signalled, nudged).and_then(|force| {
                let dir = self.model().host.state_dir();
                dir.and_then(|dir| files::fetch(&dir, known, force))
            });
            let (snapshot, service_wanted) = {
                let mut model = self.model();
                model.apply(fetched);
                model.tick();
                pace.settle(model.busy());
                (self.desk.snapshot(&model), model.service_wanted())
            };
            if service_wanted {
                self.desk.start_service();
            }
            if last.as_ref() != Some(&snapshot) {
                last = Some(snapshot);
                self.notify();
            }
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.started.store(false, Ordering::SeqCst);
        self.release_hotkey();
    }

    pub fn set_enabled(&self, on: bool) {
        self.model().enabled = on;
        self.notify();
    }

    /// Holds the paste shortcut only while the pointer is over the place a paste would go.
    pub fn set_hover(&self, over: bool) {
        if over {
            self.wake();
        }
        let window = self.window.load(Ordering::Relaxed);
        {
            let mut model = self.model();
            model.hovering = over;
        }
        if over {
            if self.hotkey_window.load(Ordering::Relaxed) == 0
                && window != 0
                && self.desk.register_paste_key()
            {
                self.hotkey_window.store(window, Ordering::Relaxed);
            }
        } else {
            self.release_hotkey();
        }
    }

    fn release_hotkey(&self) {
        let window = self.hotkey_window.swap(0, Ordering::Relaxed);
        if window != 0 {
            self.desk.unregister_paste_key();
        }
    }

    /// The pointer entered or left the card. `also` runs before the redraw, for other cards.
    pub fn popup_hover(&self, on: bool, also: impl FnOnce(bool)) {
        self.model().popup_hover(on);
        self.wake();
        also(on);
        self.notify();
    }

    /// Answers the card on show, or only redraws when the model has no part in the answer.
    pub fn perform(&self, command: Option<Command>) {
        if let Some(command) = command {
            self.model().perform(command);
        }
        self.notify();
    }

    pub fn paste(&self, to: Option<&str>, clip: Paste) {
        self.model().paste(to, clip);
        self.notify();
    }

    /// Sends dropped files; `false` when there are none.
    pub fn send_dropped(&self, paths: Vec<PathBuf>) -> bool {
        if paths.is_empty() {
            return false;
        }
        {
            let mut model = self.model();
            model.send(paths, None, false);
        }
        self.notify();
        true
    }

    pub fn scroll_choose(&self, steps: i32) -> bool {
        let moved = self.model().scroll_choose(steps) == Some(true);
        if moved {
            self.notify();
        }
        moved
    }

    /// Runs a drag, which blocks until the drop, unless this thread holds the model.
    pub fn drag(&self, run: impl FnOnce() -> bool) -> bool {
        if MODEL_HELD.with(Cell::get) > 0 {
            self.desk.info("send_drag_refused_model_held", &[]);
            return false;
        }
        run()
    }
}
