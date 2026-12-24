//! A status line followed by polling: shown only when it changes, giving way while another card
//! holds the place, and cleared once when the source ends.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// What the application supplies. Every call runs on the line's thread.
pub trait StatusSource: Send + 'static {
    /// The line to show now; `None` when there is none.
    fn line(&self) -> Option<String>;
    /// Another card holds the place.
    fn taken(&self) -> bool;
    fn show(&self, line: &str);
    fn clear(&self);
}

/// One line's state; the host keeps it in a `static`.
#[derive(Default)]
pub struct StatusLine {
    started: AtomicBool,
    showing: AtomicBool,
}

impl StatusLine {
    pub const fn new() -> Self {
        Self {
            started: AtomicBool::new(false),
            showing: AtomicBool::new(false),
        }
    }

    pub fn showing(&self) -> bool {
        self.showing.load(Ordering::SeqCst)
    }

    /// Starts polling every `every`, once.
    pub fn start(
        &'static self,
        thread_name: &str,
        every: Duration,
        source: impl StatusSource,
    ) -> std::io::Result<()> {
        if self.started.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        std::thread::Builder::new()
            .name(thread_name.into())
            .spawn(move || self.run(every, source))?;
        Ok(())
    }

    fn run(&self, every: Duration, source: impl StatusSource) {
        let mut last = None;
        loop {
            rightkit_wait::named("status line poll").settle(every);
            let line = source.line();
            let taken = source.taken();
            match line {
                Some(line) if !taken => {
                    if last.as_ref() != Some(&line) {
                        self.showing.store(true, Ordering::SeqCst);
                        source.show(line.as_str());
                        last = Some(line);
                    }
                }
                _ => {
                    last = None;
                    if self.showing.swap(false, Ordering::SeqCst) && !taken {
                        source.clear();
                    }
                }
            }
        }
    }
}
