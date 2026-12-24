//! The named Windows events other processes signal this one with, all in the session namespace: the
//! twin of `darwin_notices`. A name's event is created before the call returns.

use std::time::Duration;

use rightkit_sys::win_event::{self, Event, Wait};

fn local(name: &str) -> String {
    format!("Local\\{name}")
}

/// Signals `name`, creating it when nothing waits on it yet.
pub fn post(name: &str) {
    win_event::post_named(&local(name));
}

/// Signals `name` once another process has created it, looking `tries` times.
pub fn post_when_there(name: &str, tries: u32, every: Duration) {
    let name = local(name);
    for _ in 0..tries {
        if win_event::signal_named(&name) {
            break;
        }
        rightkit_wait::named("the first instance to create its events").settle(every);
    }
}

/// Starts the threads that wait: `spawn(thread_name, work)`.
#[derive(Clone, Copy)]
pub struct Notices {
    pub spawn: fn(&str, Box<dyn FnOnce() + Send>),
}

impl Notices {
    /// Calls `notice` with what was registered for each name signalled. Names that arrive together
    /// are taken one at a time.
    pub fn watch<T: Clone + Send + 'static>(
        self,
        thread: &str,
        names: Vec<(String, T)>,
        notice: impl Fn(&T) + Clone + Send + 'static,
    ) {
        let slots: Vec<(Event, T)> = names
            .into_iter()
            .filter_map(|(name, what)| Some((win_event::create(&local(&name), true)?, what)))
            .collect();
        for chunk in slots.chunks(win_event::MAX_WAIT).map(<[_]>::to_vec) {
            let notice = notice.clone();
            (self.spawn)(
                thread,
                Box::new(move || {
                    let events: Vec<Event> = chunk.iter().map(|(event, _)| *event).collect();
                    while let Some((event, what)) =
                        win_event::wait_any(&events).and_then(|index| chunk.get(index))
                    {
                        event.reset();
                        notice(what);
                    }
                }),
            );
        }
    }

    /// Calls `notice` each time `name` is signalled.
    pub fn on(self, thread: &str, name: &str, notice: impl Fn() + Send + 'static) {
        let Some(event) = win_event::create(&local(name), false) else {
            return;
        };
        (self.spawn)(
            thread,
            Box::new(move || {
                while event.wait(None) == Wait::Signaled {
                    notice();
                }
            }),
        );
    }

    /// [`Notices::on_while_visible`] for the window `label`. A hidden session has no visible
    /// window and takes every notice at once.
    pub fn on_while_window_visible<R: tauri::Runtime>(
        self,
        thread: &str,
        name: &str,
        held_poll_ms: u32,
        app: &tauri::AppHandle<R>,
        label: &'static str,
        notice: impl Fn() + Send + 'static,
    ) {
        let handle = app.clone();
        let hidden = crate::lifecycle::qa_hidden();
        self.on_while_visible(
            thread,
            name,
            held_poll_ms,
            move || {
                let visible = tauri::Manager::get_webview_window(&handle, label)
                    .and_then(|window| window.is_visible().ok());
                crate::lifecycle::takes_notices(hidden, visible)
            },
            notice,
        );
    }

    /// Like [`Notices::on`], but a signal is held until `visible`, asked every `held_poll_ms`, and
    /// several held signals are one notice.
    pub fn on_while_visible(
        self,
        thread: &str,
        name: &str,
        held_poll_ms: u32,
        visible: impl Fn() -> bool + Send + 'static,
        notice: impl Fn() + Send + 'static,
    ) {
        let Some(event) = win_event::create(&local(name), false) else {
            return;
        };
        (self.spawn)(
            thread,
            Box::new(move || {
                let mut held = false;
                loop {
                    match event.wait(held.then_some(held_poll_ms)) {
                        Wait::Signaled => held = true,
                        Wait::TimedOut => {}
                        Wait::Failed => return,
                    }
                    if held && visible() {
                        held = false;
                        notice();
                    }
                }
            }),
        );
    }
}
