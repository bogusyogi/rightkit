//! The latest voice card of the suite's speech host: session events turned into a
//! [`Card`], a generation count that moves on each reconnect, and the card as a JSON reply.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use crate::voice_card::Card;
use crate::{watch_sessions, SessionError, SessionSignal, SessionWatch, SessionWatcher};

pub struct CardFeed {
    subscription: SessionWatch,
    notice_no_host: &'static str,
    notice_no_events: &'static str,
    unsubscribe_failed: fn(&SessionError),
    generation: AtomicU64,
    latest: Mutex<Option<Card>>,
    watcher: Mutex<Option<SessionWatcher>>,
}

impl CardFeed {
    pub const fn new(
        subscription: SessionWatch,
        notice_no_host: &'static str,
        notice_no_events: &'static str,
        unsubscribe_failed: fn(&SessionError),
    ) -> Self {
        Self {
            subscription,
            notice_no_host,
            notice_no_events,
            unsubscribe_failed,
            generation: AtomicU64::new(0),
            latest: Mutex::new(None),
            watcher: Mutex::new(None),
        }
    }

    /// Watches the host of the suite at `suite_root` and calls `on_card` on each change.
    pub fn watch<F>(
        &'static self,
        suite_root: PathBuf,
        mut on_card: F,
    ) -> std::io::Result<SessionWatcher>
    where
        F: FnMut(&Card) + Send + 'static,
    {
        let mut card = Card::default();
        watch_sessions(
            self.subscription,
            suite_root,
            move |signal| match signal {
                SessionSignal::Connected => {
                    self.generation.fetch_add(1, Ordering::SeqCst);
                    card.reset();
                    on_card(&card);
                }
                SessionSignal::Event(event) => {
                    if card.apply(event) {
                        on_card(&card);
                    }
                }
                SessionSignal::NoHost => {
                    publish_notice(&mut card, self.notice_no_host, &mut on_card)
                }
                SessionSignal::Unsupported => {
                    publish_notice(&mut card, self.notice_no_events, &mut on_card)
                }
            },
            self.unsubscribe_failed,
        )
    }

    /// The latest card, starting the watch on first use.
    pub fn card_reply(&'static self) -> serde_json::Value {
        self.ensure_watch();
        let latest = self
            .latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        match latest {
            Some(card) => serde_json::json!({
                "phase": serde_json::to_value(card.phase).unwrap_or(serde_json::Value::Null),
                "words": card.words,
                "notice": card.notice,
                "seq": card.seq,
                "generation": self.generation.load(Ordering::SeqCst),
                "route": card.route,
                "task": card.task_id.map(|id| serde_json::json!({ "id": id, "state": card.task_state })),
            }),
            None => {
                serde_json::json!({
                    "phase": "idle",
                    "words": "",
                    "notice": serde_json::Value::Null,
                    "seq": 0,
                    "generation": 0,
                    "route": serde_json::Value::Null,
                    "task": serde_json::Value::Null,
                })
            }
        }
    }

    fn ensure_watch(&'static self) {
        let mut guard = self.watcher.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return;
        }
        let Ok(suite) = rightkit_daemon::Suite::per_user_default() else {
            return;
        };
        let watcher = self.watch(suite.root().to_path_buf(), |card| {
            *self.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(card.clone());
        });
        if let Ok(watcher) = watcher {
            *guard = Some(watcher);
        }
    }
}

fn publish_notice<F: FnMut(&Card)>(card: &mut Card, notice: &str, on_card: &mut F) {
    if card.notice.as_deref() == Some(notice) {
        return;
    }
    card.reset();
    card.set_notice(Some(notice.to_owned()));
    on_card(card);
}
